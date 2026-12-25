//! Exercise the evidence boundary without granting the CLI Docker or Kubernetes access.
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn check(lab: &str, bytes: &[u8], code: i32) {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .args(["verify", lab, "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    cli.stdin.take().unwrap().write_all(bytes).unwrap();
    let result = cli.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["verdict"], ["PASS", "FAIL", "ERROR"][code as usize]);
    if code < 2 {
        assert_eq!(
            report["observations"],
            serde_json::from_slice::<Value>(bytes).unwrap()
        );
        assert_eq!(report["failures"].as_array().unwrap().is_empty(), code == 0);
    }
}

fn mutations(lab: &str, valid: Value, cases: &[(&str, Value)]) {
    check(lab, valid.to_string().as_bytes(), 0);
    for (key, bad) in cases {
        let mut altered = valid.clone();
        altered[key] = bad.clone();
        check(lab, altered.to_string().as_bytes(), 1);
    }
    let mut incomplete = valid.clone();
    incomplete.as_object_mut().unwrap().remove("cleaned");
    check(lab, incomplete.to_string().as_bytes(), 2);
    let mut forged = valid;
    forged["verdict"] = json!("PASS");
    check(lab, forged.to_string().as_bytes(), 2);
}

#[test]
fn sentinel_requires_quorum_loss_recovery_and_continued_replication() {
    mutations(
        "quorum",
        json!({"members":3,"required":2,"usable":[3,2,1,3],
        "quorum":[true,true,false,true],"replicated":[true,true,true,true],"cleaned":true}),
        &[
            ("members", json!(5)),
            ("required", json!(1)),
            ("usable", json!([3, 2, 2, 3])),
            ("quorum", json!([true, true, true, true])),
            ("quorum", json!([true, true, false, false])),
            ("replicated", json!([true, true, false, true])),
            ("cleaned", json!(false)),
        ],
    );
}

#[test]
fn pods_require_a_live_control_and_complete_measurements() {
    mutations(
        "pods",
        json!({"endpoints":[3,2,0,3],"responders":[3,2,0,3],
        "attempts":[120,120,120,120],"successes":[120,120,0,120],
        "control":[true,true,true,true],"concurrency":12,"cleaned":true}),
        &[
            ("endpoints", json!([3, 3, 0, 3])),
            ("responders", json!([3, 1, 0, 3])),
            ("control", json!([true, true, false, true])),
            ("attempts", json!([120, 120, 0, 120])),
            ("successes", json!([120, 119, 0, 120])),
            ("concurrency", json!(1)),
            ("cleaned", json!(false)),
        ],
    );
    check("pods", &[b' '; 8193], 2);
}
