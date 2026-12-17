//! Guided Compose setup. Review an offline draft before saving or running it.
use crate::{
    onboarding::{self, Options, prompt, read_answer},
    ui, workflow,
};
use chaosys_core::{application, compose, faults, plan};
use std::path::Path;

fn choose(question: &str, count: usize) -> Result<usize, String> {
    loop {
        let answer = prompt(question)?;
        if answer.is_empty() {
            return Ok(0);
        }
        if let Ok(n) = answer.parse::<usize>()
            && (1..=count).contains(&n)
        {
            return Ok(n - 1);
        }
        ui::step("Try again", &format!("Choose a number from 1 to {count}"));
    }
}

fn confirm(question: &str) -> Result<bool, String> {
    loop {
        let Some(input) = read_answer(question)? else {
            return Ok(false);
        };
        match input.to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" | "" => return Ok(false),
            _ => ui::step("Try again", "Enter y or n"),
        }
    }
}

pub async fn setup(json: bool) -> Result<u8, String> {
    run(None, json).await
}

pub async fn assisted(preview: bool, json: bool) -> Result<u8, String> {
    run(Some(preview), json).await
}

async fn run(ai: Option<bool>, json: bool) -> Result<u8, String> {
    if ai == Some(true) {
        let dir = Path::new(".");
        let edges = compose::candidates(dir)?;
        if edges.is_empty() {
            return Err("No eligible dependency. Run chaosys discover.".into());
        }
        let advisor = crate::advisor::Advisor::new(&application::discover(dir)?, &edges)?;
        println!("{}", advisor.body);
        return Ok(0);
    }
    if json {
        return Err("Setup is interactive. Use chaosys init --compose with flags for JSON.".into());
    }
    let dir = Path::new(".");
    if dir
        .join("chaosys.yaml")
        .try_exists()
        .map_err(|_| "Cannot inspect existing plan.")?
    {
        return Err("chaosys.yaml already exists. Review it with chaosys plan.".into());
    }
    let mut routes = match compose::candidates(dir) {
        Ok(routes) if !routes.is_empty() => routes,
        unavailable => {
            let reason = unavailable
                .err()
                .unwrap_or_else(|| "No eligible HTTP dependency.".into());
            ui::step("Compose", &reason);
            if !confirm("Create a separate chaosys-lab from two prebuilt local images? [y/N]")? {
                return Err(
                    "Setup stopped. Run chaosys discover for compatibility details.".into(),
                );
            }
            let app = prompt("Application image and tag")?;
            let port = prompt("Application TCP port")?;
            let variable = prompt("Dependency variable ending in _URL")?;
            let dependency = prompt("HTTP dependency image and tag")?;
            let upstream = prompt("Dependency TCP port")?;
            if !confirm("Write chaosys-lab/compose.yaml and continue setup there? [y/N]")? {
                return Ok(0);
            }
            crate::fixture::prepare(&[&app, &port, &variable, &dependency, &upstream], false)?;
            // The CLI is a single-command process. All subsequent artifacts
            // and Docker preparations must use the new fixture directory.
            std::env::set_current_dir("chaosys-lab").map_err(|_| "Cannot enter chaosys-lab.")?;
            ui::step(
                "Working directory",
                "chaosys-lab · run future commands from that folder",
            );
            compose::candidates(dir)?
        }
    };
    let graph = application::discover(dir)?;
    let mut defaults = None;
    if ai.is_some() {
        if !crate::suggest::Planner::environment_override() && crate::ai_config::load()?.is_none() {
            if !confirm("No AI profile. Configure Azure Foundry now? [y/N]")? {
                return Err("No AI request sent. Use chaosys setup to continue offline.".into());
            }
            crate::ai_config::dispatch(&["ai"], false)?;
        }
        let advisor = crate::advisor::Advisor::new(&graph, &routes)?;
        ui::banner("AI setup  /  request preview");
        eprintln!("  Destination  {}", advisor.destination());
        eprintln!(
            "{}",
            serde_json::to_string_pretty(&advisor.body).map_err(|e| e.to_string())?
        );
        if confirm("Send this request to the configured model? Usage may incur charges [y/N]")? {
            let spinner = (!cfg!(windows))
                .then(|| ui::Spinner::start("Choosing a dependency, GET and fault order"));
            let result = advisor.propose().await;
            drop(spinner);
            match result {
                Ok(hint) => {
                    routes.swap(0, hint.edge);
                    defaults = Some(hint);
                }
                Err(e) => {
                    ui::outcome(false, "AI unavailable", &e);
                    if !confirm("Continue offline? [y/N]")? {
                        return Err("No plan written.".into());
                    }
                }
            }
        }
    }
    ui::banner("1/5  Choose a dependency");
    if defaults.is_some() {
        ui::step(
            "AI suggestion",
            "First dependency and default GET. Review both before saving.",
        );
    } else {
        ui::step(
            "Offline",
            "Nothing is written or started during the preview",
        );
    }
    for (n, b) in routes.iter().enumerate() {
        ui::step(
            &(n + 1).to_string(),
            &format!("{} → {} via {}", b.app, b.dependency, b.variable),
        );
    }
    let edge = &routes[choose("Dependency [1]", routes.len())?];

    ui::banner("2/5  Choose a read-only request");
    let default = defaults.as_ref().map_or_else(
        || onboarding::default_path(&graph),
        |hint| hint.path.as_str(),
    );
    ui::menu_item("Default GET", default);
    ui::step("Expect", "HTTP 200 before, during and after each fault");
    let mut options = Options::default();
    let mut preview = onboarding::draft(dir, Some(edge.clone()), "/", &options)?;
    let base = preview.target.clone();
    loop {
        let path = prompt("GET path (Enter for default)")?;
        let path = if path.is_empty() {
            default.to_owned()
        } else {
            path
        };
        preview.target = plan::target_with_path(&base, &path);
        if path.starts_with('/') && plan::validate(&preview).is_ok() {
            options.path = Some(path);
            break;
        }
        ui::step(
            "Try again",
            "Use a local path like /items/1 without a query or fragment",
        );
    }

    ui::banner("3/5  Check the response");
    ui::step("Optional", "Check a fixed JSON value in every phase");
    loop {
        let pointer = prompt("JSON pointer, e.g. /price (Enter for status only)")?;
        if pointer.is_empty() {
            break;
        }
        preview.experiments[0].field = Some(pointer.clone());
        preview.experiments[0].value = Some(serde_json::Value::Null);
        if plan::validate(&preview).is_err() {
            ui::step("Try again", "Start with / and escape ~ as ~0 or / as ~1");
            continue;
        }
        loop {
            let value = prompt(r#"Expected JSON, e.g. 20 or "ready""#)?;
            match onboarding::assertion(&pointer, &value) {
                Ok(pair) => {
                    options.assertion = Some(pair);
                    break;
                }
                Err(e) => ui::step("Try again", &e),
            }
        }
        break;
    }
    ui::step(
        "Trace",
        "Per-request evidence requires the app to forward x-chaosys-trace",
    );
    options.trace = confirm("Does the app forward it to this dependency? [y/N]")?;

    ui::banner("4/5  Choose a fault");
    ui::step("1", "Standard suite · HTTP 429, 500, 503 and delay");
    let choices: Vec<_> = faults::CATALOG
        .iter()
        .filter(|f| {
            options.assertion.is_some()
                || !matches!(
                    f.effect,
                    faults::Effect::MalformedJson
                        | faults::Effect::EmptyBody
                        | faults::Effect::MissingFields
                )
        })
        .collect();
    for (n, f) in choices.iter().enumerate() {
        ui::step(&format!("{}  {}", n + 2, f.id), f.description);
    }
    if options.assertion.is_none() {
        ui::step("Scope", "Invalid response bodies require a JSON assertion");
    }
    let extended = options.assertion.is_some();
    if extended {
        ui::step(
            &(choices.len() + 2).to_string(),
            "Full suite · all catalog faults, including invalid responses",
        );
    }
    if let Some(hint) = &defaults {
        ui::step("Suggested order", &hint.order.join(" → "));
        ui::step(
            "Scope",
            "Reorders the chosen suite. All selected checks stay enabled.",
        );
    }
    let choice = choose(
        "Fault or suite [1]",
        choices.len() + 1 + usize::from(extended),
    )?;
    if choice > choices.len() {
        options.extended = true;
    } else if choice > 0 {
        options.fault = Some(choices[choice - 1].id);
    }
    let mut plan = onboarding::draft(dir, Some(edge.clone()), default, &options)?;
    if let Some(hint) = defaults {
        crate::suggest::apply_order(&mut plan, &hint.order)?;
    }

    ui::banner("5/5  Review chaosys.yaml");
    ui::step(
        &edge.app,
        &format!(
            "{} → {}:{}",
            edge.variable, edge.dependency, edge.upstream_port
        ),
    );
    ui::step(
        "Isolation",
        "Private network, no published ports or host mounts",
    );
    ui::menu_item("Full GET target", &plan.target);
    workflow::list_plan(&plan);
    if let Some((pointer, value)) = &options.assertion {
        ui::step("Expected", &format!("{pointer} = {value}"));
    }
    if !options.trace || options.assertion.is_none() {
        ui::step(
            "Exploratory",
            "Readiness requires JSON equality and trace forwarding",
        );
    }
    if !confirm("Create chaosys.yaml? [y/N]")? {
        ui::step("Cancelled", "No plan written");
        return Ok(0);
    }
    plan::create(dir, &plan)?;
    ui::outcome(true, "Created", "chaosys.yaml");
    ui::step(
        "Run",
        "Start local images in a disposable Docker Compose project",
    );
    if confirm("Run these exploratory checks now? [y/N]")? {
        return crate::compose::execute("run", plan, false).await;
    }
    ui::step("Next", "chaosys doctor · then chaosys run");
    Ok(0)
}
