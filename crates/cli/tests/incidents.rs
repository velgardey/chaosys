use std::io::Write;
use std::process::{Command, Stdio};

const EVIDENCE: &str = "\
network_timeout 2 0 2
network_reset 2 0 2
postgres-lock 0 2 0
postgres-rollback 1 2 1
postgres-standby 0 1 0
redis-rollout 2 0 2
redis-expiry 1 0 1
cache-stale 0 2500 0
";

fn run(evidence: &str, expected: i32) -> serde_json::Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .args(["verify", "incidents", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(evidence.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(expected));
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn success_requires_every_recovery_check() {
    let report = run(EVIDENCE, 0);
    assert_eq!(report["verdict"], "PASS");
    assert_eq!(report["observations"].as_array().unwrap().len(), 8);
    let failed = run(&EVIDENCE.replace("0 2500 0", "0 2500 2500"), 1);
    assert_eq!(failed["verdict"], "FAIL");
    assert_eq!(failed["observations"][7]["detected"], true);
    assert_eq!(failed["observations"][7]["recovered"], false);
}

#[test]
fn incomplete_and_oversized_inputs_are_errors() {
    assert_eq!(run("", 2)["verdict"], "ERROR");
    assert_eq!(run(&"z".repeat(8193), 2)["verdict"], "ERROR");
}
