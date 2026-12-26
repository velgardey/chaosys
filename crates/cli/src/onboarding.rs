//! Offline onboarding. Discovery is advisory, only the strict Compose importer
//! may authorize a route. No images are built and no requests are issued here.
use crate::ui;
use chaosys_core::{
    application, compose,
    plan::{self, ComposeBinding},
};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::Path,
};

pub fn discover(json: bool) -> Result<u8, String> {
    let dir = Path::new(".");
    let graph = application::discover(dir)?;
    let (candidates, blocked) = match compose::candidates(dir) {
        Ok(edges) => (edges, None),
        Err(reason) => (Vec::new(), Some(reason)),
    };
    if json {
        let mut output = json!(graph);
        output["candidates"] = json!(candidates);
        output["isolation_blocker"] = json!(blocked);
        println!("{output}");
        return Ok(0);
    }
    ui::banner("Application map");
    for service in &graph.services {
        let health = if service.healthcheck {
            " · health check declared"
        } else {
            ""
        };
        ui::step(
            &service.name,
            &format!("{} · TCP {:?}{health}", service.kind, service.ports),
        );
        for change in &service.fixture_changes {
            ui::step("  Fixture", change);
        }
        for edge in graph.edges.iter().filter(|e| e.from == service.name) {
            ui::step(&format!("  ↳ {}", edge.to), &edge.source);
        }
    }
    for path in graph.routes {
        ui::step("GET", &path);
    }
    for warning in graph.warnings {
        ui::step("Scope", &warning);
    }
    ui::banner("Isolated HTTP tests");
    if let Some(reason) = blocked {
        ui::step("Unavailable", &reason);
    }
    for b in &candidates {
        ui::step(
            &format!("{} → {}", b.app, b.dependency),
            &format!("chaosys init --compose {} {}", b.app, b.variable),
        );
    }
    if !candidates.is_empty() {
        ui::step("Guided setup", "chaosys init --compose --guided");
    }
    Ok(0)
}

#[derive(Default)]
pub(crate) struct Options {
    pub(crate) fault: Option<&'static str>,
    pub(crate) path: Option<String>,
    pub(crate) assertion: Option<(String, Value)>,
    pub(crate) trace: bool,
    seed: Option<u32>,
    pub(crate) extended: bool,
    max_ms: Option<u64>,
    ai: Option<AiMode>,
}

impl Options {
    pub fn recommended(assertion: Option<(String, Value)>) -> Self {
        // Require trace evidence at runtime for any proposed business check.
        Self {
            trace: assertion.is_some(),
            extended: assertion.is_some(),
            assertion,
            ..Self::default()
        }
    }
}

enum AiMode {
    Preview,
    Rank,
}

pub(crate) fn assertion(pointer: &str, expected: &str) -> Result<(String, Value), String> {
    Ok((
        pointer.to_owned(),
        serde_json::from_str(expected).map_err(|_| "Expected a JSON value after the pointer.")?,
    ))
}

pub(crate) fn read_answer(question: &str) -> Result<Option<String>, String> {
    eprint!("  {question}  › ");
    io::stderr().flush().map_err(|_| "Cannot write prompt")?;
    let mut line = String::new();
    if io::stdin()
        .read_line(&mut line)
        .map_err(|_| "Cannot read input")?
        == 0
    {
        return Ok(None);
    }
    Ok(Some(line.trim().to_owned()))
}

pub(crate) fn prompt(question: &str) -> Result<String, String> {
    read_answer(question)?.ok_or_else(|| "Setup cancelled. No plan written.".into())
}

