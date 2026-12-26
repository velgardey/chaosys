//! One readiness run joins observed behavior, scope and independently supplied evidence.
use crate::{
    archive::{Imported, Observation, Report},
    engine,
    session::Session,
    ui,
};
use chaosys_core::{contracts, discovery, gate::Gate, plan::Plan, verification::Verdict};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn read_evidence(name: &str, age: u32) -> Result<Vec<u8>, String> {
    let path = Path::new(name);
    let meta = path
        .symlink_metadata()
        .map_err(|_| format!("{name}: missing evidence"))?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return Err(format!("{name}: expected regular file up to 4 MiB"));
    }
    if meta
        .modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_none_or(|d| d > Duration::from_secs(60 * age as u64))
    {
        return Err(format!("{name}: stale evidence or invalid timestamp"));
    }
    let mut buf = vec![];
    fs::File::open(path)
        .and_then(|file| file.take(4 * 1024 * 1024 + 1).read_to_end(&mut buf))
        .map_err(|_| format!("{name}: unreadable evidence"))?;
    if buf.len() > 4 * 1024 * 1024 {
        return Err("Evidence file too large".into());
    }
    Ok(buf)
}

fn imports(plan: &Plan, gate: &mut Gate) -> Vec<Imported> {
    let mut records = vec![];
    for e in &plan.readiness.evidence {
        let bytes = match read_evidence(&e.name, e.max_age_minutes) {
            Ok(b) => b,
            Err(error) => {
                gate.gaps.push(error);
                continue;
            }
        };
        let Ok(summary) = contracts::evaluate(&e.format, &bytes) else {
            gate.gaps
                .push(format!("{}: missing or invalid test results", e.name));
            continue;
        };
        if summary.failed > 0 {
            gate.failures.push(format!("{} has failed checks", e.name));
        }
        if summary.skipped > 0 || summary.passed + summary.failed == 0 {
            gate.gaps
                .push(format!("{} has skipped or missing checks", e.name));
        }
        records.push(Imported {
            name: e.name.clone(),
            format: e.format.clone(),
            summary,
            sha256: format!("{:x}", Sha256::digest(&bytes)),
        });
    }
    records
}

pub async fn check(plan: Plan, json: bool) -> Result<u8, String> {
    execute(plan, json, None).await
}

pub async fn execute(
    plan: Plan,
    json: bool,
    regression: Option<crate::regression::Regression>,
) -> Result<u8, String> {
    let inventory = discovery::discover(Path::new("."))?;

    let mut session = Session::open(false).await?;
    let tests = engine::run(&mut session.client, &plan, !json).await;
    session.close().await?;
    finish(plan, inventory, tests?, json, None, regression)
}

pub fn plan_hash(plan: &Plan, upstream: Option<&str>) -> Result<String, String> {
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&plan).map_err(|e| e.to_string())?);
    if let Some(origin) = upstream {
        digest.update(b"\0compose\0");
        digest.update(origin);
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// Compose and native execution share the same gate and host-side evidence policy.
pub fn finish(
    plan: Plan,
    inventory: discovery::Inventory,
    rows: Vec<chaosys_core::verification::ResultRow>,
    json: bool,
    upstream: Option<&str>,
    regression: Option<crate::regression::Regression>,
) -> Result<u8, String> {
    let incomplete_routes = inventory.incomplete_routes;
    let mut report = assess(plan, inventory, rows, upstream)?;
    let coverage = regression
        .as_ref()
        .map(|mode| mode.coverage_changes(&report, incomplete_routes))
        .unwrap_or_default();
    report.gate.gaps.extend(coverage.iter().cloned());
    report.verdict = report.gate.verdict();
    report
        .persist()
        .map_err(|e| format!("Could not save readiness report: {e}"))?;
    if !json {
        display(&report);
    }
    if let Some(regression) = regression {
        return regression.finish(&report, incomplete_routes, coverage, json);
    }
    if json {
        println!("{}", json!(report));
    }
    Ok(report.code())
}

/// Construct a run without publishing it as the latest standalone check.
pub(crate) fn assess(
    plan: Plan,
    inventory: discovery::Inventory,
    rows: Vec<chaosys_core::verification::ResultRow>,
    upstream: Option<&str>,
) -> Result<Report, String> {
    let plan_hash = plan_hash(&plan, upstream)?;
    let mut gate = Gate::assess(&plan, &rows, &inventory.routes);
    if plan.readiness.require_all_gets && inventory.incomplete_routes {
        gate.gaps.push("OpenAPI route discovery incomplete".into());
    }
    let imports = imports(&plan, &mut gate);
    let verdict = gate.verdict();
    let mut results = vec![];
    for row in rows {
        let e = plan
            .experiments
            .iter()
            .find(|e| e.id == row.id)
            .ok_or("Unknown experiment result")?;
        results.push(Observation {
            path: plan.path_for(e).into(),
            correlated: e.correlate,
            max_ms: e.max_ms,
            write_method: e.write.as_ref().map(|w| w.method.clone()),
            step_statuses: e.checks().iter().map(|step| step.status).collect(),
            row,
        });
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut warnings = inventory.warnings;
    // A passing plan covers only the requested faults. These are review hints,
    // independent of mandatory policy requirements and observed failures.
    let omitted: Vec<_> = chaosys_core::faults::CATALOG
        .iter()
        .filter(|fault| !plan.experiments.iter().any(|e| e.fault == fault.id))
        .map(|fault| fault.id)
        .collect();
    if !omitted.is_empty() {
        warnings.push(format!(
            "HTTP faults outside this plan: {}",
            omitted.join(", ")
        ));
    }
    if plan
        .experiments
        .iter()
        .any(|e| e.fault == "delay" && e.max_ms.is_none())
    {
        warnings.push("A delay experiment has no max_ms response deadline.".into());
    }
    if inventory
        .services
        .iter()
        .any(|s| matches!(s.kind.as_str(), "postgres" | "redis" | "valkey"))
    {
        warnings.push("HTTP tests do not verify database or cache fault handling.".into());
    }
    if imports.is_empty() {
        warnings.push("No external suites verified".to_owned());
    }
    let report = Report {
        version: 1,
        run_id: id,
        created_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        verdict,
        plan_sha256: plan_hash,
        scope: if upstream.is_some() {
            "compose"
        } else if plan.is_simulator() {
            "simulator"
        } else {
            "application"
        }
        .into(),
        planned: plan.experiments.len(),
        results,
        services: inventory.services,
        routes: inventory.routes,
        warnings,
        gate,
        imports,
    };
    Ok(report)
}

fn display(report: &Report) {
    let verdict = report.verdict;
    let gate = &report.gate;
    for gap in &gate.gaps {
        ui::outcome(false, "Gap", gap);
    }
    for failure in &gate.failures {
        ui::outcome(false, "Failed", failure);
    }
    for error in &gate.errors {
        ui::outcome(false, "Error", error);
    }
    for route in &gate.uncovered_routes {
        ui::step("Untested GET", route);
    }
    for warning in &report.warnings {
        ui::step("Scope", warning);
    }
    ui::outcome(
        verdict == Verdict::Pass,
        &format!("{verdict:?}"),
        "Configured readiness checks only",
    );
    ui::step(
        "Report",
        &format!(".chaosys/runs/{}/report.html", report.run_id),
    );
}
