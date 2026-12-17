//! Read archived checks. Only compare experiments from the same reviewed plan.
use crate::{archive::Report, ui};
use chaosys_core::verification::Verdict;
use serde_json::json;
use std::collections::BTreeMap;

pub fn report(id: Option<&str>, json_output: bool) -> Result<u8, String> {
    let data = Report::load(id)?;
    if json_output {
        println!("{}", json!(data));
    } else {
        ui::step("Verdict", &format!("{:?}", data.verdict));
        for (label, items) in [
            ("Error", &data.gate.errors),
            ("Failure", &data.gate.failures),
            ("Gap", &data.gate.gaps),
            ("Warning", &data.warnings),
            ("Untested GET", &data.gate.uncovered_routes),
        ] {
            for item in items {
                ui::step(label, item);
            }
        }
        ui::step(
            "HTML",
            &format!(".chaosys/runs/{}/report.html", data.run_id),
        );
    }
    Ok(data.code())
}

#[derive(serde::Serialize)]
pub(crate) struct Change<'a> {
    id: &'a str,
    before: String,
    after: String,
}

fn label(verdict: Option<Verdict>) -> String {
    verdict.map_or_else(
        || "NOT_RUN".into(),
        |v| format!("{v:?}").to_ascii_uppercase(),
    )
}

pub(crate) fn changes<'a>(old: &'a Report, new: &'a Report) -> Result<Vec<Change<'a>>, String> {
    if old.plan_sha256 != new.plan_sha256 {
        return Err("Plan changed. Review both reports separately.".into());
    }
    // Early termination can leave an experiment absent from either report.
    let mut pairs = BTreeMap::<&str, [Option<Verdict>; 2]>::new();
    for (index, report) in [old, new].iter().enumerate() {
        for result in &report.results {
            pairs.entry(&result.row.id).or_default()[index] = Some(result.row.verdict);
        }
    }
    Ok(pairs
        .into_iter()
        .filter(|(_, [a, b])| a != b)
        .map(|(id, [a, b])| Change {
            id,
            before: label(a),
            after: label(b),
        })
        .collect())
}

pub fn compare(id: &str, json_output: bool) -> Result<u8, String> {
    let old = Report::load(Some(id))?;
    let new = Report::load(None)?;
    let changes = changes(&old, &new)?;
    if json_output {
        println!(
            "{}",
            json!({
                "from": old.run_id, "to": new.run_id,
                "before": old.verdict, "after": new.verdict, "changes": changes
            })
        );
    } else {
        ui::step("Check", &format!("{:?} → {:?}", old.verdict, new.verdict));
        ui::step("Changed experiments", &changes.len().to_string());
        display(&changes);
    }
    Ok(0)
}

pub(crate) fn display(changes: &[Change]) {
    for change in changes {
        ui::step(change.id, &format!("{} → {}", change.before, change.after));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_experiments_are_distinct_from_inconclusive_ones() {
        assert_eq!(label(None), "NOT_RUN");
        assert_eq!(label(Some(Verdict::Inconclusive)), "INCONCLUSIVE");
    }
}
