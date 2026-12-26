//! Host project files stay outside the worker. Only the validated plan travels over stdin.
#[cfg(any(unix, windows))]
mod docker;

#[cfg(not(any(unix, windows)))]
mod docker {
    pub async fn execute(
        _: &chaosys_core::compose::Prepared,
        _: &super::Plan,
        _: bool,
        _: bool,
    ) -> Result<serde_json::Value, String> {
        Err("Compose execution requires Linux, macOS or Windows".into())
    }
}

use crate::{check, engine, run_report::Report, session::Session, ui, workflow};
use chaosys_core::{
    compose, discovery,
    plan::{self, Plan},
    verification::ResultRow,
};
use serde_json::json;
use std::{io::Read, path::Path, time::Duration};

pub async fn dispatch(action: &str, json: bool) -> Result<u8, String> {
    let plan = plan::load(Path::new("chaosys.yaml"))?;
    execute(action, plan, json).await
}

pub async fn execute(action: &str, plan: Plan, json: bool) -> Result<u8, String> {
    execute_with(action, plan, json, None, false).await
}

pub async fn approved(json: bool) -> Result<u8, String> {
    let plan = plan::load(Path::new("chaosys.yaml"))?;
    if plan.compose.is_none() || !plan.experiments.iter().any(|e| e.write.is_some()) {
        return Err("--allow-writes requires a reviewed Compose write plan.".into());
    }
    execute_with("check", plan, json, None, true).await
}