fn guided(routes: &[ComposeBinding], default_path: &str) -> Result<(usize, Options), String> {
    ui::banner("Choose a dependency");
    for (i, b) in routes.iter().enumerate() {
        ui::step(
            &(i + 1).to_string(),
            &format!("{} → {} via {}", b.app, b.dependency, b.variable),
        );
    }
    let index = prompt("Dependency number")?
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=routes.len()).contains(n))
        .ok_or("Choose a listed dependency number.")?
        - 1;
    ui::step("Default GET", default_path);
    let path = prompt("Safe GET path (Enter for default)")?;
    let pointer = prompt("JSON pointer to check (Enter for status only)")?;
    let assertion = if pointer.is_empty() {
        None
    } else {
        Some(assertion(&pointer, &prompt("Expected value as JSON")?)?)
    };
    let trace = match prompt("Does the app forward x-chaosys-trace? [y/N]")?.as_str() {
        "y" | "Y" => true,
        "" | "n" | "N" => false,
        _ => return Err("Expected y or n.".into()),
    };
    Ok((
        index,
        Options {
            path: (!path.is_empty()).then_some(path),
            assertion,
            trace,
            ..Options::default()
        },
    ))
}

fn flags(mut args: &[&str], suite: bool) -> Result<Options, String> {
    const USAGE: &str = "Use compose init [APP VARIABLE] [--path /route] [--assert POINTER JSON] [--trace] [--seed N] [--extended] [--max-ms N] [--ai-preview | --ai] or compose init --guided.";
    let mut options = Options::default();
    while !args.is_empty() {
        args = match args {
            ["--fault", id, rest @ ..] if suite && options.fault.is_none() => {
                options.fault = Some(
                    chaosys_core::faults::find(id)
                        .ok_or("Unknown HTTP fault. See chaosys faults.")?
                        .id,
                );
                rest
            }
            ["--path", path, rest @ ..] if options.path.is_none() => {
                options.path = Some(path.to_string());
                rest
            }
            ["--assert", pointer, expected, rest @ ..] if options.assertion.is_none() => {
                options.assertion = Some(assertion(pointer, expected)?);
                rest
            }
            ["--trace", rest @ ..] if !options.trace => {
                options.trace = true;
                rest
            }
            ["--seed", seed, rest @ ..] if options.seed.is_none() => {
                let n = seed
                    .parse()
                    .map_err(|_| "Expected an unsigned 32-bit fixture seed.")?;
                options.seed = Some(n);
                rest
            }
            ["--extended", rest @ ..] if !options.extended => {
                options.extended = true;
                rest
            }
            ["--max-ms", limit, rest @ ..] if options.max_ms.is_none() => {
                options.max_ms = Some(
                    limit
                        .parse()
                        .map_err(|_| "Expected an integer deadline in milliseconds.")?,
                );
                rest
            }
            [flag @ ("--ai" | "--ai-preview"), rest @ ..] if options.ai.is_none() => {
                options.ai = Some(if *flag == "--ai" {
                    AiMode::Rank
                } else {
                    AiMode::Preview
                });
                rest
            }
            _ => return Err(USAGE.into()),
        };
    }
    Ok(options)
}

pub(crate) fn default_path(graph: &application::Application) -> &str {
    match graph.routes.as_slice() {
        [only] if !graph.incomplete_routes && !only.contains(['{', '}']) => only,
        _ => "/",
    }
}

pub(crate) fn draft(
    dir: &Path,
    selection: Option<ComposeBinding>,
    default_path: &str,
    options: &Options,
) -> Result<plan::Plan, String> {
    let selected = selection
        .as_ref()
        .map(|b| (b.app.as_str(), b.variable.as_str()));
    let port = compose::detect_selected(dir, selected)?;
    let mut binding = match selection {
        Some(b) => b,
        None => compose::candidates(dir)?
            .into_iter()
            .next()
            .ok_or("No eligible dependency.")?,
    };
    let path = options.path.as_deref().unwrap_or(default_path);
    if !path.starts_with('/') {
        return Err("Use an absolute GET path.".into());
    }
    if options.extended && options.assertion.is_none() {
        return Err(
            "Extended tests include invalid HTTP 200 bodies. Supply --assert POINTER JSON.".into(),
        );
    }
    let mut plan = if options.extended || options.fault.is_some() {
        plan::expanded()
    } else {
        plan::simulator()
    };
    if let Some(id) = options.fault {
        plan.experiments.retain(|e| e.fault == id);
    }
    binding.seed = options.seed;
    if let Some(seed) = binding.seed {
        compose::prepare_selected(dir, port, Some((&binding.app, &binding.variable)))?
            .apply_seed(seed)?;
    }
    plan.compose = Some(binding);
    plan.target = format!("http://127.0.0.1:{port}{path}");
    for e in &mut plan.experiments {
        e.during = 200;
        e.max_ms = options.max_ms;
        e.correlate = options.trace;
        if let Some((pointer, value)) = &options.assertion {
            e.field = Some(pointer.clone());
            e.value = Some(value.clone());
        }
    }
    plan::validate(&plan)?;
    Ok(plan)
}

