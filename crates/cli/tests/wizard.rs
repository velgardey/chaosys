use chaosys_core::plan;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("compose.yaml"),
        r#"
services:
  api:
    image: api:local
    expose: [8080]
    environment:
      STOCK_URL: http://stock:9000
      REGION: hidden
  stock:
    image: stock:local
"#,
    )
    .unwrap();
    tmp
}

fn setup(dir: &Path, answers: &str, code: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .env("PATH", dir)
        .current_dir(dir)
        .arg("setup")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{text}");
    assert!(!text.contains("hidden"));
    text
}

#[test]
fn preview_and_input_interruptions_leave_project_untouched() {
    let tmp = project();
    let dir = tmp.path();
    setup(dir, "1\n/", 2);
    let review = setup(dir, "\n\n\n\n\nn\n", 0);
    assert!(review.contains("5/5"));
    assert!(!review.contains("malformed-json"));
    assert_eq!(dir.read_dir().unwrap().count(), 1);
}

#[test]
fn retry_invalid_answers_save_a_single_fault_and_decline_docker() {
    let tmp = project();
    let dir = tmp.path();
    let text = setup(
        dir,
        "0\n1\n//elsewhere\n/item\nbad\n/price\nbad\n20\nyes\n8\ny\nn\n",
        0,
    );
    assert!(text.contains("/price = 20"));
    assert!(text.contains("Run these exploratory checks"));
    let file = dir.join("chaosys.yaml");
    let saved = plan::load(&file).unwrap();
    assert_eq!(saved.target, "http://127.0.0.1:8080/item");
    assert_eq!(saved.experiments.len(), 1);
    let exp = &saved.experiments[0];
    assert_eq!(exp.fault, "malformed-json");
    assert!(exp.correlate);
    assert_eq!(exp.value, Some(serde_json::json!(20)));
    assert_eq!(exp.field.as_deref(), Some("/price"));
    let before = fs::read(&file).unwrap();
    assert!(setup(dir, "", 2).contains("already exists"));
    assert_eq!(fs::read(file).unwrap(), before);
}

#[test]
fn saving_does_not_authorize_running() {
    let tmp = project();
    setup(tmp.path(), "\n\n\n\n\ny\n", 0);
    let saved = plan::load(&tmp.path().join("chaosys.yaml")).unwrap();
    assert_eq!(saved.experiments.len(), 4);
    assert!(
        saved
            .experiments
            .iter()
            .all(|e| !e.correlate && e.field.is_none())
    );
}

#[cfg(unix)]
#[test]
fn explicit_run_reaches_compose_and_keeps_plan_when_docker_is_missing() {
    let tmp = project();
    let text = setup(tmp.path(), "\n\n\n\n\ny\ny\n", 2);
    assert!(text.contains("Isolated Compose"), "{text}");
    plan::load(&tmp.path().join("chaosys.yaml")).unwrap();
}

#[test]
fn setup_preview_uses_profile_without_a_key_and_excludes_repository_strings() {
    let tmp = project();
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().canonicalize().unwrap();
    let profile = canonical.join("chaosys");
    fs::create_dir(&profile).unwrap();
    let file = profile.join("ai.json");
    fs::write(&file,r#"{"endpoint":"https://example.openai.azure.com","deployment":"example-luna","reasoning_effort":"medium","saved_key":true}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(
        tmp.path().join("openapi.yaml"),
        "openapi: 3.0.1\npaths:\n  /product-private: {get: {}}\n  /secret/{id}: {get: {}}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .env("XDG_CONFIG_HOME", &canonical)
        .env("APPDATA", home.path())
        .current_dir(tmp.path())
        .args(["setup", "--ai-preview", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let body: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(body["model"], "example-luna");
    assert_eq!(body["reasoning_effort"], "medium");
    assert_eq!(body["max_completion_tokens"], 4096);
    let hints: serde_json::Value =
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        hints["get_routes"],
        serde_json::json!([{"index":0,"kind":"catalog"}])
    );
    assert_eq!(hints["dependencies"][0]["kind"], "inventory");
    for private in [
        "private",
        "hidden",
        "stock",
        "secret",
        "9000",
        "openai.azure.com",
    ] {
        assert!(!body.to_string().contains(private));
    }
    assert!(!tmp.path().join("chaosys.yaml").exists());
}

#[test]
fn full_suite_requires_assertion_and_retains_all_checks() {
    let dir = project();
    let size = chaosys_core::faults::CATALOG.len();
    setup(
        dir.path(),
        &format!("1\n/item\n/price\n20\ny\n{}\ny\nn\n", size + 2),
        0,
    );
    let saved = plan::load(&dir.path().join("chaosys.yaml")).unwrap();
    assert_eq!(saved.experiments.len(), size);
    assert!(
        saved
            .experiments
            .iter()
            .all(|e| e.correlate && e.field.as_deref() == Some("/price"))
    );
}

#[test]
fn setup_without_compose_confines_the_plan_to_a_new_fixture() {
    let temp = tempfile::tempdir().unwrap();
    let answers = "y\napi:local\n8000\nPRICE_URL\nprice:local\n8001\n";
    setup(temp.path(), &format!("{answers}n\n"), 0);
    assert!(!temp.path().join("chaosys-lab").exists());
    setup(
        temp.path(),
        &format!("{answers}y\n1\n/product\n\nn\n1\ny\nn\n"),
        0,
    );
    assert!(!temp.path().join("chaosys.yaml").exists());
    let saved = plan::load(&temp.path().join("chaosys-lab/chaosys.yaml")).unwrap();
    assert_eq!(saved.target, "http://127.0.0.1:8000/product");
}

#[cfg(unix)]
#[test]
fn ai_setup_can_configure_then_decline_before_sending() {
    let tmp = project();
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .env("HOME", home.path().canonicalize().unwrap())
        .current_dir(tmp.path())
        .args(["setup", "--ai"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"y\nhttps://example.openai.azure.com\nluna\nlow\nn\nn\n1\n/product\n\nn\n1\nn\n",
        )
        .unwrap();
    let result = child.wait_with_output().unwrap();
    let text = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{text}");
    assert!(
        text.contains("https://example.openai.azure.com/openai/v1/chat/completions")
            && text.contains("Full GET target")
    );
    assert!(home.path().join(".config/chaosys/ai.json").exists());
    assert!(!tmp.path().join("chaosys.yaml").exists());
}