pub async fn execute_with(
    action: &str,
    plan: Plan,
    json: bool,
    regression: Option<crate::regression::Regression>,
    allow_writes: bool,
) -> Result<u8, String> {
    let dir = Path::new(".");
    if !json {
        ui::banner("Isolated Compose");
    }
    if !matches!(action, "plan" | "doctor" | "run" | "check") {
        return Err("Use chaosys compose init, plan, doctor, run or check".into());
    }

    let writes = plan.experiments.iter().any(|e| e.write.is_some());
    if writes && action != "plan" && !(action == "check" && allow_writes) {
        return Err("This plan writes synthetic data. Review chaosys plan, then use chaosys test --allow-writes or chaosys regress --allow-writes. Doctor and exploratory runs never send writes.".into());
    }
    let prepared = prepare(dir, &plan)?;
    if !json && let Some(seed) = plan.compose.as_ref().and_then(|b| b.seed) {
        ui::step("Fixture seed", &seed.to_string());
    }
    let services: Vec<_> = prepared.document["services"]
        .as_object()
        .ok_or("Invalid service graph")?
        .keys()
        .filter(|name| *name != "chaosys-cli")
        .collect();
    if !json {
        ui::step(
            "Services",
            &services
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        ui::step(
            "Route",
            &format!("{} → proxy → {}", prepared.app, prepared.dependency),
        );
        ui::step(
            "Override",
            &format!("{} → http://127.0.0.1:47112", prepared.variable),
        );
    }
    if action == "plan" {
        if json {
            let mut preview = json!(plan);
            if let Some(experiments) = preview["experiments"].as_array_mut() {
                for e in experiments {
                    if e.get("write").is_some() {
                        e["write"]["body"] = json!("[redacted]");
                    }
                }
            }
            println!(
                "{}",
                json!({"app":prepared.app,"dependency":prepared.dependency,
                "variable":prepared.variable,"upstream":prepared.upstream,"plan":preview,
                "services":services,"internal_network":true,"published_ports":[]})
            );
        } else {
            workflow::list_plan(&plan);
            ui::step(
                "Isolation",
                "Private network, no published ports or host mounts",
            );
        }
        return Ok(0);
    }
    let inventory = discovery::discover(dir)?;
    let output = docker::execute(&prepared, &plan, action == "doctor", json).await?;
    if action == "doctor" {
        if output["ready"] != true {
            return Err("Worker did not verify readiness".into());
        }
        if json {
            println!("{output}");
        } else {
            ui::outcome(
                true,
                "Ready",
                "Application baseline and upstream GET verified",
            );
        }
        return Ok(0);
    }
    let rows = observations(&plan, output, json)?;
    if action == "check" {
        return check::finish(
            plan,
            inventory,
            rows,
            json,
            Some(&prepared.upstream),
            regression,
        );
    }
    let report = Report {
        planned: plan.experiments.len(),
        target: plan.target,
        results: rows,
    };
    report.save()?;
    Ok(report.render(json, false))
}

/// Resolve the exact isolated graph before any container is started.
pub(crate) fn prepare(dir: &Path, plan: &Plan) -> Result<compose::Prepared, String> {
    let port = reqwest::Url::parse(&plan.target)
        .ok()
        .and_then(|u| u.port_or_known_default())
        .ok_or("Invalid target port")?;
    let selected = plan
        .compose
        .as_ref()
        .map(|b| (b.app.as_str(), b.variable.as_str()));
    let mut prepared = compose::prepare_selected(dir, port, selected)?;
    if let Some(binding) = &plan.compose
        && prepared.upstream != format!("http://{}:{}", binding.dependency, binding.upstream_port)
    {
        return Err(
            "Compose dependency changed. Review the service and port in the selected plan.".into(),
        );
    }
    if let Some(seed) = plan.compose.as_ref().and_then(|b| b.seed) {
        prepared.apply_seed(seed)?;
    }
    Ok(prepared)
}

fn observations(
    plan: &Plan,
    output: serde_json::Value,
    json: bool,
) -> Result<Vec<ResultRow>, String> {
    let rows: Vec<ResultRow> =
        serde_json::from_value(output).map_err(|_| "Invalid worker observations")?;
    if rows.is_empty()
        || rows.len() > plan.experiments.len()
        || rows
            .iter()
            .zip(&plan.experiments)
            .any(|(r, e)| r.id != e.id || r.fault != e.fault)
    {
        return Err("Unexpected worker observations".into());
    }
    if !json {
        for row in &rows {
            engine::display(row);
        }
    }
    Ok(rows)
}

/// Suite members have no write capability, even if a caller bypasses input validation.
pub(crate) async fn suite_check(
    prepared: &compose::Prepared,
    plan: Plan,
    inventory: discovery::Inventory,
    json: bool,
) -> Result<crate::archive::Report, String> {
    if plan.compose.is_none() || plan.experiments.iter().any(|e| e.write.is_some()) {
        return Err("Suites accept only isolated Compose GET plans.".into());
    }
    let output = docker::execute(prepared, &plan, false, json).await?;
    let rows = observations(&plan, output, json)?;
    check::assess(plan, inventory, rows, Some(&prepared.upstream))
}

/// Run inside the app network namespace. Revalidate inputs at the process boundary.
pub async fn worker(upstream: &str, allow_writes: bool) -> Result<u8, String> {
    let mut input = Vec::new();
    std::io::stdin()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut input)
        .map_err(|_| "Cannot read worker input")?;
    if input.len() > 1024 * 1024 {
        return Err("Worker input too large".into());
    }
    let (doctor, plan): (bool, Plan) =
        serde_json::from_slice(&input).map_err(|_| "Invalid worker input")?;
    plan::validate(&plan)?;
    if (doctor || !allow_writes) && plan.experiments.iter().any(|e| e.write.is_some()) {
        return Err(
            "Worker requires explicit write permission and cannot write during doctor.".into(),
        );
    }
    let mut session = Session::private(Some(upstream)).await?;
    let result = async {
        wait_for_listeners(&plan, upstream).await?;
        if doctor {
            workflow::doctor(&mut session, &plan, true).await
        } else {
            Ok(json!(engine::run_proxy(&mut session.client, &plan).await?))
        }
    }
    .await;
    session.close().await?;
    println!("{}", result?);
    Ok(0)
}

// Probe TCP readiness without sending extra application requests.
async fn wait_for_listeners(plan: &Plan, upstream: &str) -> Result<(), String> {
    let app = plan
        .target
        .trim_start_matches("http://")
        .split('/')
        .next()
        .ok_or("Invalid app")?;
    let dependency = upstream
        .strip_prefix("http://")
        .ok_or("Invalid dependency")?;
    tokio::time::timeout(Duration::from_secs(12), async {
        for address in [dependency, app] {
            while tokio::net::TcpStream::connect(address).await.is_err() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    })
    .await
    .map_err(|_| "App or dependency did not listen within 12 seconds".into())
}
