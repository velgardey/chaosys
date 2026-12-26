//! Exercise discovery, consent boundaries and preflight with Docker unavailable.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn fixture(example: &str, files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in files {
        fs::copy(
            Path::new("../../examples").join(example).join(file),
            dir.path().join(file),
        )
        .unwrap();
    }
    dir
}

fn suite(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .arg("suite")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn preview_names_the_missing_edge_and_never_saves_or_starts() {
    let tmp = fixture("storefront", &["compose.yaml", "chaosys.yaml"]);
    let dir = tmp.path();
    let preview = suite(dir, &[], 0);
    assert_eq!(preview["executed"], false);
    assert_eq!(preview["plans"][0]["name"], "chaosys.yaml");
    assert_eq!(preview["uncovered"][0]["variable"], "STOCK_URL");
    let args = [
        "add",
        "stock",
        "storefront",
        "STOCK_URL",
        "--path",
        "/stock",
        "--assert",
        "/units",
        "8",
        "--seed",
        "17",
        "--fault",
        "delay",
    ];
    let added = suite(dir, &args, 0);
    assert_eq!(added["plan"]["compose"]["seed"], 17);
    let file = dir.join("chaosys.d/stock.yaml");
    let original = fs::read(&file).unwrap();
    suite(dir, &args, 2);
    assert_eq!(fs::read(file).unwrap(), original);
    let second = suite(dir, &[], 0);
    assert_eq!(second["plans"][1]["checks"][0]["fault"], "delay");
    assert_eq!(second["uncovered"], json!([]));
    assert!(!dir.join(".chaosys").exists());
}

#[test]
fn rejects_invalid_late_binding_before_starting_any_plan() {
    let tmp = fixture("storefront", &["compose.yaml", "chaosys.yaml"]);
    let dir = tmp.path();
    fs::create_dir(dir.join("chaosys.d")).unwrap();
    let plan = fs::read_to_string(dir.join("chaosys.yaml")).unwrap();
    fs::write(dir.join("chaosys.d/z.yaml"), plan.replace("48081", "48082")).unwrap();
    let error = suite(dir, &["run"], 2);
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("chaosys.d/z.yaml")
    );
    assert!(!dir.join(".chaosys").exists());
}

#[test]
fn detects_deduplicated_fixture_controls_without_leaking_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("compose.yaml"),"services:\n  cache: {image: 'redis:7.4'}\n  replica: {image: 'redis:7.4'}\n  db: {image: 'postgres:17', environment: {PASSWORD: secretCanary}}\n").unwrap();
    let preview = suite(dir, &[], 0);
    assert_eq!(
        preview["controls"],
        json!(["postgres-transactions", "redis-outage"])
    );
    assert!(!preview.to_string().contains("secretCanary"));
    assert_eq!(
        suite(dir, &["run", "--include-controls"], 2)["verdict"],
        "ERROR"
    );
    assert!(!dir.join(".chaosys").exists());
}

#[test]
fn contract_draft_is_traced_and_existing_plans_are_protected() {
    let tmp = fixture("compose", &["compose.yaml", "openapi.yaml"]);
    let dir = tmp.path();
    for name in ["../bad", "bad.yaml", "AUX", ""] {
        suite(
            dir,
            &["add", name, "catalog", "PRICING_URL", "--path", "/catalog"],
            2,
        );
    }
    let base = [
        "add",
        "pricing",
        "catalog",
        "PRICING_URL",
        "--path",
        "/catalog",
    ];
    for flags in [
        &["--ai"][..],
        &["--fault", "bogus"],
        &["--extended", "--fault", "delay"],
    ] {
        suite(dir, &[base.as_slice(), flags].concat(), 2);
    }
    assert!(!dir.join("chaosys.d").exists());
    let added = suite(dir, &base, 0);
    let e = &added["plan"]["experiments"][0];
    assert_eq!(e["field"], "/price_cents");
    assert_eq!(e["value"], 10000);
    assert_eq!(e["correlate"], true);
    let error = suite(dir, &["run", "--include-controls"], 2);
    assert!(error["error"].as_str().unwrap().contains("No PostgreSQL"));
    assert!(!dir.join(".chaosys").exists());
}

#[test]
fn writes_never_reach_suite_execution() {
    let tmp = fixture("orders", &["compose.yaml", "chaosys.yaml"]);
    for args in [&["run"][..], &["run", "--allow-writes"]] {
        let out = suite(tmp.path(), args, 2);
        assert!(!out.to_string().contains("book"));
    }
    assert!(!tmp.path().join(".chaosys").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn transport_error_stops_the_queue_and_saves_partial_evidence() {
    let tmp = fixture("storefront", &["compose.yaml", "chaosys.yaml"]);
    let dir = tmp.path();
    suite(
        dir,
        &[
            "add",
            "stock",
            "storefront",
            "STOCK_URL",
            "--path",
            "/stock",
            "--assert",
            "/units",
            "8",
        ],
        0,
    );
    let report = suite(dir, &["run"], 2);
    assert_eq!(report["application_verdict"], "ERROR");
    assert_eq!(report["verdict"], "ERROR");
    assert_eq!(report["planned"].as_array().unwrap().len(), 2);
    assert_eq!(report["errors"].as_array().unwrap().len(), 1);
    assert_eq!(report["applications"], json!([]));
    let bytes = fs::read(dir.join(report["archive"].as_str().unwrap())).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), report);
    assert!(!dir.join(".chaosys/runs/latest").exists());
}
