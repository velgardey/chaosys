//! Lightweight lab and run output. Readiness archives have a separate, stricter schema.
use crate::{engine, ui};
use chaosys_core::verification::{ResultRow, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const REPORT: &str = ".chaosys-last.json";

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub target: String,
    pub planned: usize,
    pub results: Vec<ResultRow>,
}

impl Report {
    fn code(&self) -> u8 {
        if self.results.iter().any(|r| {
            matches!(
                r.verdict,
                Verdict::Error | Verdict::Inconclusive | Verdict::Aborted
            )
        }) {
            2
        } else if self.results.iter().any(|r| r.verdict == Verdict::Fail) {
            1
        } else if self.results.len() != self.planned || self.planned == 0 {
            2
        } else {
            0
        }
    }

    fn document(&self) -> Value {
        let mut data = json!(self);
        data["verdict"] = json!(match self.code() {
            0 => "PASS",
            1 => "FAIL",
            _ if self.results.iter().any(|r| r.verdict == Verdict::Aborted) => "ABORTED",
            _ if self.results.iter().any(|r| r.verdict == Verdict::Error) => "ERROR",
            _ => "INCONCLUSIVE",
        });
        data
    }

    pub fn save(&self) -> Result<(), String> {
        let file = tempfile::NamedTempFile::new_in(".").map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&file, &self.document()).map_err(|e| e.to_string())?;
        file.persist(REPORT).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn render(&self, json: bool, inspect: bool) -> u8 {
        let code = self.code();
        if json {
            println!("{}", self.document());
        } else {
            if inspect {
                ui::step("Target", &self.target);
                for row in &self.results {
                    engine::display(row);
                    for (name, samples) in [
                        ("Baseline", &row.baseline),
                        ("Fault window", &row.during),
                        ("Recovery", &row.recovery),
                    ] {
                        for sample in samples {
                            for step in &sample.steps {
                                ui::outcome(
                                    step.passed(),
                                    &format!("{name} · step {}", step.index),
                                    &format!(
                                        "{} ms · expected HTTP {}",
                                        step.elapsed_ms, step.expected_status
                                    ),
                                );
                            }
                            let assertion = match sample.assertion {
                                Some(true) => "matched",
                                Some(false) => "mismatch",
                                None => "—",
                            };
                            let status = sample
                                .status
                                .map_or_else(|| "no response".into(), |s| s.to_string());
                            ui::step(
                                name,
                                &format!(
                                    "HTTP {status}   {} ms   JSON {assertion}",
                                    sample.elapsed_ms
                                ),
                            );
                        }
                    }
                }
            }
            let passed = self
                .results
                .iter()
                .filter(|r| r.verdict == Verdict::Pass)
                .count();
            ui::outcome(
                code == 0,
                "Summary",
                &format!(
                    "{passed}/{} passed  ·  {} skipped",
                    self.planned,
                    self.planned.saturating_sub(self.results.len())
                ),
            );
            if !inspect {
                ui::step("Report", "chaosys inspect  ·  .chaosys-last.json");
            }
        }
        code
    }
}
