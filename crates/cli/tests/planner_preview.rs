//! Preview must work without an endpoint, credential, agent or Docker daemon.
use serde_json::json;
use std::process::Command;

#[test]
fn previews_only_the_deployment_and_public_fault_context() {
    let output = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir("../../examples/catalog")
        .env_clear()
        .env("CHAOSYS_AI_MODEL", "my-luna-deployment")
        .args(["suggest", "--preview", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body.as_object().unwrap().len(), 2);
    assert_eq!(body["model"], "my-luna-deployment");
    assert_eq!(
        body["messages"][1],
        json!({
            "role":"user",
            "content":r#"{"fault_ids":["http-503","delay"]}"#
        })
    );
    for private in ["pricing-outage", "127.0.0.1", "price_cents"] {
        assert!(!body.to_string().contains(private));
    }
}
