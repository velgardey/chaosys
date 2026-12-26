//! A suite publishes one new JSON archive. Never publish an individual member
//! as the latest standalone check, where it could hide a failed sibling.
use super::{Control, Scope, Suite};
use crate::lab::ControlReport;
use crate::{archive::Report, ui};
use chaosys_core::verification::Verdict;
use serde::Serialize;
use serde_json::json;
use std::{fs, path::Path};

impl Suite {
    pub(super) fn preview(&self, json: bool) {
        if json {
            let plans = self
                .members
                .iter()
                .map(|member| {
                    let plan = &member.plan;
                    let checks = plan
                        .experiments
                        .iter()
                        .map(|e| {
                            json!({
                                "path": plan.path_for(e),
                                "fault": e.fault,
                                "correlated": e.correlate,
                                "field": e.field,
                                "max_ms": e.max_ms,
                                "steps": e.steps.iter().map(|s| &s.path).collect::<Vec<_>>()
                            })
                        })
                        .collect::<Vec<_>>();
                    json!({"name": member.name, "binding": plan.compose, "checks": checks})
                })
                .collect::<Vec<_>>();
            let preview = json!({
                "plans": plans,
                "uncovered": self.uncovered,
                "isolation_blocker": self.blocker,
                "controls": self.controls,
                "control_scope": "disposable fixtures only",
                "executed": false
            });
            println!("{preview}");
            return;
        }
        ui::banner("Application suite  /  offline preview");
        if let Some(reason) = &self.blocker {
            ui::menu_item("Isolation blocker", reason);
        }
        for m in &self.members {
            let p = &m.prepared;
            ui::menu_item(
                &m.name,
                &format!(
                    "{} → {} via {} · checks planned {}",
                    p.app,
                    p.dependency,
                    p.variable,
                    m.plan.experiments.len()
                ),
            );
            for e in &m.plan.experiments {
                for step in &e.steps {
                    ui::menu_item("Before each request", &format!("GET {}", step.path));
                }
                ui::menu_item(
                    e.fault.as_str(),
                    &format!(
                        "GET {} · {}",
                        m.plan.path_for(e),
                        e.field.as_deref().unwrap_or("no assertion").escape_debug()
                    ),
                );
            }
        }
        if !self.uncovered.is_empty() {
            ui::menu_item(
                "Draft checks",
                "chaosys suite advise --review · local OpenAPI examples",
            );
        }
        for edge in &self.uncovered {
            ui::menu_item(
                "Missing plan",
                &format!(
                    "{} → {} · chaosys suite add NAME {} {} --path /route --assert /field VALUE",
                    edge.app, edge.dependency, edge.app, edge.variable
                ),
            );
        }
        if !self.controls.is_empty() {
            ui::banner("Optional controls  /  separate disposable fixtures");
            for c in &self.controls {
                ui::menu_item("Available", c.describe());
            }
            ui::menu_item(
                "Controls only",
                "chaosys suite controls · no application coverage",
            );
        }
        if !self.members.is_empty() {
            ui::menu_item("Next", "Review plan files, then chaosys suite run");
            if !self.controls.is_empty() {
                ui::menu_item("Combined", "chaosys suite run --include-controls");
            }
        }
    }
}

#[derive(Serialize)]
struct Application {
    name: String,
    binding: chaosys_core::plan::ComposeBinding,
    report: Report,
}

#[derive(Serialize)]
struct ControlResult {
    id: Control,
    scope: &'static str,
    report: ControlReport,
}

#[derive(Serialize)]
pub(super) struct Summary {
    version: u8,
    scope: Scope,
    archive: String,
    verdict: Verdict,
    application_verdict: Option<Verdict>,
    planned: Vec<String>,
    uncovered: Vec<chaosys_core::plan::ComposeBinding>,
    applications: Vec<Application>,
    requested_controls: Vec<Control>,
    control_scope: &'static str,
    controls: Vec<ControlResult>,
    errors: Vec<String>,
}

const ROOT: &str = ".chaosys/suites";

