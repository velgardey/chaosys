//! One-session consent, local evidence, at most one model call, then a plan review.
//! The model can only reorder known faults and choose indexed local candidates.
use crate::{
    advisor::{self, Advisor, Defaults},
    analysis,
    contract::Contract,
    inventory,
    onboarding::{self, Options, prompt, read_answer},
    suggest::{self, Planner},
    ui,
};
use chaosys_core::{
    application, compose,
    plan::{self, ComposeBinding},
};
use serde_json::{Value, json};
use std::path::Path;

struct Privacy {
    source: bool,
    ai: bool,
}

fn privacy() -> Result<Option<Privacy>, String> {
    ui::banner("Start  /  Privacy for this session");
    ui::menu_item(
        "Project",
        "Inspect filenames, manifests, deployments, OpenAPI and database schemas locally.",
    );
    ui::menu_item(
        "Source",
        "Also inspect bounded source files locally for resilience patterns.",
    );
    ui::menu_item(
        "AI",
        "Review before sending counts, fixed categories and numbered choices. These may reveal business context. No source text, paths, table names or examples are sent.",
    );
    ui::menu_item("1  Local", "Project only");
    ui::menu_item("2  Local + source", "Deeper scan, no network");
    ui::menu_item("3  AI", "Project summary");
    ui::menu_item("4  AI + source", "Project summary and resilience hints");
    loop {
        match read_answer("Choose 1–4 or Enter to exit without scanning")?.as_deref() {
            None | Some("" | "q" | "0") => return Ok(None),
            Some(choice @ ("1" | "2" | "3" | "4")) => {
                return Ok(Some(Privacy {
                    ai: matches!(choice, "3" | "4"),
                    source: matches!(choice, "2" | "4"),
                }));
            }
            _ => ui::step("Try again", "Choose a listed privacy option"),
        }
    }
}

pub(crate) fn consent(destination: &str, body: &Value) -> Result<bool, String> {
    ui::menu_item("Destination", destination);
    ui::menu_item("Model", body["model"].as_str().unwrap_or_default());
    loop {
        match read_answer("Send one request? Charges may apply [y/N/p preview]")?.as_deref() {
            Some("p") => eprintln!(
                "{}",
                serde_json::to_string_pretty(body).map_err(|_| "Cannot preview request")?
            ),
            Some("y" | "Y" | "yes") => return Ok(true),
            Some("" | "n" | "N" | "no") | None => return Ok(false),
            _ => ui::step("Try again", "Enter y, n or p"),
        }
    }
}

async fn recommend(
    edges: &[ComposeBinding],
    paths: &[String],
    summary: Value,
) -> Result<Option<Defaults>, String> {
    let planner = Planner::load()?;
    if edges.is_empty() {
        let body = analysis::request(&planner, summary);
        if consent(&planner.destination(), &body)? {
            let _progress = ui::Spinner::start("Identifying business checks");
            analysis::advise(&planner, body).await?;
        }
        return Ok(None);
    }
    let advisor = Advisor::from_evidence(planner, edges, paths.to_vec(), summary);
    if !consent(&advisor.destination(), &advisor.body)? {
        return Ok(None);
    }
    let _progress = ui::Spinner::start("Prioritizing experiments");
    advisor.propose().await.map(Some)
}

fn local_choice(
    edges: &[ComposeBinding],
    paths: &[String],
    contract: &Contract,
    order: Vec<String>,
) -> Result<Defaults, String> {
    // Stable ties preserve discovery order. Prefer verifiable business responses.
    let path = paths
        .iter()
        .min_by_key(|p| {
            (
                advisor::category(p) == "monitoring",
                contract.suggest(p).is_none(),
                advisor::category(p) == "other",
            )
        })
        .ok_or("No GET candidate. Use chaosys setup to choose one.")?;
    let kind = advisor::category(path);
    let edge = edges
        .iter()
        .position(|e| kind != "other" && advisor::category(&e.variable) == kind)
        .unwrap_or(0);
    Ok(Defaults {
        edge,
        path: path.clone(),
        order,
    })
}

