//! Pure decisions on recorded HTTP evidence. No transport, clock or CLI access.
use crate::plan::Experiment;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct StepSample {
    pub index: usize,
    pub expected_status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<u64>,
    pub status: Option<u16>,
    pub elapsed_ms: u64,
    pub assertion: Option<bool>,
    pub error: Option<String>,
}

impl StepSample {
    pub fn passed(&self) -> bool {
        self.error.is_none()
            && self.max_ms.is_none_or(|limit| self.elapsed_ms <= limit)
            && self.assertion == Some(true)
            && self.status == Some(self.expected_status)
            && (100..=599).contains(&self.expected_status)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Sample {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepSample>,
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
            self.decide(Verdict::Fail, &fault_reason(&self.during, experiment));
        } else {
            self.decide(Verdict::Pass, "Observed fault and verified recovery");
        }
    }
}

/// Describe a measured mismatch without including response bodies or guessing
/// the cause. A non-JSON error page must not hide its HTTP status.
fn fault_reason(samples: &[Sample], e: &Experiment) -> String {
    for sample in samples {
        if let Some(status) = sample.status
            && status != e.during
        {
            return format!(
                "During fault, expected HTTP {} and received {status}",
                e.during
            );
        }
        if let Some(write) = &e.write {
            if let Some(limit) = e.max_ms
                && sample.elapsed_ms > limit
            {
                return format!(
                    "During fault, {} took {} ms and exceeded the {limit} ms deadline",
                    write.method, sample.elapsed_ms
                );
            }
            if sample.assertion == Some(false) {
                return "Write JSON assertion failed during fault".into();
            }
            if sample.error.is_some() || sample.status.is_none() || sample.assertion.is_none() {
                return "Incomplete write response or missing capture during fault".into();
            }
        }
        if let Some(limit) = e.max_ms
            && let Some(ms) = sample
                .steps
                .iter()
                .map(|s| s.elapsed_ms)
                .chain(std::iter::once(sample.elapsed_ms))
                .find(|&ms| ms > limit)
        {
            return format!("During fault, GET took {ms} ms and exceeded the {limit} ms deadline");
        }
        if !sample.checks_match(e) {
            if e.write.is_some() {
                return "Follow-up GET failed its checks during fault".into();
            }
            return "A preceding GET failed its checks during fault".into();
        }
        if sample.assertion == Some(false) {
            return "JSON assertion failed during fault".into();
        }
    }
    "Incomplete or invalid HTTP response during fault".into()
}

impl Sample {
    /// A saved report carries step statuses instead of a full experiment.
    /// Apply the same ordering, deadline and assertion checks in both paths.
    pub fn steps_match(
        &self,
        statuses: impl ExactSizeIterator<Item = u16>,
        max_ms: Option<u64>,
    ) -> bool {
        self.steps.len() == statuses.len()
            && self
                .steps
                .iter()
                .zip(statuses)
                .enumerate()
                .all(|(i, (actual, status))| {
                    actual.index == i + 1
                        && actual.expected_status == status
                        && actual.max_ms == max_ms
                        && actual.passed()
                })
    }

    fn checks_match(&self, e: &Experiment) -> bool {
        self.steps_match(e.checks().iter().map(|step| step.status), e.max_ms)
    }
}

pub fn matches(samples: &[Sample], e: &Experiment, expected: u16) -> bool {
    samples.len() == e.requests as usize
        && samples.iter().all(|s| {
            s.error.is_none()
                && s.checks_match(e)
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
            steps: vec![],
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

    #[test]
    fn explains_status_and_deadline_separately() {
        let mut e = crate::plan::simulator().experiments.remove(0);
        e.during = 200;
        e.max_ms = Some(600);
        let mut samples = [Sample {
            steps: vec![],
            status: Some(503),
            elapsed_ms: 2,
            error: Some("expected JSON".into()),
            assertion: None,
        }];
        assert_eq!(
            fault_reason(&samples, &e),
            "During fault, expected HTTP 200 and received 503"
        );
        samples[0].status = Some(200);
        samples[0].error = None;
        samples[0].elapsed_ms = 754;
        samples[0].assertion = Some(true);
        assert_eq!(
            fault_reason(&samples, &e),
            "During fault, GET took 754 ms and exceeded the 600 ms deadline"
        );
    }

    #[test]
    fn successful_json_cannot_hide_a_slow_preceding_get() {
        let mut step = StepSample {
            index: 1,
            expected_status: 200,
            max_ms: Some(20),
            status: Some(200),
            elapsed_ms: 21,
            assertion: Some(true),
            error: None,
        };
        assert!(!step.passed());
        step.elapsed_ms = 20;
        assert!(step.passed());
    }
}
