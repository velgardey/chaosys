use serde_json::Value;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn verify(facts: &[u8], code: i32) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .args([
            "verify",
            "invariants",
            "../../examples/invariants/order.yaml",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(facts).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn checks_facts_and_reserves_exit_two_for_incomplete_or_invalid_inputs() {
    assert_eq!(
        verify(br#"{"charge_count":1,"charged_cents":10000,"stock":9}"#, 0)["verdict"],
        "PASS"
    );
    assert_eq!(
        verify(br#"{"charge_count":2,"charged_cents":20000,"stock":8}"#, 1)["verdict"],
        "FAIL"
    );
    assert_eq!(
        verify(br#"{"charge_count":1,"stock":9}"#, 2)["verdict"],
        "INCONCLUSIVE"
    );
    assert_eq!(
        verify(br#"{"charge_count":2,"charge_count":1}"#, 2)["verdict"],
        "ERROR"
    );
}
