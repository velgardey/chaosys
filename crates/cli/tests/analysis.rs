use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn invoke(root: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir(root)
        .env_clear()
        .env(
            "OPENAI_API_ENDPOINT",
            "https://example.services.ai.azure.com/openai/v1/",
        )
        .env("OPENAI_API_KEY", "fake-key-canary")
        .env("OPENAI_MODEL_NAME", "gpt-6-luna")
        .env("OPENAI_REASONING_EFFORT", "low")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("fake-key-canary"));
    }
    assert_eq!(output.status.success(), success, "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn schema_evidence_is_local_and_only_counts_reach_the_model() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("schema.sql"),
        "CREATE TABLE public.private_orders(private_column int);",
    )
    .unwrap();
    let evidence = invoke(dir, &["analyze"], true);
    assert_eq!(evidence["inventory"]["tables"][0], "private_orders");
    assert!(evidence["advice"].is_null());
    let body = invoke(dir, &["analyze", "--ai-preview"], true);
    assert_eq!(body["reasoning_effort"], "low");
    assert_eq!(body["model"], "gpt-6-luna");
    let context: Value =
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(context["tables"], 1);
    assert!(!body.to_string().contains("private_"));
    assert!(!body.to_string().contains("schema.sql"));
    let profile = invoke(dir, &["config", "show"], true);
    assert_eq!(profile["key_source"], "OPENAI_API_KEY");
    let setup = invoke(
        Path::new("../../examples/compose"),
        &["setup", "--ai-preview"],
        true,
    );
    assert_eq!(setup["response_format"]["json_schema"]["strict"], true);
    assert!(!setup.to_string().contains("PRICING_URL"));
}

#[test]
fn write_plan_requires_consent_before_docker() {
    let dir = Path::new("../../examples/orders");
    let preview = invoke(dir, &["plan"], true);
    assert_eq!(
        preview["plan"]["experiments"][0]["write"]["body"],
        "[redacted]"
    );
    for args in [
        &["test"][..],
        &["doctor"],
        &["check"],
        &["run"],
        &["compose", "check"],
        &["regress", "--record"],
    ] {
        let error = invoke(dir, args, false);
        assert!(
            error["error"].as_str().unwrap().contains("--allow-writes"),
            "{args:?}: {error}"
        );
    }
}
