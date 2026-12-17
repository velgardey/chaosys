use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .env_clear()
        .current_dir(dir)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

const STACK: &str = r#"
services:
  api:
    image: api:local
    expose: [8000]
    environment:
      STOCK_URL: http://stock:9000
      PRICE_URL: http://price:9001
      REGION: hidden
  stock:
    image: stock:local
  price:
    image: price:local
"#;

#[test]
fn offline_onboarding_pins_the_edge_and_refuses_drift() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("compose.yaml"), STACK).unwrap();
    let graph = cli(dir, &["discover"], 0);
    assert_eq!(graph["version"], 1);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 2);
    assert_eq!(graph["candidates"].as_array().unwrap().len(), 2);
    assert!(!graph.to_string().contains("hidden"));
    cli(dir, &["compose", "init"], 2);
    let args = [
        "init",
        "--compose",
        "api",
        "PRICE_URL",
        "--path",
        "/stock",
        "--assert",
        "/price",
        "20",
        "--trace",
    ];
    let draft = cli(dir, &args, 0);
    let plan = &draft["plan"];
    assert_eq!(plan["target"], "http://127.0.0.1:8000/stock");
    assert_eq!(plan["compose"]["dependency"], "price");
    assert_eq!(plan["experiments"][0]["value"], 20);
    assert_eq!(plan["experiments"][0]["correlate"], true);
    cli(dir, &args, 2);
    let preview = cli(dir, &["plan"], 0);
    assert_eq!(preview["plan"], *plan);
    assert_eq!(preview["dependency"], "price");
    assert!(!preview.to_string().contains("hidden"));
    fs::write(
        dir.join("compose.yaml"),
        STACK
            .replace("http://price:9001", "http://stock:9001")
            .replace("  price:\n    image: price:local", ""),
    )
    .unwrap();
    assert!(
        cli(dir, &["test"], 2)["error"]
            .as_str()
            .unwrap()
            .contains("changed")
    );
}

#[test]
fn bad_inputs_do_not_create_a_plan_or_run_docker() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("compose.yaml"), STACK).unwrap();
    for tail in [
        &["--path", "//elsewhere"][..],
        &["--assert", "/price", "bad"],
        &["--path", "/a", "--path", "/b"],
        &["--guided"],
    ] {
        let mut args = vec!["compose", "init", "api", "STOCK_URL"];
        args.extend(tail);
        cli(dir, &args, 2);
        assert!(!dir.join("chaosys.yaml").exists());
    }
}

#[test]
fn interactive_confirmation_controls_creation() {
    use std::{io::Write, process::Stdio};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("compose.yaml"), STACK).unwrap();
    for (choice, code) in [("n", 2), ("y", 0)] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
            .env_clear()
            .current_dir(dir)
            .args(["init", "--compose", "--guided"])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "1\n/product\n/price\n20\ny\n{choice}"
        )
        .unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(code));
        assert_eq!(dir.join("chaosys.yaml").exists(), code == 0);
    }
    let preview = cli(dir, &["plan"], 0);
    assert_eq!(preview["plan"]["target"], "http://127.0.0.1:8000/product");
    assert_eq!(preview["variable"], "PRICE_URL");
}

#[test]
fn discovery_and_plan_generation_keep_private_metadata_out() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("compose.yaml"),
        STACK.replace("PRICE_URL", "PRIVATE_KEY_URL"),
    )
    .unwrap();
    let graph = cli(dir, &["discover"], 0);
    assert!(!graph.to_string().contains("PRIVATE_KEY"));
    assert_eq!(graph["candidates"], serde_json::json!([]));
    fs::write(
        dir.join("compose.yaml"),
        STACK.replace("REGION", "CHAOSYS_SEED"),
    )
    .unwrap();
    cli(
        dir,
        &["compose", "init", "api", "PRICE_URL", "--seed", "123"],
        2,
    );
    let large = format!("\"{}\"", "a".repeat(68000));
    cli(
        dir,
        &[
            "compose",
            "init",
            "api",
            "PRICE_URL",
            "--assert",
            "/price",
            &large,
        ],
        2,
    );
    assert!(!dir.join("chaosys.yaml").exists());
}