impl Summary {
    pub(super) fn new(suite: &Suite, scope: Scope) -> Result<Self, String> {
        for dir in [".chaosys", ROOT] {
            let path = Path::new(dir);
            if !path.exists() {
                fs::create_dir(path).map_err(|_| "Cannot create suite archive directory")?;
            }
            if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                return Err("Suite output requires local directories without symlinks".into());
            }
        }
        Ok(Self {
            version: 1,
            scope,
            archive: format!("{ROOT}/{}.json", uuid::Uuid::new_v4()),
            verdict: Verdict::Inconclusive,
            application_verdict: None,
            planned: if scope != Scope::ControlsOnly {
                suite.members.iter().map(|m| m.name.clone()).collect()
            } else {
                vec![]
            },
            uncovered: suite.uncovered.clone(),
            applications: vec![],
            requested_controls: if scope != Scope::Application {
                suite.controls.clone()
            } else {
                vec![]
            },
            control_scope: "disposable fixtures only",
            controls: vec![],
            errors: vec![],
        })
    }

    pub(super) fn record(
        &mut self,
        name: String,
        binding: chaosys_core::plan::ComposeBinding,
        report: Report,
    ) {
        if matches!(report.verdict, Verdict::Error | Verdict::Aborted) {
            self.stop(&name, "Execution stopped before the next lab.".into());
        }
        self.applications.push(Application {
            name,
            binding,
            report,
        });
    }

    pub(super) fn control(&mut self, id: Control, report: ControlReport) {
        self.controls.push(ControlResult {
            id,
            scope: "disposable",
            report,
        });
    }

    pub(super) fn stop(&mut self, name: &str, error: String) {
        self.errors.push(format!("{name}: {error}"));
    }
    pub(super) fn stopped(&self) -> bool {
        !self.errors.is_empty()
    }

    pub(super) fn finish(mut self, json: bool) -> Result<u8, String> {
        if !self.planned.is_empty() {
            self.application_verdict = Some(application_verdict(
                self.planned.len(),
                self.uncovered.len(),
                self.applications.iter().map(|a| a.report.verdict),
            ));
        }
        self.verdict = if self.stopped()
            || self.requested_controls.len() != self.controls.len()
            || self
                .controls
                .iter()
                .any(|c| !c.report.cleaned || c.report.verdict != Verdict::Pass)
        {
            Verdict::Error
        } else {
            self.application_verdict.unwrap_or(Verdict::Pass)
        };
        let mut file =
            tempfile::NamedTempFile::new_in(ROOT).map_err(|_| "Cannot stage suite evidence")?;
        serde_json::to_writer_pretty(file.as_file_mut(), &self)
            .map_err(|_| "Cannot write suite evidence")?;
        file.persist_noclobber(&self.archive)
            .map_err(|_| "Cannot publish suite evidence")?;
        if json {
            println!(
                "{}",
                serde_json::to_string(&self).map_err(|_| "Cannot encode suite result")?
            );
        } else {
            ui::banner("Suite results");
            for a in &self.applications {
                ui::menu_item(
                    &a.name,
                    &format!(
                        "{:?} · {} of {} checks",
                        a.report.verdict,
                        a.report.results.len(),
                        a.report.planned
                    ),
                );
                for message in &a.report.gate.errors {
                    ui::menu_item("Error", message);
                }
                for message in &a.report.gate.failures {
                    ui::menu_item("Failed", message);
                }
                for gap in &a.report.gate.gaps {
                    ui::menu_item("Gap", gap);
                }
            }
            if let Some(verdict) = self.application_verdict {
                ui::menu_item(
                    "Application",
                    &format!("{verdict:?} · eligible HTTP dependencies only"),
                );
                if !self.uncovered.is_empty() {
                    ui::menu_item(
                        "Draft checks",
                        "chaosys suite advise --review · local OpenAPI examples",
                    );
                }
                for edge in &self.uncovered {
                    ui::menu_item(
                        "Untested dependency",
                        &format!("{} → {}", edge.app, edge.dependency),
                    );
                }
            } else {
                ui::menu_item("Application", "Not tested");
            }
            for c in &self.controls {
                ui::menu_item(
                    "Disposable control",
                    &format!("{} · {}", json!(c.id), json!(c.report.verdict)),
                );
            }
            for message in &self.errors {
                ui::menu_item("Error", message);
            }
            let label = if self.planned.is_empty() {
                "Fixture verdict"
            } else {
                "Suite verdict"
            };
            ui::menu_item(label, &format!("{:?}", self.verdict));
            ui::menu_item("Evidence", &self.archive);
        }
        Ok(match self.verdict {
            Verdict::Pass => 0,
            Verdict::Fail => 1,
            _ => 2,
        })
    }
}

fn application_verdict(
    planned: usize,
    uncovered: usize,
    results: impl Iterator<Item = Verdict>,
) -> Verdict {
    let mut verdict = if uncovered == 0 {
        Verdict::Pass
    } else {
        Verdict::Inconclusive
    };
    let mut completed = 0;
    for result in results {
        completed += 1;
        match result {
            Verdict::Error | Verdict::Aborted => return Verdict::Error,
            Verdict::Fail => verdict = Verdict::Fail,
            Verdict::Inconclusive if verdict == Verdict::Pass => verdict = Verdict::Inconclusive,
            _ => {}
        }
    }
    if planned == 0 || completed != planned {
        Verdict::Error
    } else {
        verdict
    }
}

#[cfg(test)]
mod tests {
    use super::application_verdict;
    use chaosys_core::verification::Verdict::*;
    #[test]
    fn missing_scope_never_passes_and_runtime_errors_take_priority() {
        assert_eq!(application_verdict(2, 0, [Pass, Pass].into_iter()), Pass);
        assert_eq!(
            application_verdict(2, 1, [Pass, Pass].into_iter()),
            Inconclusive
        );
        assert_eq!(
            application_verdict(2, 0, [Inconclusive, Pass].into_iter()),
            Inconclusive
        );
        assert_eq!(application_verdict(2, 1, [Fail, Pass].into_iter()), Fail);
        assert_eq!(application_verdict(2, 0, [Fail].into_iter()), Error);
        assert_eq!(
            application_verdict(2, 0, [Fail, Aborted].into_iter()),
            Error
        );
        assert_eq!(application_verdict(0, 0, [].into_iter()), Error);
    }
}
