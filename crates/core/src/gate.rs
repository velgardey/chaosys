//! Pure release rules. A passing simulator exercise cannot certify an application.
use crate::{
    plan::Plan,
    verification::{ResultRow, Verdict, matches},
};
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub require_all_gets: bool,
    pub required_faults: Vec<String>,
    pub required_paths: Vec<String>,
    /// Each pair requires evidence from the same primary GET experiment.
    /// Omit the empty list to preserve existing plan hashes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_get_checks: Vec<GetCheck>,
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetCheck {
    pub path: String,
    pub fault: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub name: String,
    pub format: String,
    pub max_age_minutes: u32,
}

impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if self
            .required_faults
            .iter()
            .any(|id| crate::faults::find(id).is_none())
        {
            return Err("Unknown required fault".into());
        }
        if self
            .required_paths
            .iter()
            .any(|path| !crate::plan::valid_target_path(path))
        {
            return Err("Required paths must be local paths".into());
        }
        let mut pairs = std::collections::HashSet::new();
        for check in &self.required_get_checks {
            if !crate::plan::valid_local_path(&check.path)
                || crate::faults::find(&check.fault).is_none()
                || !pairs.insert((&check.path, &check.fault))
            {
                return Err(
                    "Required GET checks need unique pairs of local paths and known faults".into(),
                );
            }
        }
        let mut names = std::collections::HashSet::new();
        if self.evidence.len() > 16
            || self.evidence.iter().any(|e| {
                e.name.len() > 80
                    || e.name.starts_with('.')
                    || e.name.is_empty()
                    || !e
                        .name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    || !names.insert(&e.name)
                    || !matches!(e.format.as_str(), "k6" | "junit")
                    || !(1..=1440).contains(&e.max_age_minutes)
            })
        {
            return Err("Evidence requires unique simple filenames, k6 or junit, and max_age_minutes of 1–1440".into());
        }
        Ok(())
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Gate {
    pub gaps: Vec<String>,
    pub failures: Vec<String>,
    pub errors: Vec<String>,
    pub uncovered_routes: Vec<String>,
}

