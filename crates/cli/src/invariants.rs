//! A read-only boundary between application-owned evidence and pure decisions.
use crate::ui;
use chaosys_core::{invariants::evaluate, verification::Verdict};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

fn bounded(input: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    input
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read invariant input")?;
    if bytes.len() > 65536 {
        return Err("Invariant input exceeds 64 KiB".into());
    }
    Ok(bytes)
}

pub fn verify(policy: &str, json: bool) -> Result<u8, String> {
    let path = Path::new(policy);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Expected a regular invariant policy file".into());
    }
    let policy = bounded(File::open(path).map_err(|_| "Cannot open invariant policy")?)?;
    let assessment = evaluate(&policy, &bounded(io::stdin().lock())?)?;
    if json {
        println!("{}", serde_json::json!(assessment));
    } else {
        ui::banner("Business invariants");
        for row in assessment.results {
            ui::outcome(
                row.verdict == Verdict::Pass,
                &row.id,
                &format!(
                    "{:?}  ·  {}  ·  observed {}  ·  expected {:?} {}",
                    row.verdict,
                    row.field,
                    row.observed
                        .map_or_else(|| "missing".into(), |n| n.to_string()),
                    row.op,
                    row.expected
                ),
            );
        }
    }
    Ok(match assessment.verdict {
        Verdict::Pass => 0,
        Verdict::Fail => 1,
        _ => 2,
    })
}
