//! Project commands own configuration and presentation. The engine only
//! deals with a validated plan and a connected agent.
use crate::run_report::{REPORT, Report};
use crate::{engine, session::Session, suggest, ui, workload};
use chaosys_core::{
    faults::CATALOG,
    incidents::SUITE,
    plan::{self, Plan},
    verification::matches,
};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn project() -> Result<Plan, String> {
    let path = Path::new("chaosys.yaml");
    if !path.exists() {
        return Err("Run chaosys init in your project or try chaosys lab".into());
    }
    plan::load(path)
}

pub(crate) fn list_plan(plan: &Plan) {
    ui::step("Target", &plan.target);
    for e in &plan.experiments {
        ui::step(
            &e.id,
            &format!(
                "{}  ·  {} → {} → {}  × {}",
                e.fault, e.baseline, e.during, e.baseline, e.requests
            ),
        );
        if let Some(write) = &e.write {
            ui::menu_item(&write.method, &plan.target_for(e));
            ui::menu_item(
                "Readback",
                &format!(
                    "GET {} · HTTP {} · {}",
                    write.verify.path, write.verify.status, write.verify.field
                ),
            );
            ui::step(
                "Approval",
                "Check the synthetic body in chaosys.yaml before test --allow-writes",
            );
        }
        for (n, step) in e.steps.iter().enumerate() {
            ui::step(
                &format!("Step {}", n + 1),
                &format!("GET {} · HTTP {} · {}", step.path, step.status, step.field),
            );
        }
        ui::step("Path", plan.path_for(e));
        ui::step(
            "Fault evidence",
            if e.correlate {
                "per request"
            } else {
                "aggregate only"
            },
        );
        if let Some(field) = &e.field {
            ui::step("JSON equality", field);
        }
        if let Some(limit) = e.max_ms {
            ui::step("Deadline", &format!("{limit} ms"));
        }
    }
}

pub(crate) async fn doctor(
    session: &mut Session,
    plan: &Plan,
    proxy: bool,
) -> Result<Value, String> {
    let caps = engine::preflight(&mut session.client, plan).await?;
    let client = workload::client()?;
    let mut probe = plan.experiments[0].clone();
    probe.requests = 1;
    let target = plan.target_for(&probe);
    let (sample, confirmed) =
        engine::healthy_phase(&mut session.client, &client, &target, &probe, proxy).await?;
    if !confirmed {
        return Err(
            "No healthy upstream GET confirmed. Check routing and trace forwarding.".into(),
        );
    }
    if !matches(&sample, &probe, probe.baseline) {
        return Err(
            "First baseline failed. Check target, expected HTTP status and JSON assertion.".into(),
        );
    }
    Ok(json!({"ready":true,"target":target,"capabilities":caps,"baseline":sample}))
}

pub async fn dispatch(args: &[&str], json: bool) -> Result<u8, String> {
    if !json {
        ui::banner(args.first().unwrap_or(&"help"));
    }
    let result = match args {
        ["report"] | ["report", _] => return crate::history::report(args.get(1).copied(), json),
        ["compare", id] => return crate::history::compare(id, json),
        ["test" | "check"] => {
            let plan = project()?;
            if plan.compose.is_some() {
                return crate::compose::execute("check", plan, json).await;
            }
            return crate::check::check(plan, json).await;
        }
        ["init"] => {
            let services = plan::init(Path::new("."))?;
            let plan = project()?;
            if !json {
                ui::outcome(true, "Created", "chaosys.yaml");
                if !services.is_empty() {
                    ui::step("Compose", &services.join(", "));
                }
                list_plan(&plan);
                if plan.target == "http://127.0.0.1:47112/" {
                    ui::step(
                        "Simulator only",
                        "No unique loopback binding. Edit target to test your app.",
                    );
                } else {
                    ui::step(
                        "Test upstream",
                        "Point your app's dependency at http://127.0.0.1:47112/",
                    );
                }
                ui::step(
                    "Next",
                    "Review target and assertions, then run chaosys doctor",
                );
            }
            json!({"services":services,"plan":plan})
        }
        ["faults"] => {
            if !json {
                for f in CATALOG {
                    ui::step(f.id, f.description);
                }
                ui::step("Dependency", "Local HTTP simulator at 127.0.0.1:47112");
                ui::banner("Separate Docker controls  /  ./incidents.sh");
                for scenario in SUITE {
                    ui::step(scenario.id, scenario.metric);
                }
            }
            json!({"faults":CATALOG,"docker_controls":SUITE})
        }
        ["plan"] => {
            let plan = project()?;
            if plan.compose.is_some() {
                return crate::compose::execute("plan", plan, json).await;
            }
            if !json {
                list_plan(&plan);
                ui::step("Next", "chaosys run [ID]");
            }
            json!(plan)
        }
        ["suggest", "--preview"] => {
            let body = suggest::preview(&project()?)?;
            if !json {
                ui::step("Offline", "No request sent. No experiments started.");
                println!("{body:#}");
            }
            body
        }
        ["suggest"] => {
            let ranking = suggest::suggest(&project()?).await?;
            if !json {
                ui::step(
                    "Suggested order",
                    &ranking["suggested_experiment_ids"].to_string(),
                );
            }
            ranking
        }
        ["inspect"] | ["inspect", _] => {
            let data = fs::read(REPORT)
                .map_err(|_| "No saved report. Run chaosys lab or chaosys run first.")?;
            let mut report: Report =
                serde_json::from_slice(&data).map_err(|_| "Invalid saved report")?;
            if let Some(id) = args.get(1) {
                report.results.retain(|r| r.id == *id);
                if report.results.is_empty() {
                    return Err("Unknown result ID".into());
                }
                report.planned = 1;
            }
            return Ok(report.render(json, true));
        }
        ["doctor"] | ["lab"] | ["run"] | ["run", _] => {
            let lab = args[0] == "lab";
            let mut plan = if lab { plan::simulator() } else { project()? };
            if plan.compose.is_some() {
                if args.len() != 1 {
                    return Err("Run the complete isolated plan with chaosys run.".into());
                }
                return crate::compose::execute(args[0], plan, json).await;
            }
            if let Some(id) = args.get(1) {
                plan.experiments.retain(|e| e.id == *id);
                if plan.experiments.is_empty() {
                    return Err("Unknown experiment. See chaosys plan.".into());
                }
            }
            let target = plan.target_for(&plan.experiments[0]);
            if !json && (args[0] == "doctor" || plan.experiments.len() == 1) {
                ui::step("GET", &target);
            }
            let mut session = {
                let _spinner = (!json).then(|| ui::Spinner::start("Connecting to local agent"));
                Session::open(lab).await?
            };
            if args[0] == "doctor" {
                let health = doctor(&mut session, &plan, false).await;
                session.close().await?;
                let health = health?;
                if !json {
                    ui::outcome(
                        true,
                        "Ready",
                        "Agent idle  ·  capabilities matched  ·  first baseline passed",
                    );
                }
                health
            } else {
                let results = engine::run(&mut session.client, &plan, !json).await;
                session.close().await?;
                let report = Report {
                    results: results?,
                    target: if plan.experiments.len() == 1 {
                        target
                    } else {
                        plan.target
                    },
                    planned: plan.experiments.len(),
                };
                report.save()?;
                return Ok(report.render(json, false));
            }
        }
        _ => return Err("Unknown command or arguments. See chaosys --help".into()),
    };
    if json {
        println!("{result}");
    }
    Ok(0)
}
