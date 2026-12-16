use chaosys_core::incidents::evaluate;
use serde_json::json;
use std::{
    io::{self, Read},
    process::ExitCode,
};

/// Keep the verifier offline. Only the host fixture runner needs Docker access.
pub fn verify(json_output: bool) -> ExitCode {
    let mut input = String::new();
    let result = io::stdin()
        .take(8193)
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())
        .and_then(|len| {
            if len > 8192 {
                Err("evidence exceeds 8 KiB".into())
            } else {
                evaluate(&input)
            }
        });
    let rows = match result {
        Ok(rows) => rows,
        Err(error) => {
            if json_output {
                println!("{}", json!({"verdict":"ERROR","error":error}));
            } else {
                eprintln!("ERROR: {error}");
            }
            return ExitCode::from(2);
        }
    };
    let passed = rows.iter().all(|r| r.detected && r.recovered);
    let verdict = if passed { "PASS" } else { "FAIL" };
    if json_output {
        println!(
            "{}",
            json!({"verdict":verdict,"phases":["baseline","incident","recovery"],"observations":rows})
        );
    } else {
        println!("Incident controls      baseline → incident → recovery");
        for row in rows {
            let [a, b, c] = row.observed;
            let status = if row.detected && row.recovered {
                "PASS"
            } else {
                "FAIL"
            };
            println!("{status} {:<19} {a} → {b} → {c}  {}", row.id, row.metric);
            if status == "FAIL" {
                println!("     Expected {:?}", row.expected);
            }
        }
        println!("{verdict}  Incident reproduction and recovery");
    }
    ExitCode::from(u8::from(!passed))
}
