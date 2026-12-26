//! The provider sees only fixed labels and indexes. Validate the complete
//! response before using any of it, including choices for later dependencies.
use super::{Candidate, Choice, kind};
use crate::{
    advisor::category,
    suggest::{self, Planner},
};
use chaosys_core::{faults::CATALOG, plan::ComposeBinding};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    choices: Vec<Choice>,
}

pub(super) fn request(
    planner: &Planner,
    edges: &[ComposeBinding],
    candidates: &[Candidate],
    repository: Value,
) -> Value {
    let dependencies = edges
        .iter()
        .enumerate()
        .map(|(index, edge)| json!({"index":index,"kind":kind(edge)}))
        .collect::<Vec<_>>();
    let checks = candidates
        .iter()
        .enumerate()
        .map(|(index, c)| {
            json!({
                "index":index,
                "route_kind":category(&c.path),
                "field_kind":c.field_kind()
            })
        })
        .collect::<Vec<_>>();
    let faults = CATALOG.iter().map(|f| f.id).collect::<Vec<_>>();
    let context = json!({"repository":repository,"dependencies":dependencies,"checks":checks,"fault_ids":faults});
    let instruction = concat!(
        "Prioritize uncovered dependencies by business risk. For each dependency index exactly once, ",
        "choose the check index most likely to expose loss of its business data. Match field semantics ",
        "before route hints. Prefer business fields to generic flags. Hints are uncertain. ",
        "Rank one to four distinct supplied fault IDs per dependency, considering delays, outages ",
        "and silent corruption under HTTP 200. Return JSON only: choices is an ordered array ",
        "of objects with integer dependency, integer check and string array ranked_fault_ids."
    );
    let mut body = planner.body(json!({"model":planner.model(),"messages":[
        {"role":"system","content":instruction},{"role":"user","content":context.to_string()}
    ]}));
    if !matches!(planner, Planner::Environment(_)) {
        body["response_format"] = json!({"type":"json_schema","json_schema":{
            "name":"suite_advice","strict":true,"schema":{
                "type":"object","additionalProperties":false,"required":["choices"],
                "properties":{"choices":{"type":"array","items":{
                    "type":"object","additionalProperties":false,
                    "required":["dependency","check","ranked_fault_ids"],
                    "properties":{"dependency":{"type":"integer"},"check":{"type":"integer"},
                        "ranked_fault_ids":{"type":"array","items":{"type":"string","enum":faults}}}
                }}}
            }
        }});
    }
    body
}

pub(super) fn parse(answer: &str, edges: usize, checks: usize) -> Result<Vec<Choice>, String> {
    let Response { choices } =
        serde_json::from_str(answer).map_err(|_| "Invalid suite response.")?;
    let allowed = CATALOG.iter().map(|f| f.id).collect::<Vec<_>>();
    let mut seen = HashSet::new();
    if choices.len() != edges {
        return Err("Incomplete advice.".into());
    }
    for choice in &choices {
        if choice.dependency >= edges
            || !seen.insert(choice.dependency)
            || choice.check >= checks
            || !(1..=4).contains(&choice.ranked_fault_ids.len())
        {
            return Err("Invalid suite selection.".into());
        }
        suggest::validate_order(&choice.ranked_fault_ids, &allowed)?;
    }
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_whole_batch_before_using_choices() {
        let a = json!({"dependency":1,"check":0,"ranked_fault_ids":["delay"]});
        let b = json!({"dependency":0,"check":1,"ranked_fault_ids":["http-503"]});
        let batch = |rows: Value| parse(&json!({"choices":rows}).to_string(), 2, 2);
        assert_eq!(batch(json!([a, b])).unwrap()[0].dependency, 1);
        assert!(batch(json!([a])).is_err());
        for (field, bad) in [
            ("dependency", json!(1)),
            ("dependency", json!(2)),
            ("check", json!(-1)),
            ("check", json!(2)),
            ("command", json!("run")),
            ("ranked_fault_ids", json!(["unknown"])),
            ("ranked_fault_ids", json!(["delay", "delay"])),
            ("ranked_fault_ids", json!([])),
        ] {
            let mut invalid = b.clone();
            invalid[field] = bad;
            assert!(batch(json!([a, invalid])).is_err());
        }
    }
}
