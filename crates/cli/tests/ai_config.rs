#![cfg(unix)]

use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output, Stdio},
};

const SENTINEL: &str = "fake-api-key-secret";

fn config(home: &Path, args: &[&str], answers: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .env("HOME", home)
        .env("CHAOSYS_AI_KEY", SENTINEL)
        .arg("config")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    for stream in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(SENTINEL));
    }
    result
}

#[test]
fn user_profile_is_private_and_redacted() {
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().canonicalize().unwrap();
    let home = canonical.as_path();
    let dir = home.join(".config/chaosys");
    let answers = "https://lab.services.ai.azure.com/openai/v1/\nmy-model\nlow\nn\n";
    assert!(config(home, &["ai"], answers).status.success());
    let file = dir.join("ai.json");
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!fs::read_to_string(&file).unwrap().contains(SENTINEL));
    assert!(!dir.join("ai.key").exists());
    let output = config(home, &["show", "--json"], "");
    assert!(output.status.success());
    let show: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        show["endpoint"],
        "https://lab.services.ai.azure.com/openai/v1/chat/completions"
    );
    assert_eq!(show["deployment"], "my-model");
    assert_eq!(show["reasoning_effort"], "low");
    assert!(
        !config(home, &["ai", "--key", SENTINEL], "")
            .status
            .success()
    );
}

#[test]
fn environment_override_hides_endpoint_query_and_key() {
    let result = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .env("CHAOSYS_AI_MODEL", "local")
        .env(
            "CHAOSYS_AI_URL",
            "https://example.test/completions?private=query-secret",
        )
        .env("CHAOSYS_AI_KEY", SENTINEL)
        .args(["config", "show", "--json"])
        .output()
        .unwrap();
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success() && text.contains("https://example.test"));
    assert!(!text.contains("query-secret") && !text.contains(SENTINEL));
}
