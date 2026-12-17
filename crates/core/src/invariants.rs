//! Deterministic evaluation of declared integer invariants against offline facts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_yaml::Value;

use crate::verification::Verdict;

const MAX_BYTES: usize = 64 * 1024;
const MAX_RULES: usize = 64;
const MAX_FACTS: usize = 128;

#[derive(Debug, Serialize)]
pub struct Assessment {
    pub verdict: Verdict,
    pub results: Vec<ResultRow>,
}

#[derive(Debug, Serialize)]
pub struct ResultRow {
    pub id: String,
    pub field: String,
    pub op: Operator,
    pub expected: i64,
    pub observed: Option<i64>,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Operator {
    Eq,
    Gte,
    Lte,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u64,
    invariants: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: String,
    field: String,
    op: Operator,
    value: i64,
}

struct Facts(BTreeMap<String, i64>);

impl<'de> Deserialize<'de> for Facts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FactsVisitor;

        impl<'de> Visitor<'de> for FactsVisitor {
            type Value = Facts;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object of integer facts")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut entries: M) -> Result<Facts, M::Error> {
                let mut facts = BTreeMap::new();
                while let Some((key, value)) = entries.next_entry::<String, i64>()? {
                    if facts.len() == MAX_FACTS || !valid_identifier(&key) {
                        return Err(M::Error::custom("invalid fact set"));
                    }
                    if facts.insert(key, value).is_some() {
                        return Err(M::Error::custom("duplicate fact"));
                    }
                }
                Ok(Facts(facts))
            }
        }

        deserializer.deserialize_map(FactsVisitor)
    }
}

