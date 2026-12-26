//! Map uncovered bindings to reviewable local contract examples. No execution
//! path is reachable from advice. Even an accepted draft still needs suite run.
mod model;

use super::{Suite, inputs};
use crate::{
    advisor::{Advisor, category},
    compose,
    contract::Contract,
    inventory, onboarding, start,
    suggest::{self, Planner},
    ui,
};
use chaosys_core::{
    application,
    plan::{ComposeBinding, Plan},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Serialize)]
struct Candidate {
    path: String,
    #[serde(skip)]
    pointer: String,
    #[serde(skip)]
    value: Value,
}

impl Candidate {
    // Never put arbitrary JSON pointers or examples in the model context.
    fn field_kind(&self) -> &'static str {
        match self.pointer.as_str() {
            "/units" | "/in_stock" | "/inStock" | "/available" => "inventory",
            "/paid" | "/amount_cents" | "/amountCents" => "payment",
            "/total_cents" | "/totalCents" => "order",
            "/price_cents" | "/priceCents" => "pricing",
            _ => "flag",
        }
    }
    fn evidence(&self, edge: &ComposeBinding) -> &'static str {
        let k = kind(edge);
        if self.field_kind() == k {
            "matching field"
        } else if k != "other" && category(&self.path) == k {
            "matching route"
        } else {
            "unconfirmed association"
        }
    }
}

fn kind(edge: &ComposeBinding) -> &'static str {
    match category(&edge.variable) {
        "other" => category(&edge.dependency),
        label => label,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    dependency: usize,
    check: usize,
    ranked_fault_ids: Vec<String>,
}

fn local(edges: &[ComposeBinding], checks: &[Candidate]) -> Vec<Choice> {
    edges
        .iter()
        .enumerate()
        .filter_map(|(dependency, edge)| {
            let (check, _) = checks.iter().enumerate().min_by_key(|(_, c)| {
                (
                    c.field_kind() != kind(edge),
                    category(&c.path) == "monitoring",
                    kind(edge) == "other" || category(&c.path) != kind(edge),
                    c.field_kind() == "flag",
                )
            })?;
            Some(Choice {
                dependency,
                check,
                ranked_fault_ids: ["http-503", "missing-fields", "delay"]
                    .map(String::from)
                    .into(),
            })
        })
        .collect()
}

#[derive(Serialize)]
struct Suggestion<'a> {
    app: &'a str,
    variable: &'a str,
    #[serde(flatten)]
    check: &'a Candidate,
    evidence: &'static str,
    plan: Plan,
}

fn draft<'a>(
    dir: &Path,
    edge: &'a ComposeBinding,
    c: &'a Candidate,
    choice: &Choice,
) -> Result<Suggestion<'a>, String> {
    let options = onboarding::Options::recommended(Some((c.pointer.clone(), c.value.clone())));
    let mut plan = onboarding::draft(dir, Some(edge.clone()), &c.path, &options)?;
    suggest::apply_order(&mut plan, &choice.ranked_fault_ids)?;
    compose::prepare(dir, &plan)?;
    Ok(Suggestion {
        app: &edge.app,
        variable: &edge.variable,
        check: c,
        evidence: c.evidence(edge),
        plan,
    })
}

async fn ask(
    planner: &Planner,
    request: Value,
    edges: usize,
    checks: usize,
    json: bool,
) -> Result<Vec<Choice>, String> {
    if !json {
        ui::menu_item(
            "Privacy",
            "One request with counts, broad categories and indexes. These can reveal business context. Paths and example values stay local.",
        );
        if !start::consent(&planner.destination(), &request)? {
            return Err("Request declined.".into());
        }
    }
    let _progress = (!json).then(|| ui::Spinner::start("Prioritizing uncovered dependencies"));
    let answer = planner.complete(request).await?;
    model::parse(&answer, edges, checks)
}

fn candidates(dir: &Path) -> Result<Vec<Candidate>, String> {
    let contract = Contract::load(dir);
    Ok(Advisor::paths(&application::discover(dir)?)
        .into_iter()
        .flat_map(|path| {
            contract
                .examples(&path)
                .into_iter()
                .map(move |(pointer, value)| Candidate {
                    path: path.clone(),
                    pointer,
                    value,
                })
        })
        .take(64)
        .collect())
}

#[derive(PartialEq)]
enum Mode {
    Offline,
    Preview,
    Assisted,
}

