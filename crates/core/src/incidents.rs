//! Interpret a complete run of the disposable dependency lab.
//! Three counts always mean baseline, fault window and recovery, in that order.

use serde::Serialize;

#[derive(Serialize)]
pub struct Scenario {
    pub id: &'static str,
    pub metric: &'static str,
    pub expected: [u32; 3],
}

const fn scenario(id: &'static str, metric: &'static str, expected: [u32; 3]) -> Scenario {
    Scenario {
        id,
        metric,
        expected,
    }
}

pub const SUITE: &[Scenario] = &[
    scenario(
        "postgres-lock",
        "readers blocked behind migration",
        [0, 2, 0],
    ),
    scenario(
        "postgres-rollback",
        "rows visible in transaction",
        [1, 2, 1],
    ),
    scenario(
        "postgres-standby",
        "commits waiting for standby replay",
        [0, 1, 0],
    ),
    scenario(
        "redis-rollout",
        "readable keys on surviving primaries",
        [2, 0, 2],
    ),
    scenario("redis-expiry", "cache key present", [1, 0, 1]),
    scenario("cache-stale", "price mismatch in cents", [0, 2500, 0]),
    scenario(
        "network_timeout",
        "successful protocol checks during response timeout",
        [2, 0, 2],
    ),
    scenario(
        "network_reset",
        "successful protocol checks during TCP reset",
        [2, 0, 2],
    ),
];

#[derive(Debug, Serialize)]
pub struct Observation {
    pub id: &'static str,
    pub metric: &'static str,
    pub observed: [u32; 3],
    pub expected: [u32; 3],
    pub detected: bool,
    pub recovered: bool,
}

/// Accept one whitespace-delimited record per fixture. A missing or repeated
/// record cannot constitute a successful run, even when every other check passes.
pub fn evaluate(input: &str) -> Result<Vec<Observation>, String> {
    let mut results = Vec::new();
    for line in input.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [id, baseline, during, after] = fields.as_slice() else {
            return Err("expected an incident ID and three counts".into());
        };
        let spec = SUITE
            .iter()
            .find(|s| s.id == *id)
            .ok_or_else(|| format!("unknown incident {id}"))?;
        if results.iter().any(|r: &Observation| r.id == *id) {
            return Err(format!("duplicate incident {id}"));
        }
        let count = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("invalid count for {id}"))
        };
        let observed = [count(baseline)?, count(during)?, count(after)?];
        results.push(Observation {
            id: spec.id,
            metric: spec.metric,
            observed,
            expected: spec.expected,
            detected: observed[..2] == spec.expected[..2],
            recovered: observed[2] == spec.expected[2],
        });
    }
    if results.len() != SUITE.len() {
        return Err(format!(
            "incomplete suite: received {} of {} observations",
            results.len(),
            SUITE.len()
        ));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    const RUN: &str = "postgres-lock 0 2 0\npostgres-rollback 1 2 1\npostgres-standby 0 1 0\nredis-rollout 2 0 2\nredis-expiry 1 0 1\ncache-stale 0 2500 0\nnetwork_timeout 2 0 2\nnetwork_reset 2 0 2\n";

    #[test]
    fn recognizes_all_controls() {
        assert!(
            evaluate(RUN)
                .unwrap()
                .iter()
                .all(|r| r.detected && r.recovered)
        );
    }

    #[test]
    fn distinguishes_missing_impact_from_failed_recovery() {
        let input = RUN.replace("0 2 0", "0 0 0").replace("2 0 2", "2 0 0");
        let rows = evaluate(&input).unwrap();
        assert!(!rows[0].detected && rows[0].recovered);
        assert!(rows[3].detected && !rows[3].recovered);
    }

    #[test]
    fn rejects_ambiguous_or_partial_evidence() {
        for invalid in [
            "",
            "unknown 1 2 3",
            "postgres-lock x 1 0",
            "postgres-lock 1",
            &RUN.repeat(2),
        ] {
            assert!(evaluate(invalid).is_err());
        }
    }
}
