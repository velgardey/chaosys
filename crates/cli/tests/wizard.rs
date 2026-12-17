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