pub async fn init(args: &[&str], json: bool) -> Result<u8, String> {
    let dir = Path::new(".");
    let graph = application::discover(dir)?;
    let default_path = default_path(&graph);
    let interactive = args == ["--guided"];
    let (selection, options) = match args {
        ["--guided"] if json => return Err("Use noninteractive flags with --json.".into()),
        ["--guided"] => {
            let routes = compose::candidates(dir)?;
            let (index, options) = guided(&routes, default_path)?;
            (Some(routes[index].clone()), options)
        }
        [app, key, rest @ ..] if !app.starts_with("--") => {
            let binding = compose::candidates(dir)?
                .into_iter()
                .find(|b| b.app == *app && b.variable == *key)
                .ok_or("Unknown dependency. See chaosys discover.")?;
            (Some(binding), flags(rest, false)?)
        }
        _ => (None, flags(args, false)?),
    };
    let mut plan = draft(dir, selection, default_path, &options)?;
    if let Some(mode) = options.ai {
        let preview = matches!(mode, AiMode::Preview);
        if !preview
            && dir
                .join("chaosys.yaml")
                .try_exists()
                .map_err(|_| "Cannot inspect existing plan.")?
        {
            return Err("Plan already exists. No request sent.".into());
        }
        let result = crate::suggest::order_draft(&mut plan, &graph, preview).await?;
        if preview {
            println!("{result}");
            return Ok(0);
        }
    }
    if !json {
        crate::workflow::list_plan(&plan);
        if interactive && !matches!(prompt("Create chaosys.yaml? [y/N]")?.as_str(), "y" | "Y") {
            return Err("Setup cancelled. No plan written.".into());
        }
    }
    plan::create(dir, &plan)?;
    let ready = options.trace && options.assertion.is_some();
    if json {
        println!("{}", json!({"plan":plan,"has_gate_inputs":ready}));
    } else {
        ui::outcome(true, "Created", "chaosys.yaml");
        ui::step("Next", "Review chaosys plan, then run chaosys doctor");
        if ready {
            ui::step("Verify", "chaosys test");
        } else {
            ui::step(
                "Explore",
                "chaosys run · readiness needs a JSON assertion and trace forwarding",
            );
        }
    }
    Ok(0)
}

/// Secondary plans always require a traced business check. Planning here is
/// offline, even if a model is configured for the interactive wizard.
pub(crate) fn suite_draft(
    dir: &Path,
    edge: ComposeBinding,
    args: &[&str],
) -> Result<plan::Plan, String> {
    let mut options = flags(args, true)?;
    if options.fault.is_some() && options.extended {
        return Err("Choose either one --fault or the full --extended suite.".into());
    }
    if options.ai.is_some() {
        return Err("Suite add is offline. Use chaosys start for AI-assisted setup.".into());
    }
    let path = options
        .path
        .as_deref()
        .ok_or("Choose a safe GET using --path /route.")?;
    if options.assertion.is_none() {
        options.assertion = crate::contract::Contract::load(dir).suggest(path);
    }
    if options.assertion.is_none() {
        return Err("No usable example. Supply --assert POINTER JSON.".into());
    }
    options.trace = true;
    draft(dir, Some(edge), path, &options)
}
