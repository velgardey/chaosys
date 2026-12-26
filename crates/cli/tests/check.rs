use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

async fn catalog(dir: &Path, fallback: &str) -> Child {
    let mut child = Command::new("node")
        .arg("app.ts")
        .current_dir(dir)
        .env("FALLBACK", fallback)
        .kill_on_drop(true)
        .spawn()
        .expect("Node 24 is required for the catalog fixture");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            assert!(child.try_wait().unwrap().is_none(), "catalog exited");
            if client
                .get("http://127.0.0.1:48080/health")
                .send()
                .await
                .is_ok_and(|r| r.status() == 200)
            {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("catalog did not start");
    child
}

async fn run(dir: &Path, command: &str, code: i32) -> Value {
    let output = timeout(
        Duration::from_secs(15),
        Command::new(env!("CARGO_BIN_EXE_chaosys"))
            .args(command.split_ascii_whitespace())
            .arg("--json")
            .current_dir(dir)
            .env_remove("CHAOSYS_TOKEN")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("CLI timed out")
    .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| panic!("{err}: {output:?}"))
}

async fn check(dir: &Path, code: i32) -> Value {
    let data = run(dir, "check", code).await;
    let verdict = ["PASS", "FAIL", "INCONCLUSIVE"][code as usize];
    assert_eq!(data["verdict"], verdict, "{data}");
    let runs = dir.join(".chaosys/runs");
    let id = fs::read_to_string(runs.join("latest")).unwrap();
    assert_eq!(data["run_id"], id);
    let report = runs.join(&id);
    let saved: Value =
        serde_json::from_slice(&fs::read(report.join("report.json")).unwrap()).unwrap();
    assert_eq!(saved, data);
    let html = fs::read_to_string(report.join("report.html")).unwrap();
    for expected in [&id, verdict, "Lease cleared"] {
        assert!(html.contains(expected), "missing {expected}");
    }
    for key in ["gaps", "uncovered_routes", "imports"] {
        for item in data[key].as_array().unwrap() {
            assert!(
                html.contains(
                    item.as_str()
                        .unwrap_or_else(|| item["name"].as_str().unwrap())
                )
            );
        }
    }
    assert!(!html.contains("127.0.0.1") && !html.contains("private-case"));
    data
}

fn verify_catalog(data: &Value, fallback: bool) {
    assert_eq!(data["scope"], "application");
    assert_eq!(data["results"].as_array().unwrap().len(), 1);
    let row = &data["results"][0];
    assert_eq!(row["path"], "/catalog");
    assert_eq!(row["verdict"], if fallback { "PASS" } else { "FAIL" });
    assert_eq!(row["correlated"], true);
    assert_eq!(row["cleared"], true);
    assert_eq!(row["hits"], 2);
    for phase in ["baseline", "during", "recovery"] {
        let samples = row[phase].as_array().unwrap();
        assert_eq!(samples.len(), 2);
        for sample in samples {
            assert_eq!(sample["status"], 200);
            assert_eq!(sample["assertion"], phase != "during" || fallback);
            assert_eq!(sample.get("error"), Some(&Value::Null));
            assert!(sample["elapsed_ms"].is_u64());
        }
    }
}

// The catalog and simulator bind fixed loopback ports, so run all cases serially.
#[tokio::test(flavor = "current_thread")]
async fn readiness_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for file in ["app.ts", "compose.yaml"] {
        fs::copy(
            Path::new("../../examples/catalog").join(file),
            dir.join(file),
        )
        .unwrap();
    }
    let spec = dir.join("openapi.yaml");
    let routes = "openapi: 3.0.3\npaths:\n  /catalog: {get: {}}\n";
    fs::write(&spec, routes).unwrap();
    let inventory = run(dir, "discover", 0).await;
    assert_eq!(inventory["routes"], json!(["/catalog"]));
    assert!(
        inventory["services"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "cli" && s["dependencies"] == json!(["catalog"]))
    );

    let plan = dir.join("chaosys.yaml");
    fs::write(&plan, r#"version: 1
target: http://127.0.0.1:48080/unused
experiments:
  - {id: pricing, path: /catalog, fault: http-503, baseline: 200, during: 200, requests: 2, correlate: true, field: /price_cents, value: 10000}
readiness:
  require_all_gets: true
  required_paths: [/catalog]
  required_faults: [http-503]
  evidence:
    - {name: suite.xml, format: junit, max_age_minutes: 10}
    - {name: load.json, format: k6, max_age_minutes: 10}
"#).unwrap();
    let mut app = catalog(dir, "on").await;
    assert_eq!(
        run(dir, "doctor", 0).await["target"],
        "http://127.0.0.1:48080/catalog"
    );
    let suite = dir.join("suite.xml");
    let junit = "<testsuite><testcase name='private-case'/></testsuite>";
    fs::write(&suite, junit).unwrap();
    fs::File::options()
        .write(true)
        .open(&suite)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    let pin = dir.join(".chaosys/baseline.json");
    assert_eq!(run(dir, "regress", 2).await["verdict"], "ERROR");
    assert_eq!(run(dir, "regress --record", 2).await["recorded"], false);
    assert!(!pin.exists());
    let incomplete = check(dir, 2).await;
    assert_eq!(incomplete["imports"], json!([]));
    assert_eq!(
        incomplete["gaps"],
        json!([
            "suite.xml: stale evidence or invalid timestamp",
            "load.json: missing evidence"
        ])
    );

    fs::write(&suite, junit).unwrap();
    fs::write(
        dir.join("load.json"),
        r#"{"metrics":{"latency":{"thresholds":{"p(95)<50":{"ok":true}}}}}"#,
    )
    .unwrap();
    let pass = check(dir, 0).await;
    verify_catalog(&pass, true);
    assert_eq!(pass["gaps"], json!([]));
    assert_eq!(pass["imports"].as_array().unwrap().len(), 2);
    for (record, format) in pass["imports"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["junit", "k6"])
    {
        assert_eq!(record["format"], format);
        assert_eq!(record["passed"], 1);
        assert_eq!(record["failed"], 0);
        assert_eq!(record["skipped"], 0);
        assert_eq!(record["sha256"].as_str().unwrap().len(), 64);
    }
    let baseline = run(dir, "regress --record", 0).await;
    assert_eq!(baseline["recorded"], true);
    let id = baseline["baseline_run_id"].as_str().unwrap();
    assert_eq!(baseline["report"]["run_id"], id);
    let pinned = fs::read(&pin).unwrap();
    assert_eq!(run(dir, "regress --record", 2).await["verdict"], "ERROR");
    let repeat = run(dir, "regress", 0).await;
    assert_eq!(repeat["baseline_run_id"], id);
    assert_ne!(repeat["report"]["run_id"], id);
    assert_eq!(repeat["changes"], json!([]));
    fs::write(
        &suite,
        "<testsuite><testcase name='a'/><testcase name='b'/></testsuite>",
    )
    .unwrap();
    let drift = run(dir, "regress", 2).await;
    assert_eq!(drift["report"]["verdict"], "INCONCLUSIVE");
    assert_eq!(run(dir, "report", 2).await, drift["report"]);
    assert_eq!(drift["verdict"], "INCONCLUSIVE");
    assert!(
        drift["coverage_changes"][0]
            .as_str()
            .unwrap()
            .contains("suite.xml")
    );
    // A healthy application cannot compensate for failed or skipped external tests.
    for (outcome, code) in [("failure", 1), ("skipped", 2)] {
        fs::write(
            &suite,
            format!("<testsuite><testcase name='private-case'><{outcome}/></testcase></testsuite>"),
        )
        .unwrap();
        let report = check(dir, code).await;
        verify_catalog(&report, true);
        let key = if code == 1 { "failures" } else { "gaps" };
        assert!(report[key][0].as_str().unwrap().contains("suite.xml"));
    }
    #[cfg(unix)]
    {
        let original = dir.join("original.xml");
        fs::rename(&suite, &original).unwrap();
        fs::write(&original, junit).unwrap();
        std::os::unix::fs::symlink(&original, &suite).unwrap();
        let linked = check(dir, 2).await;
        assert!(linked["gaps"][0].as_str().unwrap().contains("regular file"));
        fs::remove_file(&suite).unwrap();
    }
    fs::write(&suite, junit).unwrap();
    fs::write(&spec, format!("{routes}  /health: {{get: {{}}}}\n")).unwrap();
    assert_eq!(
        run(dir, "regress", 2).await["coverage_changes"][0],
        "Discovered GET routes changed"
    );
    let uncovered = check(dir, 2).await;
    assert_eq!(uncovered["uncovered_routes"], json!(["/health"]));
    fs::write(
        &spec,
        format!("{routes}  /other: {{$ref: './unresolved.yaml'}}\n"),
    )
    .unwrap();
    assert_eq!(
        run(dir, "regress", 2).await["coverage_changes"][0],
        "OpenAPI route discovery completeness changed"
    );
    let partial = check(dir, 2).await;
    assert_eq!(partial["uncovered_routes"], json!([]));
    assert_eq!(
        partial["gaps"],
        json!(["OpenAPI route discovery incomplete"])
    );
    app.kill().await.unwrap();

    fs::write(spec, routes).unwrap();
    let mut app = catalog(dir, "off").await;
    let fail = check(dir, 1).await;
    verify_catalog(&fail, false);
    assert_eq!(run(dir, "report", 1).await, fail);
    let previous = pass["run_id"].as_str().unwrap();
    assert_eq!(run(dir, &format!("report {previous}"), 0).await, pass);
    let delta = run(dir, &format!("compare {previous}"), 0).await;
    assert_eq!(
        delta["changes"],
        json!([{"id":"pricing","before":"PASS","after":"FAIL"}])
    );
    assert_eq!(delta["to"], fail["run_id"]);
    let regression = run(dir, "regress", 1).await;
    assert_eq!(regression["changes"], delta["changes"]);
    assert_eq!(regression["baseline_run_id"], id);
    assert_eq!(fs::read(pin).unwrap(), pinned);
    app.kill().await.unwrap();

    fs::write(plan, "version: 1\ntarget: http://127.0.0.1:47112/\nexperiments:\n  - {id: control, fault: http-503, baseline: 200, during: 503, requests: 1}\n").unwrap();
    assert!(
        run(dir, "regress", 2).await["error"]
            .as_str()
            .unwrap()
            .contains("Plan changed")
    );
    let mut edited = baseline["report"].clone();
    edited["routes"] = json!([]);
    fs::write(
        dir.join(".chaosys/runs").join(id).join("report.json"),
        edited.to_string(),
    )
    .unwrap();
    assert!(
        run(dir, "regress", 2).await["error"]
            .as_str()
            .unwrap()
            .contains("unchanged")
    );
    let control = check(dir, 2).await;
    let changed = run(dir, &format!("compare {previous}"), 2).await;
    assert_eq!(changed["verdict"], "ERROR");
    assert!(changed["error"].as_str().unwrap().contains("Plan changed"));

    // Corrupt archives must never be accepted as a passing check.
    let archived = dir.join(".chaosys/runs").join(previous).join("report.json");
    let mut invalid_deadline = pass["results"][0].clone();
    invalid_deadline["max_ms"] = json!(2001);
    for (path, value) in [
        ("/results/0", invalid_deadline),
        ("/results", json!([])),
        ("/gaps", json!(["missing evidence"])),
        ("/imports/0/failed", json!(1)),
        ("/results/0/id", json!("")),
        ("/results/0/fault", json!("unknown")),
        ("/results/0/path", json!("//host")),
        ("/results/0/during/0/status", json!(999)),
        ("/results/0/during/1/status", json!(201)),
        ("/results/0/recovery/0/status", json!(503)),
    ] {
        let mut broken = pass.clone();
        *broken.pointer_mut(path).unwrap() = value;
        fs::write(&archived, serde_json::to_vec(&broken).unwrap()).unwrap();
        assert_eq!(
            run(dir, &format!("report {previous}"), 2).await["verdict"],
            "ERROR"
        );
    }
    assert_eq!(control["scope"], "simulator");
    assert_eq!(control["results"][0]["verdict"], "PASS");
    assert!(
        control["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|gap| gap.as_str().unwrap().contains("Simulator"))
    );
}
