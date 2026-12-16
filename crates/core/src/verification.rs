//! Pure decisions on recorded HTTP evidence. No transport, clock or CLI access.
use crate::plan::Experiment;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct Sample {
    pub status: Option<u16>,
    pub elapsed_ms: u64,
    pub assertion: Option<bool>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Copy, Clone)]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    Pass,
    Fail,
    Inconclusive,
    Error,
    Aborted,
}

#[derive(Serialize, Deserialize)]
pub struct ResultRow {
    pub id: String,
    pub fault: String,
    pub verdict: Verdict,
    pub reason: String,
    pub baseline: Vec<Sample>,
    pub during: Vec<Sample>,
    pub recovery: Vec<Sample>,
    pub hits: u64,
    pub cleared: Option<bool>,
}

impl ResultRow {
    pub fn decide(&mut self, verdict: Verdict, reason: &str) {
        self.verdict = verdict;
        self.reason = reason.into();
    }

    pub fn evaluate(&mut self, experiment: &Experiment) {
        if !matches(&self.recovery, experiment, experiment.baseline) {
            self.decide(Verdict::Fail, "Recovery did not meet baseline expectations");
        } else if self.hits < u64::from(experiment.requests) {
            self.decide(
                Verdict::Inconclusive,
                "Insufficient dependency calls. Check the app's upstream URL and caching.",
            );
        } else if !matches(&self.during, experiment, experiment.during) {
            self.decide(
                Verdict::Fail,
                "Unexpected status, body or transport error during fault",
            );
        } else {
            self.decide(Verdict::Pass, "Observed fault and verified recovery");
        }
    }
}

pub fn matches(samples: &[Sample], e: &Experiment, expected: u16) -> bool {
    samples.len() == e.requests as usize
        && samples.iter().all(|s| {
            s.error.is_none()
                && s.status == Some(expected)
                && s.assertion == e.field.as_ref().map(|_| true)
                && e.max_ms.is_none_or(|limit| s.elapsed_ms <= limit)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_required_evidence_must_be_present_and_on_time() {
        let mut e = crate::plan::simulator().experiments.remove(0);
        e.max_ms = Some(100);
        let mut samples = [Sample {
            status: Some(200),
            elapsed_ms: 101,
            error: None,
            assertion: None,
        }];
        assert!(!matches(&samples, &e, 200));
        samples[0].elapsed_ms = 100;
        assert!(matches(&samples, &e, 200));
        e.field = Some("/price".into());
        assert!(!matches(&samples, &e, 200));
        samples[0].assertion = Some(true);
        assert!(matches(&samples, &e, 200));
        e.requests = 2;
        assert!(!matches(&samples, &e, 200));
    }
}