impl Gate {
    pub fn assess(plan: &Plan, rows: &[ResultRow], routes: &[String]) -> Self {
        let mut gate = Self::default();
        let policy = &plan.readiness;
        if plan.is_simulator() {
            gate.gaps
                .push("Simulator controls alone cannot establish application readiness".into());
        }
        if plan.experiments.is_empty() {
            gate.gaps.push("No experiments were planned".into());
        }
        let mut covered = std::collections::HashSet::new();
        let mut get_checks = std::collections::HashSet::new();
        let mut faults = std::collections::HashSet::new();
        // Consume each result exactly once. Picking the first match can hide
        // a conflicting failure or an unconfirmed cleanup for the same ID.
        let mut pending = std::collections::HashMap::new();
        for row in rows {
            if pending.insert((&row.id, &row.fault), row).is_some() {
                gate.errors.push("Duplicate experiment result".into());
            }
        }
        for e in &plan.experiments {
            let Some(r) = pending.remove(&(&e.id, &e.fault)) else {
                gate.gaps.push(format!("{} was not executed", e.id));
                continue;
            };
            if r.cleared == Some(false) {
                gate.errors.push(format!("{} cleanup unconfirmed", e.id));
            }
            match r.verdict {
                Verdict::Error => gate.errors.push(format!("{} execution error", e.id)),
                Verdict::Fail => gate.failures.push(format!("{} failed verification", e.id)),
                Verdict::Inconclusive | Verdict::Aborted => {
                    gate.gaps.push(format!("{} has incomplete evidence", e.id))
                }
                Verdict::Pass => {}
            }
            if !e.correlate {
                gate.gaps
                    .push(format!("{} lacks request correlation", e.id));
            }
            if e.field.is_none() {
                gate.gaps
                    .push(format!("{} lacks a business assertion", e.id));
            }
            if e.correlate
                && e.field.is_some()
                && r.cleared == Some(true)
                && r.hits == u64::from(e.requests)
                && r.baseline.len() == e.requests as usize
                && r.during.len() == e.requests as usize
                && r.recovery.len() == e.requests as usize
            {
                if r.verdict == Verdict::Pass
                    && (!matches(&r.baseline, e, e.baseline)
                        || !matches(&r.during, e, e.during)
                        || !matches(&r.recovery, e, e.baseline))
                {
                    gate.gaps.push(format!(
                        "{} pass does not match recorded observations",
                        e.id
                    ));
                    continue;
                }
                if e.write.is_none() {
                    let path = plan.path_for(e);
                    covered.insert(path);
                    get_checks.insert((path, e.fault.as_str()));
                }
                faults.insert(e.fault.as_str());
            } else if r.verdict == Verdict::Pass {
                gate.gaps
                    .push(format!("{} lacks complete correlated observations", e.id));
            }
        }
        if !pending.is_empty() {
            gate.errors
                .push("Result does not match a planned experiment".into());
        }
        for id in &policy.required_faults {
            if !faults.contains(id.as_str()) {
                gate.gaps.push(format!("Missing fault coverage: {id}"));
            }
        }
        for path in &policy.required_paths {
            if !covered.contains(path.as_str()) {
                gate.gaps.push(format!("Missing route coverage: {path}"));
            }
        }
        for check in &policy.required_get_checks {
            if !get_checks.contains(&(check.path.as_str(), check.fault.as_str())) {
                gate.gaps.push(format!(
                    "Missing GET coverage: {} under {}",
                    check.path, check.fault
                ));
            }
        }
        gate.uncovered_routes = routes
            .iter()
            .filter(|r| !covered.contains(r.as_str()))
            .cloned()
            .collect();
        if policy.require_all_gets && (routes.is_empty() || !gate.uncovered_routes.is_empty()) {
            gate.gaps
                .push("OpenAPI GET coverage incomplete or unavailable".into());
        }
        gate
    }

