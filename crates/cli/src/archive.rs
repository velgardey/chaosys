//! Versioned readiness evidence. Keep its wire format independent of terminal and HTML rendering.
use crate::html;
use chaosys_core::{
    contracts::Summary,
    discovery::Service,
    faults,
    gate::Gate,
    plan,
    verification::{ResultRow, Sample, Verdict},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::Path};
use uuid::Uuid;

const ROOT: &str = ".chaosys/runs";

#[derive(Serialize, Deserialize)]
pub struct Imported {
    pub name: String,
    pub format: String,
    pub sha256: String,
    #[serde(flatten)]
    pub summary: Summary,
}

#[derive(Serialize, Deserialize)]
pub struct Observation {
    pub path: String,
    pub correlated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub step_statuses: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_method: Option<String>,
    #[serde(flatten)]
    pub row: ResultRow,
}

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub version: u8,
    pub run_id: String,
    pub created_unix: u64,
    pub verdict: Verdict,
    pub plan_sha256: String,
    pub scope: String,
    pub planned: usize,
    pub results: Vec<Observation>,
    pub services: Vec<Service>,
    pub routes: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(flatten)]
    pub gate: Gate,
    pub imports: Vec<Imported>,
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Observation {
    // The reviewed plan is not archived. Only internal consistency can be checked here.
    fn complete_pass(&self) -> bool {
        let r = &self.row;
        let count = r.baseline.len();
        // The plan specifies one healthy status (also used for recovery)
        // and one during-fault status, even when a phase has several samples.
        let (Some(healthy), Some(during)) = (
            r.baseline.first().and_then(|s| s.status),
            r.during.first().and_then(|s| s.status),
        ) else {
            return false;
        };
        self.correlated
            && plan::valid_id(&r.id)
            && plan::valid_target_path(&self.path)
            && faults::find(&r.fault).is_some()
            && self
                .max_ms
                .is_none_or(|ms| (1..=plan::MAX_DEADLINE_MS).contains(&ms))
            && self.write_method.as_deref().is_none_or(|m| {
                matches!(m, "POST" | "PUT" | "PATCH" | "DELETE")
                    && self.step_statuses.len() == 1
                    && count == 1
            })
            && r.verdict == Verdict::Pass
            && r.cleared == Some(true)
            && (1..=3).contains(&count)
            && count * (1 + self.step_statuses.len()) <= 4
            && r.hits == count as u64
            && self.phase_passed(&r.baseline, healthy)
            && self.phase_passed(&r.during, during)
            && self.phase_passed(&r.recovery, healthy)
    }

    fn phase_passed(&self, phase: &[Sample], status: u16) -> bool {
        (100..=599).contains(&status)
            && phase.len() == self.row.baseline.len()
            && phase.iter().all(|s| {
                s.status == Some(status)
                    && self.max_ms.is_none_or(|limit| s.elapsed_ms <= limit)
                    && s.error.is_none()
                    && s.assertion == Some(true)
                    && s.steps_match(self.step_statuses.iter().copied(), self.max_ms)
            })
    }
}

impl Report {
    fn consistent(&self, id: &str) -> bool {
        let mut ids = HashSet::new();
        self.version == 1
            && self.run_id == id
            && digest(&self.plan_sha256)
            && (1..=12).contains(&self.planned)
            && self.results.len() <= self.planned
            && self.results.iter().all(|r| ids.insert(&r.row.id))
            && self.verdict == self.gate.verdict()
            && (self.verdict != Verdict::Pass
                || (matches!(self.scope.as_str(), "application" | "compose")
                    && self.results.len() == self.planned
                    && self.results.iter().all(|r| {
                        r.complete_pass() && (r.write_method.is_none() || self.scope == "compose")
                    })
                    && self.imports.iter().all(|i| {
                        digest(&i.sha256)
                            && i.summary.passed > 0
                            && i.summary.failed == 0
                            && i.summary.skipped == 0
                    })))
    }

    pub fn load(id: Option<&str>) -> Result<Self, String> {
        let root = Path::new(ROOT);
        let key = match id {
            Some(s) => s.to_owned(),
            None => fs::read_to_string(root.join("latest"))
                .map_err(|_| "No saved check. Run chaosys check.")?,
        };
        let run = Uuid::parse_str(&key)
            .map_err(|_| "Expected a run UUID")?
            .to_string();
        let bytes =
            fs::read(root.join(&run).join("report.json")).map_err(|_| "Cannot read this run")?;
        let report: Self = serde_json::from_slice(&bytes).map_err(|_| "Invalid saved report")?;
        if !report.consistent(&run) {
            return Err("Inconsistent or incompatible saved report".into());
        }
        Ok(report)
    }

    /// Publish both files together before advancing the latest pointer.
    pub fn persist(&self) -> std::io::Result<()> {
        let root = Path::new(ROOT);
        fs::create_dir_all(root)?;
        let tmp = tempfile::tempdir_in(root)?;
        fs::write(
            tmp.path().join("report.json"),
            serde_json::to_vec_pretty(self)?,
        )?;
        fs::write(
            tmp.path().join("report.html"),
            html::render(&serde_json::to_value(self)?),
        )?;
        fs::rename(tmp.path(), root.join(&self.run_id))?;
        let mut last = tempfile::NamedTempFile::new_in(root)?;
        std::io::Write::write_all(&mut last, self.run_id.as_bytes())?;
        last.persist(root.join("latest"))?;
        Ok(())
    }

    pub fn code(&self) -> u8 {
        match self.verdict {
            Verdict::Pass => 0,
            Verdict::Fail => 1,
            _ => 2,
        }
    }
}
