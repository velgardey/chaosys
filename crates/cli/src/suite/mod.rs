//! One isolated project per reviewed application plan. Independent controls
//! have separate evidence and never contribute to application coverage.
mod advice;
mod controls;
mod inputs;
mod output;

use crate::{compose, onboarding, ui};
use chaosys_core::{
    compose::{self as graph, Prepared},
    discovery,
    plan::{self, ComposeBinding, Plan},
};
use controls::Control;
use serde::Serialize;
use serde_json::json;
use std::{fs, io::Write, path::Path};

#[derive(Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Scope {
    Application,
    ControlsOnly,
    Combined,
}

struct Member {
    name: String,
    plan: Plan,
    prepared: Prepared,
}

struct Suite {
    members: Vec<Member>,
    inventory: discovery::Inventory,
    uncovered: Vec<ComposeBinding>,
    controls: Vec<Control>,
    blocker: Option<String>,
}

impl Suite {
    fn discover(dir: &Path) -> Result<Self, String> {
        let inventory = discovery::discover(dir)?;
        let controls = Control::detect(&inventory);
        let mut members = Vec::new();
        for (name, plan) in inputs::load(dir)? {
            let prepared = compose::prepare(dir, &plan).map_err(|e| format!("{name}: {e}"))?;
            members.push(Member {
                name,
                plan,
                prepared,
            });
        }
        let (mut uncovered, blocker) = match graph::candidates(dir) {
            Ok(edges) => (edges, None),
            Err(reason) if members.is_empty() => (Vec::new(), Some(reason)),
            Err(reason) => return Err(reason),
        };
        for member in &members {
            let p = &member.prepared;
            if !uncovered
                .iter()
                .any(|b| b.app == p.app && b.variable == p.variable && b.dependency == p.dependency)
            {
                return Err(format!("{} has no eligible Compose binding.", member.name));
            }
        }
        uncovered.retain(|edge| {
            !members
                .iter()
                .any(|m| edge.app == m.prepared.app && edge.variable == m.prepared.variable)
        });
        Ok(Self {
            members,
            inventory,
            uncovered,
            controls,
            blocker,
        })
    }

    async fn execute(self, scope: Scope, json: bool) -> Result<u8, String> {
        let run_apps = scope != Scope::ControlsOnly;
        let run_controls = scope != Scope::Application;
        if run_apps && self.members.is_empty() {
            return Err("No reviewed Compose GET plans. Run chaosys start or suite add.".into());
        }
        if run_controls && self.controls.is_empty() {
            return Err("No PostgreSQL or Redis controls detected in Compose. Use chaosys suite run for application checks.".into());
        }
        let mut result = output::Summary::new(&self, scope)?;
        if run_apps {
            for member in self.members {
                if !json {
                    ui::banner(&format!("Application  /  {}", member.name));
                }
                let name = member.name;
                let binding = member.plan.compose.clone().ok_or("Missing suite binding")?;
                let response = compose::suite_check(
                    &member.prepared,
                    member.plan,
                    self.inventory.clone(),
                    json,
                )
                .await;
                match response {
                    Ok(report) => {
                        result.record(name, binding, report);
                        if result.stopped() {
                            break;
                        }
                    }
                    Err(error) => {
                        result.stop(&name, error);
                        break;
                    }
                }
            }
        }
        if run_controls && !result.stopped() {
            for control in self.controls {
                if !json {
                    ui::banner("Disposable control");
                    ui::menu_item("Fixture", control.describe());
                }
                match control.run(json).await {
                    Ok(measurements) => result.control(control, measurements),
                    Err(error) => {
                        result.stop(control.describe(), error);
                        break;
                    }
                }
            }
        }
        result.finish(json)
    }
}

fn add(args: &[&str], json: bool) -> Result<u8, String> {
    let [name, app, variable, options @ ..] = args else {
        return Err(
            "Use chaosys suite add NAME APP VARIABLE --path /route [--assert POINTER JSON]".into(),
        );
    };
    let filename = format!("{name}.yaml");
    let dir = Path::new(".");
    let edge = graph::candidates(dir)?
        .into_iter()
        .find(|e| e.app == *app && e.variable == *variable)
        .ok_or("Unknown application or dependency. Run chaosys suite.")?;
    let plan = onboarding::suite_draft(dir, edge, options)?;
    compose::prepare(dir, &plan)?;
    save(dir, &filename, &plan)?;
    if json {
        println!(
            "{}",
            json!({"created":format!("chaosys.d/{filename}"),"plan":plan})
        );
    } else {
        ui::outcome(true, "Created", &format!("chaosys.d/{filename}"));
        ui::step("Review", "chaosys suite");
    }
    Ok(0)
}

fn save(dir: &Path, filename: &str, plan: &Plan) -> Result<(), String> {
    if !inputs::valid_name(filename) {
        return Err(
            "Use a simple plan name of up to 48 letters, digits, underscores or hyphens.".into(),
        );
    }
    if inputs::load(dir)?.len() >= inputs::MAX_PLANS {
        return Err("Suite already contains eight plans.".into());
    }
    let yaml = plan::encode(plan)?;
    let folder = dir.join("chaosys.d");
    if !folder.exists() {
        fs::create_dir(&folder).map_err(|_| "Cannot create chaosys.d.")?;
    }
    if !folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("Expected a real chaosys.d directory.".into());
    }
    let mut tmp =
        tempfile::NamedTempFile::new_in(&folder).map_err(|_| "Cannot stage suite plan.")?;
    tmp.write_all(yaml.as_bytes())
        .map_err(|_| "Cannot write suite plan.")?;
    tmp.persist_noclobber(folder.join(filename))
        .map_err(|_| "Cannot save plan. Existing plans are never replaced.")?;
    Ok(())
}

pub async fn dispatch(args: &[&str], json: bool) -> Result<u8, String> {
    let dir = Path::new(".");
    match args {
        ["advise", rest @ ..] => advice::run(dir, rest, json).await,
        ["add", rest @ ..] => add(rest, json),
        [] => {
            Suite::discover(dir)?.preview(json);
            Ok(0)
        }
        ["run"] => {
            Suite::discover(dir)?
                .execute(Scope::Application, json)
                .await
        }
        ["run", "--include-controls"] => Suite::discover(dir)?.execute(Scope::Combined, json).await,
        ["controls"] => {
            Suite::discover(dir)?
                .execute(Scope::ControlsOnly, json)
                .await
        }
        _ => Err(
            "Use chaosys suite [advise | add NAME APP VARIABLE … | run [--include-controls] | controls]."
                .into(),
        ),
    }
}
