use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn command(dir: &Path, token: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chaosys"));
    command.current_dir(dir).env_remove("CHAOSYS_TOKEN");
    if let Some(token) = token {
        command.env("CHAOSYS_TOKEN", token);
    }
    command
}

fn invoke(dir: &Path, args: &[&str], token: Option<&str>) -> (i32, Value) {
    let output = command(dir, token)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let json = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{args:?}: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), json)
}

fn run(dir: &Path, args: &[&str], code: i32) -> Value {
    let (actual, json) = invoke(dir, args, None);
    assert_eq!(actual, code, "{args:?}: {json}");
    json
}

fn save_plan(dir: &Path, plan: &Value) {
    // JSON is valid YAML.
    fs::write(dir.join("chaosys.yaml"), serde_json::to_vec(plan).unwrap()).unwrap();
}

fn static_api(requests: usize) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = format!("http://{}/", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for _ in 0..requests {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "expected another request");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            let body = r#"{"ok":true}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).unwrap();
        }
    });
    (target, server)
}

struct ExternalAgent(Child);

impl Drop for ExternalAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The simulator and agent control ports are fixed, so all commands share one test.
#[test]
fn project_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let initialized = run(dir, &["init"], 0);
    let original = fs::read(dir.join("chaosys.yaml")).unwrap();
    assert_eq!(run(dir, &["init"], 2)["verdict"], "ERROR");
    assert_eq!(fs::read(dir.join("chaosys.yaml")).unwrap(), original);
    let plan = run(dir, &["plan"], 0);
    assert_eq!(plan, initialized["plan"]);
    assert_eq!(run(dir, &["doctor"], 0)["ready"], true);

    let report = run(dir, &["run", "http-503"], 0);
    assert_eq!(report["planned"], 1);
    assert_eq!(report["results"].as_array().unwrap().len(), 1);
    let row = &report["results"][0];
    assert_eq!(row["id"], "http-503");
    assert_eq!(row["verdict"], "PASS");
    assert_eq!(row["baseline"][0]["status"], 200);
    assert_eq!(row["during"][0]["status"], 503);
    assert_eq!(row["recovery"][0]["status"], 200);
    assert_eq!(row["hits"], 1);
    assert_eq!(row["cleared"], true);
    assert_eq!(run(dir, &["inspect", "http-503"], 0), report);
    let saved: Value =
        serde_json::from_slice(&fs::read(dir.join(".chaosys-last.json")).unwrap()).unwrap();
    assert_eq!(saved, report);

    let mut edited = plan.clone();
    edited["experiments"][0]["during"] = 200.into();
    save_plan(dir, &edited);
    let failed = run(dir, &["run", "http-429"], 1);
    let row = &failed["results"][0];
    assert_eq!(row["verdict"], "FAIL");
    assert_eq!(row["during"][0]["status"], 429);
    assert_eq!(row["cleared"], true);

    let (target, fixture) = static_api(4);
    edited["target"] = target.into();
    save_plan(dir, &edited);
    let missed = run(dir, &["run", "http-429"], 2);
    let row = &missed["results"][0];
    assert_eq!(row["verdict"], "INCONCLUSIVE");
    assert_eq!(row["hits"], 0);
    assert_eq!(row["recovery"][0]["status"], 200);
    assert_eq!(row["cleared"], true);

    edited["experiments"][0]["field"] = "/ok".into();
    edited["experiments"][0]["value"] = false.into();
    save_plan(dir, &edited);
    let mismatch = run(dir, &["run", "http-429"], 2);
    let row = &mismatch["results"][0];
    assert_eq!(row["verdict"], "INCONCLUSIVE");
    assert_eq!(row["baseline"][0]["status"], 200);
    assert_eq!(row["baseline"][0]["assertion"], false);
    assert_eq!(row["during"], serde_json::json!([]));
    assert!(row["cleared"].is_null());
    fixture.join().unwrap();

    save_plan(dir, &plan);
    let token = "external-test-token";
    let mut agent = ExternalAgent(
        command(dir, Some(token))
            .args(["agent", "--json"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (code, json) = invoke(dir, &["doctor"], Some(token));
        if code == 0 {
            assert_eq!(json["ready"], true);
            break;
        }
        assert!(
            agent.0.try_wait().unwrap().is_none(),
            "external agent exited"
        );
        assert!(
            Instant::now() < deadline,
            "external agent did not start: {json}"
        );
        thread::sleep(Duration::from_millis(40));
    }
    let (code, rejected) = invoke(dir, &["doctor"], Some("incorrect-test-token"));
    assert_eq!(code, 2);
    assert_eq!(rejected["verdict"], "ERROR");
    assert!(
        rejected["error"]
            .as_str()
            .unwrap()
            .contains("invalid agent token")
    );
    assert!(agent.0.try_wait().unwrap().is_none());
}