fn valid_identifier(identifier: &str) -> bool {
    identifier.len() <= 48
        && identifier
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn parse_policy(bytes: &[u8]) -> Result<Policy, String> {
    let invalid = || "invalid invariant policy".to_owned();
    // Require named mappings. A Serde struct can also accept a positional sequence.
    let value: Value = serde_yaml::from_slice(bytes).map_err(|_| invalid())?;
    let Value::Mapping(mapping) = &value else {
        return Err(invalid());
    };
    let Some(Value::Sequence(rules)) = mapping.get("invariants") else {
        return Err(invalid());
    };
    if rules.is_empty() || rules.len() > MAX_RULES {
        return Err("invariant policy must contain 1 to 64 rules".to_owned());
    }
    if !matches!(mapping.get("version"), Some(Value::Number(n)) if n.is_u64())
        || rules.iter().any(|rule| {
            let Value::Mapping(rule) = rule else {
                return true;
            };
            ["id", "field", "op"]
                .iter()
                .any(|key| !matches!(rule.get(*key), Some(Value::String(_))))
                || !matches!(rule.get("value"), Some(Value::Number(n)) if n.is_i64())
        })
    {
        return Err(invalid());
    }
    let policy: Policy = serde_yaml::from_value(value).map_err(|_| invalid())?;
    if policy.version != 1 {
        return Err("unsupported invariant policy version".to_owned());
    }
    let mut ids = BTreeSet::new();
    for rule in &policy.invariants {
        if !valid_identifier(&rule.id) || !valid_identifier(&rule.field) {
            return Err("invalid invariant identifier".to_owned());
        }
        if !ids.insert(&rule.id) {
            return Err("duplicate invariant identifier".to_owned());
        }
    }
    Ok(policy)
}

/// Evaluate integer comparisons in policy order. A failed comparison takes
/// precedence over missing observations, which leave the assessment inconclusive.
pub fn evaluate(policy_yaml: &[u8], facts_json: &[u8]) -> Result<Assessment, String> {
    if policy_yaml.len() > MAX_BYTES || facts_json.len() > MAX_BYTES {
        return Err("invariant policy or facts exceed 64 KiB".to_owned());
    }
    let Facts(facts) =
        serde_json::from_slice(facts_json).map_err(|_| "invalid invariant facts".to_owned())?;

    evaluate_facts(policy_yaml, &facts)
}

/// Evaluate facts collected directly by a trusted observer without a JSON round trip.
pub fn evaluate_facts(
    policy_yaml: &[u8],
    facts: &BTreeMap<String, i64>,
) -> Result<Assessment, String> {
    if policy_yaml.len() > MAX_BYTES
        || facts.len() > MAX_FACTS
        || facts.keys().any(|k| !valid_identifier(k))
    {
        return Err("Invalid invariant input".into());
    }
    let policy = parse_policy(policy_yaml)?;
    let mut assessment = Assessment {
        verdict: Verdict::Pass,
        results: Vec::with_capacity(policy.invariants.len()),
    };
    for rule in policy.invariants {
        let observed = facts.get(&rule.field).copied();
        let verdict = match observed {
            None => Verdict::Inconclusive,
            Some(observed) => {
                let matches = match rule.op {
                    Operator::Eq => observed == rule.value,
                    Operator::Gte => observed >= rule.value,
                    Operator::Lte => observed <= rule.value,
                };
                if matches {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                }
            }
        };
        match verdict {
            Verdict::Fail => assessment.verdict = Verdict::Fail,
            Verdict::Inconclusive if assessment.verdict == Verdict::Pass => {
                assessment.verdict = Verdict::Inconclusive;
            }
            _ => {}
        }
        assessment.results.push(ResultRow {
            id: rule.id,
            field: rule.field,
            op: rule.op,
            expected: rule.value,
            observed,
            verdict,
        });
    }
    Ok(assessment)
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: &[u8] = br#"version: 1
invariants:
  - {id: exact, field: charges, op: eq, value: 1}
  - {id: min, field: available, op: gte, value: -1}
  - {id: max, field: errors, op: lte, value: 0}
"#;

    #[test]
    fn evaluates_in_order_with_failure_precedence() {
        let pass = evaluate(POLICY, br#"{"charges":1,"available":-1,"errors":0}"#).unwrap();
        assert_eq!(pass.verdict, Verdict::Pass);
        let missing = evaluate(POLICY, br#"{"charges":1,"errors":0}"#).unwrap();
        assert_eq!(missing.verdict, Verdict::Inconclusive);
        assert_eq!(missing.results[1].observed, None);
        let fail = evaluate(POLICY, br#"{"charges":2,"errors":1}"#).unwrap();
        assert_eq!(fail.verdict, Verdict::Fail);
        let encoded = serde_json::to_value(&fail.results[0]).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "id":"exact","field":"charges","op":"eq","expected":1,"observed":2,"verdict":"FAIL"
            })
        );
    }

    #[test]
    fn rejects_bad_policy_and_facts_without_echoing_input() {
        for policy in [
            "version: 1\ninvariants: []",
            "version: 2\ninvariants: [{id: x, field: f, op: eq, value: 1}]",
            "version: 1\nversion: 1\ninvariants: [{id: x, field: f, op: eq, value: 1}]",
            "version: 1\ninvariants: [{id: x, id: y, field: f, op: eq, value: 1}]",
            "version: 1\ninvariants: [{id: x, field: f, op: eq, value: 1, secret: 3}]",
            "version: 1\ninvariants: [[x, f, eq, 1]]",
            "version: 1\ninvariants: [{id: 'bad id', field: f, op: eq, value: 1}]",
            "version: 1\ninvariants: [{id: x, field: f, op: eq, value: 1}, {id: x, field: g, op: eq, value: 2}]",
        ] {
            assert!(
                !evaluate(policy.as_bytes(), b"{}")
                    .unwrap_err()
                    .contains("secret")
            );
        }
        for facts in [
            r#"{"charges":1,"charges":2}"#,
            r#"{"secret":1.0}"#,
            r#"{"secret":"1"}"#,
            r#"{"secret":9223372036854775808}"#,
            r#"{"not valid":1}"#,
            r#"[]"#,
        ] {
            assert_eq!(
                evaluate(POLICY, facts.as_bytes()).unwrap_err(),
                "invalid invariant facts"
            );
        }
    }

    #[test]
    fn enforces_size_and_count_limits() {
        assert!(evaluate(&vec![b' '; MAX_BYTES + 1], b"{}").is_err());
        assert!(evaluate(POLICY, &vec![b' '; MAX_BYTES + 1]).is_err());
        let policy =
            (0..MAX_RULES + 1).fold("version: 1\ninvariants:\n".to_owned(), |mut policy, n| {
                use std::fmt::Write;
                writeln!(policy, "  - {{id: i{n}, field: f, op: eq, value: 1}}").unwrap();
                policy
            });
        assert!(evaluate(policy.as_bytes(), b"{}").is_err());
        let facts: BTreeMap<_, _> = (0..MAX_FACTS + 1).map(|n| (format!("f{n}"), n)).collect();
        assert!(evaluate(POLICY, &serde_json::to_vec(&facts).unwrap()).is_err());
    }
}