pub async fn run(json: bool) -> Result<u8, String> {
    if json {
        return Err(
            "Start is interactive. Use chaosys analyze --json for offline evidence.".into(),
        );
    }
    let Some(scope) = privacy()? else {
        return Ok(0);
    };
    let dir = Path::new(".");
    if dir
        .join("chaosys.d")
        .try_exists()
        .map_err(|_| "Cannot inspect existing suite.")?
    {
        ui::step(
            "Existing suite",
            "Reviewing locally. No model request sent.",
        );
        return crate::suite::dispatch(&[], false).await;
    }
    if dir
        .join("chaosys.yaml")
        .try_exists()
        .map_err(|_| "Cannot check for chaosys.yaml")?
    {
        ui::step(
            "Existing plan",
            "Preserved chaosys.yaml. No model request sent.",
        );
        if compose::candidates(dir).is_ok_and(|edges| edges.len() > 1) {
            ui::menu_item(
                "Multiple dependencies",
                "Try chaosys suite advise --review to draft missing dependency checks.",
            );
        }
        return crate::workflow::dispatch(&["plan"], false).await;
    }
    let inventory = if scope.source {
        inventory::scan_for_planning(dir)?
    } else {
        inventory::scan(dir)?
    };
    let mut summary = inventory.summary();
    ui::banner("Discovery  /  local evidence");
    for key in ["frameworks", "datastores", "categories"] {
        let labels = summary[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if !labels.is_empty() {
            ui::menu_item(key, &labels.join(", "));
        }
    }
    if scope.source {
        let signals = inventory.planning_signals();
        ui::menu_item(
            "Source hints",
            &format!("{} files · {}", signals["source_files"], signals["hints"]),
        );
        summary["source"] = signals;
    }
    if summary["truncated"] == true {
        ui::step(
            "Partial",
            "Local scan reached a limit or skipped unreadable files",
        );
    }
    let graph = application::discover(dir)?;
    let edges = compose::candidates(dir).unwrap_or_else(|reason| {
        ui::menu_item("Isolation blocker", &reason);
        Vec::new()
    });
    if edges.len() > 1 {
        ui::menu_item(
            "Scope",
            "This draft targets one dependency. Use chaosys suite after saving to cover the remaining dependencies.",
        );
    }
    if graph
        .services
        .iter()
        .any(|s| matches!(s.kind.as_str(), "postgres" | "redis"))
    {
        ui::menu_item(
            "Database controls",
            "Preview separate disposable fixtures with chaosys suite.",
        );
    }
    let mut paths = Advisor::paths(&graph);
    if paths.is_empty() && scope.source {
        paths = inventory.source_routes();
        if !paths.is_empty() {
            ui::menu_item(
                "Inferred GETs",
                "From literal source declarations. Verify the selected service and any router prefix before running.",
            );
        }
    }
    let contract = Contract::load(dir);
    ui::menu_item(
        "Scope",
        &format!(
            "{} services · {} eligible HTTP dependencies · {} static GET candidates",
            graph.services.len(),
            edges.len(),
            paths.len()
        ),
    );
    if paths.len() < graph.routes.len() || graph.incomplete_routes || edges.len() > 64 {
        ui::menu_item(
            "Partial map",
            "Only supported static GETs and up to 64 choices per list can be proposed.",
        );
    }
    summary["services"] = json!(graph.services.len());
    summary["declared_edges"] = json!(graph.edges.len());
    summary["eligible_http_dependencies"] = json!(edges.len());
    summary["static_gets"] = json!(paths.len());
    summary["routes_with_example"] = json!(
        paths
            .iter()
            .enumerate()
            .filter_map(|(i, p)| contract.suggest(p).map(|_| i))
            .collect::<Vec<_>>()
    );
    if !edges.is_empty() && paths.is_empty() {
        let path = prompt("No static GET found. Enter a safe test path such as /catalog")?;
        if path.is_empty() {
            return Ok(0);
        }
        let mut probe = plan::simulator();
        probe.target = format!("http://127.0.0.1:8000{path}");
        plan::validate(&probe)?;
        if !path.starts_with('/') {
            return Err("Use an absolute GET path.".into());
        }
        paths.push(path);
    }
    let suggested = if scope.ai {
        recommend(&edges, &paths, summary)
            .await
            .unwrap_or_else(|error| {
                ui::menu_item("Continuing locally", &error);
                None
            })
    } else {
        None
    };
    if edges.is_empty() {
        ui::menu_item(
            "No runnable plan",
            "Run chaosys discover for compatibility details or chaosys setup to prepare an isolated pair of local images.",
        );
        return Ok(0);
    }
    let choice = if let Some(choice) = suggested {
        ui::step("AI recommendation", "Validated local choices and fault IDs");
        choice
    } else {
        ui::step(
            "Local recommendation",
            "Prefer a business GET with a checkable example",
        );
        local_choice(&edges, &paths, &contract, inventory.priorities())?
    };
    review(&edges[choice.edge], choice, &contract).await
}

async fn review(
    edge: &ComposeBinding,
    choice: Defaults,
    contract: &Contract,
) -> Result<u8, String> {
    ui::banner("Recommended experiment  /  review");
    ui::menu_item(
        "Selected dependency",
        &format!("{} → {} via {}", edge.app, edge.dependency, edge.variable),
    );
    ui::menu_item("GET", &choice.path);
    let assertion = if let Some(example) = contract.suggest(&choice.path) {
        ui::menu_item(
            "OpenAPI example",
            "Check that the example matches your synthetic fixture.",
        );
        Some(example)
    } else {
        let field =
            prompt("No usable example. JSON pointer such as /price_cents (Enter for status only)")?;
        if field.is_empty() {
            None
        } else {
            Some(onboarding::assertion(
                &field,
                &prompt("Expected synthetic JSON value")?,
            )?)
        }
    };
    let options = Options::recommended(assertion);
    let mut plan = onboarding::draft(Path::new("."), Some(edge.clone()), &choice.path, &options)?;
    suggest::apply_order(&mut plan, &choice.order)?;
    if let Some((pointer, expected)) = &options.assertion {
        ui::menu_item(
            "Expected each phase",
            &format!("HTTP 200 · {pointer} = {expected}"),
        );
        ui::menu_item(
            "Evidence",
            "Requires x-chaosys-trace forwarding. Missing evidence cannot pass.",
        );
    } else {
        ui::menu_item(
            "Exploratory only",
            "HTTP 200 before, during and after each fault. No business assertion or readiness verdict.",
        );
    }
    ui::menu_item(
        "Fault order",
        &plan
            .experiments
            .iter()
            .map(|e| e.fault.as_str())
            .collect::<Vec<_>>()
            .join(" → "),
    );
    ui::menu_item(
        "Run scope",
        "Starts the isolated Compose project with local images. Verify this GET is safe to repeat. No write method is enabled.",
    );
    let run = match read_answer("Save chaosys.yaml [s], save and run [r], or Enter to cancel")?
        .as_deref()
    {
        Some("s") => false,
        Some("r") => true,
        _ => {
            ui::step(
                "Cancelled",
                "No plan written. Use chaosys setup to customize.",
            );
            return Ok(0);
        }
    };
    plan::create(Path::new("."), &plan)?;
    ui::outcome(true, "Created", "chaosys.yaml");
    let action = if options.trace { "check" } else { "run" };
    if run {
        return crate::compose::execute(action, plan, false).await;
    }
    ui::step("Next", &format!("chaosys {action}"));
    Ok(0)
}