    pub fn verdict(&self) -> Verdict {
        if !self.errors.is_empty() {
            Verdict::Error
        } else if !self.failures.is_empty() {
            Verdict::Fail
        } else if !self.gaps.is_empty() {
            Verdict::Inconclusive
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{plan::Experiment, verification::Sample};

    fn exercise() -> (Plan, ResultRow) {
        let plan = Plan {
            compose: None,
            readiness: Policy {
                require_all_gets: true,
                required_faults: vec!["http-503".into()],
                required_paths: vec!["/orders".into()],
                ..Policy::default()
            },
            version: 1,
            target: "http://127.0.0.1:47113/health".into(),
            experiments: vec![Experiment {
                write: None,
                steps: vec![],
                id: "availability".into(),
                fault: "http-503".into(),
                correlate: true,
                path: Some("/orders".into()),
                baseline: 200,
                during: 200,
                requests: 1,
                max_ms: None,
                field: Some("available".into()),
                value: Some(serde_json::json!(true)),
            }],
        };
        let sample = || Sample {
            steps: vec![],
            status: Some(200),
            elapsed_ms: 1,
            assertion: Some(true),
            error: None,
        };
        let row = ResultRow {
            id: "availability".into(),
            fault: "http-503".into(),
            verdict: Verdict::Pass,
            reason: String::new(),
            baseline: vec![sample()],
            during: vec![sample()],
            recovery: vec![sample()],
            hits: 1,
            cleared: Some(true),
        };
        (plan, row)
    }

    #[test]
    fn required_get_checks_cannot_combine_unrelated_observations() {
        let (mut plan, orders) = exercise();
        let (_, mut health) = exercise();
        health.id = "health-delay".into();
        health.fault = "delay".into();
        let mut other = plan.experiments[0].clone();
        other.id = health.id.clone();
        other.fault = health.fault.clone();
        other.path = None; // Inherit /health from the target.
        plan.experiments.push(other);
        let rows = [orders, health];
        let routes = ["/orders".into(), "/health".into()];
        plan.readiness.required_faults.push("delay".into());
        assert_eq!(Gate::assess(&plan, &rows, &routes).verdict(), Verdict::Pass);

        plan.readiness.required_get_checks.push(GetCheck {
            path: "/orders".into(),
            fault: "delay".into(),
        });
        let gate = Gate::assess(&plan, &rows, &routes);
        assert_eq!(gate.verdict(), Verdict::Inconclusive);
        assert_eq!(gate.gaps, ["Missing GET coverage: /orders under delay"]);

        plan.readiness.required_get_checks[0].path = "/health".into();
        assert_eq!(Gate::assess(&plan, &rows, &routes).verdict(), Verdict::Pass);
    }

    #[test]
    fn required_get_checks_are_strict_and_opt_in() {
        let original = serde_json::json!({
            "require_all_gets": false, "required_faults": [], "required_paths": [], "evidence": []
        });
        let legacy: Policy = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(serde_json::to_value(legacy).unwrap(), original);

        let mut policy: Policy =
            serde_yaml::from_str("required_get_checks: [{path: /orders, fault: http-503}]")
                .unwrap();
        assert!(policy.validate().is_ok());
        policy
            .required_get_checks
            .push(policy.required_get_checks[0].clone());
        assert!(policy.validate().is_err());
        policy.required_get_checks.pop();
        for (path, fault) in [
            ("//host", "delay"),
            ("/orders?debug", "delay"),
            ("/../admin", "http-503"),
            ("/orders", "unsupported"),
        ] {
            policy.required_get_checks[0] = GetCheck {
                path: path.into(),
                fault: fault.into(),
            };
            assert!(policy.validate().is_err());
        }
    }

    #[test]
    fn writes_need_follow_up_evidence_but_do_not_cover_get_routes() {
        let (mut plan, mut row) = exercise();
        plan.experiments[0].write = Some(serde_yaml::from_str(
            "method: POST\nbody: {}\ncapture: /id\nverify: {path: '/orders/{id}', status: 200, field: /paid, value: true}"
        ).unwrap());
        let routes = ["/orders".into()];
        for sample in [
            &mut row.baseline[0],
            &mut row.during[0],
            &mut row.recovery[0],
        ] {
            sample.steps.push(crate::verification::StepSample {
                index: 1,
                expected_status: 200,
                max_ms: None,
                status: Some(200),
                elapsed_ms: 1,
                assertion: Some(true),
                error: None,
            });
        }
        let gate = Gate::assess(&plan, std::slice::from_ref(&row), &routes);
        assert_eq!(gate.uncovered_routes, routes);
        assert_eq!(gate.gaps.len(), 2);
        plan.readiness.required_get_checks.push(GetCheck {
            path: "/orders".into(),
            fault: "http-503".into(),
        });
        let gate = Gate::assess(&plan, std::slice::from_ref(&row), &routes);
        assert!(
            gate.gaps
                .iter()
                .any(|gap| gap == "Missing GET coverage: /orders under http-503")
        );
        row.during[0].steps[0].assertion = Some(false);
        row.evaluate(&plan.experiments[0]);
        assert_eq!(row.verdict, Verdict::Fail);
        assert!(row.reason.contains("Follow-up GET"));
        row.verdict = Verdict::Pass;
        row.during[0].steps.clear();
        let gate = Gate::assess(&plan, &[row], &routes);
        assert!(
            gate.gaps
                .iter()
                .any(|gap| gap.contains("pass does not match"))
        );
    }

    #[test]
    fn coverage_requires_complete_correlated_observations() {
        let (plan, mut row) = exercise();
        let routes = ["/orders".into()];
        let gate = Gate::assess(&plan, std::slice::from_ref(&row), &routes);
        assert_eq!(gate.verdict(), Verdict::Pass);
        assert!(gate.uncovered_routes.is_empty());

        row.hits += 1;
        let gate = Gate::assess(&plan, &[row], &routes);
        assert_eq!(gate.verdict(), Verdict::Inconclusive);
        assert_eq!(gate.uncovered_routes, routes);
        assert_eq!(
            gate.gaps,
            [
                "availability lacks complete correlated observations",
                "Missing fault coverage: http-503",
                "Missing route coverage: /orders",
                "OpenAPI GET coverage incomplete or unavailable",
            ]
        );
    }

    #[test]
    fn a_pass_requires_samples_to_support_the_verdict() {
        let (plan, mut row) = exercise();
        row.baseline[0].assertion = Some(false);
        let gate = Gate::assess(&plan, &[row], &["/orders".into()]);
        assert_eq!(gate.verdict(), Verdict::Inconclusive);
        assert_eq!(gate.uncovered_routes, ["/orders"]);
        assert_eq!(
            gate.gaps[0],
            "availability pass does not match recorded observations"
        );
    }

    #[test]
    fn a_passing_row_cannot_hide_duplicate_or_unplanned_evidence() {
        let (plan, pass) = exercise();
        let (_, mut failed) = exercise();
        failed.verdict = Verdict::Fail;
        let mut rows = [pass, failed];
        for id in ["availability", "unplanned"] {
            rows[1].id = id.into();
            assert_eq!(
                Gate::assess(&plan, &rows, &["/orders".into()]).verdict(),
                Verdict::Error
            );
        }
    }

    #[test]
    fn an_empty_plan_cannot_pass() {
        let (mut plan, _) = exercise();
        plan.experiments.clear();
        plan.readiness = Policy::default();
        assert_eq!(
            Gate::assess(&plan, &[], &[]).verdict(),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn simulator_exercise_leaves_a_readiness_gap() {
        let (mut plan, row) = exercise();
        plan.target = "http://127.0.0.1:47112/health".into();
        let gate = Gate::assess(&plan, &[row], &["/orders".into()]);
        assert_eq!(gate.verdict(), Verdict::Inconclusive);
        assert_eq!(
            gate.gaps,
            ["Simulator controls alone cannot establish application readiness"]
        );
    }

    #[test]
    fn cleanup_error_takes_precedence_over_failure_and_coverage_gap() {
        let (plan, mut row) = exercise();
        let routes = ["/orders".into(), "/health".into()];
        row.verdict = Verdict::Fail;
        let gate = Gate::assess(&plan, std::slice::from_ref(&row), &routes);
        assert_eq!(gate.verdict(), Verdict::Fail);
        assert_eq!(gate.uncovered_routes, ["/health"]);
        assert!(!gate.gaps.is_empty());

        row.cleared = Some(false);
        let gate = Gate::assess(&plan, &[row], &routes);
        assert_eq!(gate.verdict(), Verdict::Error);
        assert_eq!(gate.errors, ["availability cleanup unconfirmed"]);
        assert_eq!(gate.failures, ["availability failed verification"]);
    }

    #[test]
    fn policy_rejects_unknown_faults_nonlocal_paths_and_duplicate_evidence() {
        let (plan, _) = exercise();
        let mut policy = plan.readiness;
        let evidence = Evidence {
            name: "results.xml".into(),
            format: "junit".into(),
            max_age_minutes: 60,
        };
        policy.evidence.push(evidence.clone());
        assert!(policy.validate().is_ok());

        policy.required_faults.push("unknown".into());
        assert!(policy.validate().is_err());
        policy.required_faults.pop();

        for path in [
            "/orders?debug=true",
            "//host",
            "/../admin",
            "/%2e%2e/admin",
            "/bad%",
        ] {
            policy.required_paths.push(path.into());
            assert!(policy.validate().is_err(), "{path}");
            policy.required_paths.pop();
        }
        // The plan's primary target may include escaped characters.
        policy.required_paths.push("/orders%20list".into());
        assert!(policy.validate().is_ok());

        policy.evidence.push(evidence);
        assert!(policy.validate().is_err());
    }
}
