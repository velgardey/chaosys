//! Exercise the public advice workflow without Docker or live credentials.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("compose.yaml"),
        r#"services:
  privateapp:
    image: privateapp:local
    expose: [48080]
    environment:
      PRICING_URL: http://amountsvc:48081
      STOCK_URL: http://unitssvc:48082
      REGION: privateRegion
  amountsvc: {image: 'amountsvc:local', expose: [48081]}
  unitssvc: {image: 'unitssvc:local', expose: [48082]}
"#,
    )
    .unwrap();
    // Reverse the lexical order of the matching dependencies. A planner that
    // simply zips the lists would put the stock assertion on the pricing fault.
    let get = |example: Value| {
        json!({"get":{"responses":{"200":{
            "content":{"application/json":{"example":example}}
        }}}})
    };
    let schema = json!({"openapi":"3.0.3","paths":{
        "/private-stock":get(json!({"in_stock":false})),
        "/private-unit-price":get(json!({"price_cents":7865321})),
        "/health":get(json!({"ok":true}))
    }});
    fs::write(tmp.path().join("openapi.json"), schema.to_string()).unwrap();
    tmp
}

fn advise(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .env("CHAOSYS_AI_MODEL", "luna-test")
        .env(
            "CHAOSYS_AI_URL",
            "https://planner.invalid/v1/chat/completions",
        )
        .args(["suite", "advise"])
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn offline_advice_pairs_business_examples_and_skips_reviewed_dependencies() {
    let tmp = fixture();
    let dir = tmp.path();
    let advice = advise(dir, &[]);
    assert_eq!(advice["source"], "local");
    let suggestions = advice["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 2);
    for (variable, path, pointer, expected) in [
        (
            "PRICING_URL",
            "/private-unit-price",
            "/price_cents",
            json!(7865321),
        ),
        ("STOCK_URL", "/private-stock", "/in_stock", json!(false)),
    ] {
        let row = suggestions
            .iter()
            .find(|s| s["variable"] == variable)
            .unwrap();
        assert_eq!(row["app"], "privateapp");
        assert_eq!(row["path"], path);
        let plan = &row["plan"];
        assert_eq!(plan["compose"]["variable"], variable);
        assert_eq!(plan["target"], format!("http://127.0.0.1:48080{path}"));
        let checks = plan["experiments"].as_array().unwrap();
        assert!(!checks.is_empty());
        for check in checks {
            assert_eq!(check["correlate"], true);
            assert_eq!(check["field"], pointer);
            assert_eq!(check["value"], expected);
        }
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);

    // JSON is valid YAML. Reuse the exact proposed plan as a reviewed input.
    let saved = suggestions[0]["plan"].to_string();
    fs::write(dir.join("chaosys.yaml"), &saved).unwrap();
    let remaining = advise(dir, &[]);
    assert_eq!(remaining["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(
        remaining["suggestions"][0]["variable"],
        suggestions[1]["variable"]
    );
    assert_eq!(fs::read_to_string(dir.join("chaosys.yaml")).unwrap(), saved);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}

#[test]
fn preview_uses_only_categories_and_keeps_project_details_local() {
    let tmp = fixture();
    let dir = tmp.path();
    let preview = advise(dir, &["--ai-preview"]);
    assert!(
        preview["destination"]
            .as_str()
            .unwrap()
            .contains("planner.invalid")
    );
    assert_eq!(preview["request"]["model"], "luna-test");
    let payload = preview["request"].to_string();
    assert!(payload.contains("pricing") && payload.contains("inventory"));
    for private in [
        "privateapp",
        "amountsvc",
        "unitssvc",
        "privateRegion",
        "PRICING_URL",
        "STOCK_URL",
        "private-stock",
        "private-unit-price",
        "7865321",
        "48081",
    ] {
        assert!(!payload.contains(private), "preview disclosed {private}");
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn absent_api_key_preserves_offline_suggestions() {
    let tmp = fixture();
    let dir = tmp.path();
    let fallback = advise(dir, &["--ai"]);
    assert_eq!(fallback["source"], "local");
    assert_eq!(fallback["suggestions"], advise(dir, &[])["suggestions"]);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn decline_keeps_local_review_and_saves_only_the_named_plan() {
    use std::{io::Write, process::Stdio};
    let tmp = fixture();
    let dir = tmp.path();
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .env("CHAOSYS_AI_MODEL", "test")
        .env(
            "CHAOSYS_AI_URL",
            "https://planner.invalid/v1/chat/completions",
        )
        .args(["suite", "advise", "--ai", "--review"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"p\nn\nreviewed\n\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stderr).unwrap();
    assert!(log.contains("Send one request?") && log.contains("messages"));
    assert_eq!(fs::read_dir(dir.join("chaosys.d")).unwrap().count(), 1);
    let plan = chaosys_core::plan::load(&dir.join("chaosys.d/reviewed.yaml")).unwrap();
    assert_eq!(plan.experiments.len(), 12);
    assert_eq!(advise(dir, &[])["suggestions"].as_array().unwrap().len(), 1);
    assert!(!dir.join(".chaosys").exists());
}

#[test]
fn missing_contract_never_creates_or_sends_an_invented_expectation() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::remove_file(dir.join("openapi.json")).unwrap();
    let preview = advise(dir, &["--ai-preview"]);
    assert_eq!(preview["without_suggestion"], 2);
    assert_eq!(preview["suggestions"], json!([]));
    assert!(preview.get("request").is_none());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn two_fields_on_the_same_route_support_distinct_invariants() {
    let tmp = fixture();
    let dir = tmp.path();
    let media = json!({"example":{"units":0,"price_cents":999}});
    let get = json!({"responses":{"200":{"content":{"application/json":media}}}});
    let spec = json!({"openapi":"3.0.3","paths":{"/cart":{"get":get}}});
    fs::write(dir.join("openapi.json"), spec.to_string()).unwrap();
    let advice = advise(dir, &[]);
    let rows = advice["suggestions"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        let check = &row["plan"]["experiments"][0];
        let (field, value) = match row["variable"].as_str().unwrap() {
            "STOCK_URL" => ("/units", 0),
            "PRICING_URL" => ("/price_cents", 999),
            _ => panic!("unexpected binding"),
        };
        assert_eq!(check["field"], field);
        assert_eq!(check["value"], value);
    }
}
