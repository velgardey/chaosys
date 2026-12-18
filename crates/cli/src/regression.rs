//! A local pin identifies one passing archive independently of the latest run.
//! The digest detects accidental edits. It does not authenticate local files.
use crate::{archive::Report, check, compose, history, ui};
use chaosys_core::{plan, verification::Verdict};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const PIN: &str = ".chaosys/baseline.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    run_id: String,
    sha256: String,
    incomplete_routes: bool,
}

fn digest(report: &Report) -> Result<String, String> {
    let data = serde_json::to_vec(report).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

impl Pin {
    fn load() -> Result<(Report, bool), String> {
        let meta = fs::symlink_metadata(PIN)
            .map_err(|_| "Cannot access baseline. Record one with chaosys regress --record.")?;
        if !meta.is_file() || meta.len() > 1024 {
            return Err("Expected a regular baseline file up to 1 KiB".into());
        }
        let pin: Self = serde_json::from_slice(&fs::read(PIN).map_err(|e| e.to_string())?)
            .map_err(|_| "Invalid baseline file")?;
        let report = Report::load(Some(&pin.run_id))?;
        if report.verdict != Verdict::Pass || digest(&report)? != pin.sha256 {
            return Err("Baseline must be an unchanged passing report".into());
        }
        Ok((report, pin.incomplete_routes))
    }

    fn save(report: &Report, incomplete_routes: bool) -> Result<(), String> {
        let pin = Self {
            run_id: report.run_id.clone(),
            sha256: digest(report)?,
            incomplete_routes,
        };
        let mut tmp = tempfile::NamedTempFile::new_in(".chaosys").map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut tmp, &pin).map_err(|e| e.to_string())?;
        tmp.persist_noclobber(PIN)
            .map_err(|e| format!("Cannot create baseline: {e}"))?;
        Ok(())
    }
}

pub enum Regression {
    Record,
    Compare {
        old: Box<Report>,
        incomplete_routes: bool,
    },
}

pub async fn run(record: bool, json: bool, allow_writes: bool) -> Result<u8, String> {
    let plan = plan::load(Path::new("chaosys.yaml"))?;
    if allow_writes && !plan.experiments.iter().any(|e| e.write.is_some()) {
        return Err("--allow-writes requires a reviewed Compose write plan.".into());
    }
    let mode = if record {
        if fs::symlink_metadata(PIN).is_ok() {
            return Err(format!(
                "Baseline already exists. Review {PIN} before removing it."
            ));
        }
        Regression::Record
    } else {
        let (baseline, incomplete_routes) = Pin::load()?;
        // Compose preparation independently checks the binding against the current project.
        let upstream = plan
            .compose
            .as_ref()
            .map(|b| format!("http://{}:{}", b.dependency, b.upstream_port));
        if baseline.plan_sha256 != check::plan_hash(&plan, upstream.as_deref())? {
            return Err(
                "Plan changed. Review chaosys.yaml and the pinned baseline before running.".into(),
            );
        }
        Regression::Compare {
            old: Box::new(baseline),
            incomplete_routes,
        }
    };
    if plan.compose.is_some() {
        compose::execute_with("check", plan, json, Some(mode), allow_writes).await
    } else {
        check::execute(plan, json, Some(mode)).await
    }
}

impl Regression {
    pub fn coverage_changes(&self, report: &Report, incomplete_routes: bool) -> Vec<String> {
        let mut coverage = Vec::new();
        if let Self::Compare {
            old,
            incomplete_routes: previous,
        } = self
        {
            if old.routes != report.routes {
                coverage.push("Discovered GET routes changed".to_string());
            }
            if *previous != incomplete_routes {
                coverage.push("OpenAPI route discovery completeness changed".to_string());
            }
            for suite in &old.imports {
                let current = report.imports.iter().find(|s| s.name == suite.name);
                if current.is_none_or(|s| s.summary.passed != suite.summary.passed) {
                    coverage.push(format!(
                        "{} passing check count changed or unavailable",
                        suite.name
                    ));
                }
            }
        }
        coverage
    }

    pub fn finish(
        &self,
        report: &Report,
        incomplete_routes: bool,
        coverage: Vec<String>,
        json: bool,
    ) -> Result<u8, String> {
        let mut changes = vec![];
        let mut recorded = false;
        let baseline = match self {
            Self::Record if report.verdict == Verdict::Pass => {
                Pin::save(report, incomplete_routes)?;
                recorded = true;
                Some(&report.run_id)
            }
            Self::Record => None,
            Self::Compare { old, .. } => {
                changes = history::changes(old, report)?;
                Some(&old.run_id)
            }
        };
        let mut verdict = report.verdict;
        let mut code = report.code();
        if code == 0 && (!coverage.is_empty() || !changes.is_empty()) {
            verdict = Verdict::Inconclusive;
            code = 2;
        }
        if json {
            println!(
                "{}",
                json!({"verdict": verdict,"baseline_run_id":baseline,"recorded":recorded,
                "report":report,"changes":changes,"coverage_changes":coverage})
            );
        } else {
            ui::step(
                if recorded {
                    "Recorded baseline"
                } else {
                    "Baseline"
                },
                baseline.map_or("None", String::as_str),
            );
            history::display(&changes);
            ui::outcome(code == 0, "Regression", &format!("{verdict:?}"));
        }
        Ok(code)
    }
}
