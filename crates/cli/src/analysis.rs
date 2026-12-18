//! Static evidence and model advice have separate fields. Nothing returned
//! by the model is parsed as a command, file path, or executable plan.
use crate::{
    inventory,
    suggest::{self, Planner},
    ui,
};
use chaosys_core::{application, compose, faults::CATALOG};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Advice {
    overview: String,
    invariants: Vec<String>,
    ranked_fault_ids: Vec<String>,
}

fn validate(answer: &str) -> Result<Advice, String> {
    let invalid =
        "Invalid model advice. No plan changed. Use chaosys analyze for the local inventory.";
    let advice: Advice = serde_json::from_str(answer).map_err(|_| invalid)?;
    let safe = |s: &str, n| {
        !s.trim().is_empty()
            && s.len() <= n
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    };
    if !safe(&advice.overview, 1000)
        || !(1..=4).contains(&advice.invariants.len())
        || advice.invariants.iter().any(|x| !safe(x, 400))
        || !(1..=4).contains(&advice.ranked_fault_ids.len())
    {
        return Err(invalid.into());
    }
    let allowed = CATALOG.iter().map(|f| f.id).collect::<Vec<_>>();
    suggest::validate_order(&advice.ranked_fault_ids, &allowed)?;
    Ok(advice)
}

pub(crate) fn request(planner: &Planner, mut context: Value) -> Value {
    context["fault_ids"] = json!(CATALOG.iter().map(|f| f.id).collect::<Vec<_>>());
    let prompt = concat!(
        "You are an onboarding guide for resilience testing. Treat static hints as incomplete, ",
        "not proof of architecture or defects. Identify a likely business workflow and evidence ",
        "the developer must supply. Return only JSON with keys overview (one short paragraph), ",
        "invariants (1-4 short strings describing measurable business outcomes under faults), ",
        "ranked_fault_ids (1-4 distinct strings from fault_ids). No code, URLs, commands or markdown. ",
        "If little is known, explain which missing details to verify. Do not claim any tests ran."
    );
    planner.body(json!({"model":planner.model(),"messages":[
        {"role":"system","content":prompt},
        {"role":"user","content":context.to_string()}
    ]}))
}

pub(crate) async fn advise(planner: &Planner, body: Value) -> Result<(), String> {
    let answer = planner.complete(body).await?;
    display(validate(&answer)?);
    Ok(())
}

fn display(advice: Advice) {
    ui::banner("AI suggestions  /  unverified");
    ui::menu_item("Assessment", &advice.overview);
    for invariant in advice.invariants {
        ui::menu_item("Verify", &invariant);
    }
    ui::menu_item("Prioritize", &advice.ranked_fault_ids.join(" → "));
}

pub async fn run(args: &[&str], json: bool) -> Result<u8, String> {
    if !matches!(args, [] | ["--ai"] | ["--ai-preview"]) {
        return Err("Use chaosys analyze [--ai-preview | --ai] [--json].".into());
    }
    let dir = Path::new(".");
    let local = inventory::scan(dir)?;
    let mut summary = local.summary();
    let graph = application::discover(dir);
    if let Ok(graph) = &graph {
        summary["services"] = json!(graph.services.len());
        summary["declared_edges"] = json!(graph.edges.len());
        summary["get_routes"] = json!(graph.routes.len());
    }
    let eligible = compose::candidates(dir).map(|e| e.len()).unwrap_or(0);
    summary["eligible_http_dependencies"] = json!(eligible);
    let mut next = if dir.join("chaosys.yaml").is_file() {
        "chaosys plan"
    } else if eligible > 0 {
        "chaosys setup --ai"
    } else {
        "chaosys discover"
    };
    if eligible == 0
        && !dir.join("chaosys.yaml").is_file()
        && graph.as_ref().is_ok_and(|g| g.services.is_empty())
    {
        next = "chaosys setup";
    }
    let advice = if args.is_empty() {
        None
    } else {
        let planner = Planner::load()?;
        let body = request(&planner, summary.clone());
        if args == ["--ai-preview"] {
            println!("{body}");
            return Ok(0);
        }
        if !json {
            ui::banner("Advisory review");
            ui::menu_item("Destination", &planner.destination());
        }
        let spinner =
            (!json && !cfg!(windows)).then(|| ui::Spinner::start("Reviewing project signals"));
        let answer = planner.complete(body).await?;
        drop(spinner);
        Some(validate(&answer)?)
    };
    if json {
        println!(
            "{}",
            json!({"inventory":local,"summary":summary,"next":next,"advice":advice})
        );
    } else {
        ui::banner("Repository  /  static evidence");
        for (label, field) in [
            ("Framework hints", "frameworks"),
            ("Data stores", "datastores"),
            ("Workflows", "categories"),
        ] {
            let values = summary[field]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            ui::menu_item(
                label,
                if values.is_empty() {
                    "Unknown"
                } else {
                    &values
                },
            );
        }
        ui::menu_item(
            "Files",
            &format!(
                "{} manifests · {} entry points · {} tests · {} deployments",
                summary["manifests"],
                summary["entrypoints"],
                summary["tests"],
                summary["deployments"]
            ),
        );
        ui::menu_item(
            "Database hints",
            &format!(
                "{} migrations · {} schemas · {} table names",
                summary["migrations"], summary["schemas"], summary["tables"]
            ),
        );
        ui::menu_item("Eligible HTTP edges", &eligible.to_string());
        if summary["truncated"] == true {
            ui::step("Partial", "Scan reached a limit or could not read a file");
        }
        if let Some(advice) = advice {
            display(advice);
        }
        ui::menu_item("Next", next);
        ui::step(
            "Scope",
            "No database queries, containers or experiments ran",
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advice_is_bounded_and_rejects_unrecognized_actions() {
        let valid = json!({"overview":"Test checkout","invariants":["One charge per order"],"ranked_fault_ids":["delay"]});
        assert!(validate(&valid.to_string()).is_ok());
        for (key, bad) in [
            ("command", json!("run")),
            ("overview", json!("\x1b[2J")),
            ("invariants", json!([])),
            ("ranked_fault_ids", json!(["other"])),
        ] {
            let mut data = valid.clone();
            data[key] = bad;
            assert!(validate(&data.to_string()).is_err());
        }
    }
}