pub(super) async fn run(dir: &Path, args: &[&str], json: bool) -> Result<u8, String> {
    let (mode, review) = match args {
        [] => (Mode::Offline, false),
        ["--ai-preview"] => (Mode::Preview, false),
        ["--ai"] => (Mode::Assisted, false),
        ["--review"] if !json => (Mode::Offline, true),
        ["--ai", "--review"] | ["--review", "--ai"] if !json => (Mode::Assisted, true),
        _ => return Err("Use chaosys suite advise [--ai-preview | --ai] [--review]. Review requires interactive output and cannot accompany preview.".into()),
    };
    let suite = Suite::discover(dir)?;
    let slots = inputs::MAX_PLANS - suite.members.len();
    let edges = &suite.uncovered[..slots.min(suite.uncovered.len())];
    let checks = candidates(dir)?;
    let mut selected = None;
    let mut note = if let Some(reason) = suite.blocker.as_deref() {
        Some(reason)
    } else if suite.uncovered.is_empty() {
        Some("No uncovered eligible HTTP dependencies.")
    } else if slots == 0 {
        Some("Suite full. Review existing plans first.")
    } else if checks.is_empty() {
        Some("No suitable static GET examples. Use suite add with --path and --assert.")
    } else {
        None
    };
    if mode != Mode::Offline && note.is_none() {
        let prepared = Planner::load().and_then(|planner| {
            let request = model::request(&planner, edges, &checks, inventory::scan(dir)?.summary());
            Ok((planner, request))
        });
        if mode == Mode::Preview {
            let (planner, request) = prepared?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"destination":planner.destination(),"request":request})
                )
                .map_err(|_| "Cannot encode preview.")?
            );
            return Ok(0);
        }
        let response = match prepared {
            Ok((planner, request)) => ask(&planner, request, edges.len(), checks.len(), json).await,
            Err(error) => Err(error),
        };
        match response {
            Ok(choices) => selected = Some(choices),
            Err(_) => note = Some("No validated model response. Using local suggestions."),
        }
    }
    let (source, choices) = match selected {
        Some(choices) => ("ai", choices),
        None => ("local", local(edges, &checks)),
    };
    let suggestions = choices
        .iter()
        .map(|choice| {
            draft(
                dir,
                edges
                    .get(choice.dependency)
                    .ok_or("Unknown dependency in advice.")?,
                checks.get(choice.check).ok_or("Unknown check in advice.")?,
                choice,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let remaining = suite.uncovered.len() - suggestions.len();
    if json {
        println!(
            "{}",
            json!({"source":source,"note":note,"suggestions":suggestions,"without_suggestion":remaining,"executed":false})
        );
    } else {
        ui::banner(&format!("Suite advice  /  {source}"));
        if let Some(message) = note {
            ui::step("Advice", message)
        }
        if remaining > 0 {
            ui::menu_item("Without a draft", &remaining.to_string());
        }
        present(dir, &suggestions, review, source)?;
    }
    Ok(0)
}

fn present(dir: &Path, rows: &[Suggestion<'_>], review: bool, source: &str) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    ui::step(
        "Review",
        "Confirm each GET is safe, exercises the dependency and forwards x-chaosys-trace. Examples may differ from actual data.",
    );
    for row in rows {
        ui::menu_item(
            row.variable,
            &format!("{} · GET {} · {}", row.app, row.check.path, row.evidence),
        );
        ui::menu_item(
            "Expect",
            &format!("HTTP 200 · {} = {}", row.check.pointer, row.check.value),
        );
        ui::menu_item(
            "Faults",
            &row.plan
                .experiments
                .iter()
                .map(|e| e.fault.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        if review {
            let Some(name) = onboarding::read_answer(
                "Save in chaosys.d? Enter a plan name or leave blank to skip",
            )?
            else {
                break;
            };
            if !name.is_empty() {
                let filename = format!("{name}.yaml");
                super::save(dir, &filename, &row.plan)?;
                ui::outcome(true, "Saved", &format!("chaosys.d/{filename}"));
            }
        }
    }
    ui::step(
        "Next",
        if review {
            "Review with chaosys suite. Nothing executed."
        } else if source == "ai" {
            "For interactive saving, use --ai --review together. A new request may produce different advice."
        } else {
            "Use chaosys suite advise --review to save local drafts."
        },
    );
    Ok(())
}
