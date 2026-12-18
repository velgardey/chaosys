use chaosys_core::plan;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for file in ["compose.yaml", "openapi.yaml"] {
        fs::copy(
            Path::new("../../examples/compose").join(file),
            root.path().join(file),
        )
        .unwrap();
    }
    fs::write(
        root.path().join("server.ts"),
        "const customerCanary = 'neverShare'; retry(timeout);",
    )
    .unwrap();
    fs::write(
        root.path().join("schema.sql"),
        "CREATE TABLE billingCanary(id int);",
    )
    .unwrap();
    root
}

fn start(dir: &Path, answers: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .current_dir(dir)
        .env(
            "OPENAI_API_ENDPOINT",
            "https://sample.services.ai.azure.com",
        )
        .env("OPENAI_MODEL_NAME", "demo")
        .arg("start")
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
    let text = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{text}");
    assert!(result.stdout.is_empty());
    text
}

#[test]
fn privacy_precedes_discovery_and_defaults_to_no_action() {
    let root = fixture();
    fs::write(root.path().join("chaosys.yaml"), "invalid").unwrap();
    for answer in ["", "\n", "wrong\n0\n"] {
        let log = start(root.path(), answer);
        assert!(log.contains("Privacy"));
        assert!(
            !log.contains("Existing plan")
                && !log.contains("Discovery")
                && !log.contains("Destination")
        );
    }
}
#[test]
fn local_contract_draft_has_complete_fault_coverage_and_preserves_existing_plan() {
    let root = fixture();
    let path = root.path().join("chaosys.yaml");
    let log = start(root.path(), "1\ns\n");
    assert!(!log.contains("Destination") && !log.contains("Source hints"));
    let plan = plan::load(&path).unwrap();
    assert!(plan.target.ends_with("/catalog"));
    assert_eq!(plan.experiments.len(), 12);
    for e in plan.experiments {
        assert_eq!(e.field.as_deref(), Some("/price_cents"));
        assert_eq!(e.value, Some(serde_json::json!(10000)));
        assert!(e.correlate && e.write.is_none());
    }
    let before = fs::read(&path).unwrap();
    let again = start(root.path(), "4\ny\nr\n");
    assert!(again.contains("Existing plan") && !again.contains("Destination"));
    assert_eq!(before, fs::read(path).unwrap());
}

#[test]
fn consent_controls_source_and_model_independently() {
    let root = fixture();
    let dir = root.path();
    let local = start(dir, "2\n\n");
    assert!(local.contains("Source hints") && !local.contains("Destination"));
    for mode in [3, 4] {
        let text = start(dir, &format!("{mode}\np\nn\n\n"));
        let preview = text
            .split_once("› {")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert_eq!(preview.contains("source_files"), mode == 4);
        for secret in [
            "neverShare",
            "customerCanary",
            "billingCanary",
            "/catalog",
            "PRICING_URL",
            "price_cents",
            "10000",
            "server.ts",
        ] {
            assert!(!preview.contains(secret), "{secret}");
        }
        assert!(text.contains("Local recommendation") && !text.contains("Continuing locally"));
    }
    assert!(!dir.join("chaosys.yaml").exists());
}
#[test]
fn missing_key_falls_back_without_losing_checks() {
    let root = fixture();
    let text = start(root.path(), "4\ny\ns\n");
    assert!(text.contains("Continuing locally") && text.contains("OPENAI_API_KEY"));
    assert_eq!(
        plan::load(&root.path().join("chaosys.yaml"))
            .unwrap()
            .experiments
            .len(),
        12
    );
}
#[test]
fn unsupported_project_returns_advice_only() {
    let root = tempfile::tempdir().unwrap();
    let text = start(root.path(), "3\np\nn\n");
    assert!(text.contains("No runnable plan") && text.contains("eligible_http_dependencies"));
    assert_eq!(root.path().read_dir().unwrap().count(), 0);
}

#[test]
fn source_without_openapi_can_suggest_a_get_and_prioritize_timeouts() {
    let root = fixture();
    let dir = root.path();
    fs::write(dir.join("openapi.yaml"), "openapi: 3.1.0\npaths: {}\n").unwrap();
    fs::write(
        dir.join("api.py"),
        "@app.get('/products')\nasync def catalog(): pass",
    )
    .unwrap();
    let basic = start(dir, "1\n\n");
    assert!(basic.contains("No static GET"));
    let log = start(dir, "2\n\ns\n");
    assert!(log.contains("Inferred GETs") && log.contains("Exploratory only"));
    let plan = plan::load(&dir.join("chaosys.yaml")).unwrap();
    assert!(plan.target.ends_with("/products"));
    assert_eq!(plan.experiments[0].fault, "delay");
    assert_eq!(plan.experiments.len(), 4);
    assert!(
        plan.experiments
            .iter()
            .all(|e| e.field.is_none() && !e.correlate)
    );
}
