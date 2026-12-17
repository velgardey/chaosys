use std::{
    io::Write,
    process::{Command, Stdio},
};

fn cli(args: &[&str], input: &str, code: i32) -> (String, String) {
    run_in(args, input, code, tempfile::tempdir().unwrap().path())
}

fn run_in(args: &[&str], input: &str, code: i32, dir: &std::path::Path) -> (String, String) {
    let before = dir.read_dir().unwrap().count();
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("CHAOSYS_AI_MODEL", "offline-test")
        .env("APPDATA", dir)
        .env("COLUMNS", "36")
        .env("NO_COLOR", "1")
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
        .write_all(input.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    assert_eq!(dir.read_dir().unwrap().count(), before);
    let out = String::from_utf8(result.stdout).unwrap();
    let err = String::from_utf8(result.stderr).unwrap();
    assert!(!out.contains('\x1b') && !err.contains('\x1b'));
    (out, err)
}

#[test]
fn home_has_no_default_action() {
    for input in ["", "\n", "0\n", "q\n"] {
        let (out, err) = cli(&["home"], input, 0);
        assert!(out.is_empty() && err.contains("Choose [0]"));
    }
    let (out, err) = cli(&["home", "--json"], "", 2);
    assert!(err.is_empty());
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["verdict"],
        "ERROR"
    );
}

#[test]
fn fault_search_and_demos_are_offline() {
    let (_, err) = cli(&["home"], "99\n8\nRETRY\n", 0);
    assert!(err.contains("Try again") && err.contains("http-429"));
    assert!(!err.contains("http-503"));
    let (out, _) = cli(&["faults", "Postgres", "--json"], "", 0);
    let matches: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(matches["faults"], serde_json::json!([]));
    assert_eq!(matches["docker_controls"][0]["id"], "postgres-lock");
    let (out, _) = cli(&["home"], "9\n", 0);
    assert!(out.contains("demo outage") && out.contains("demo postgres"));
}

#[test]
fn narrow_help_preserves_commands() {
    let (out, _) = cli(&["--help"], "", 0);
    assert!(out.contains("chaosys home") && out.contains("setup --ai-preview"));
    for line in out.lines() {
        assert!(line.chars().count() <= 36, "{line}");
    }
}

#[test]
fn declining_ai_continues_with_offline_setup() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("compose.yaml"),
        r#"
services:
  api:
    image: api:local
    expose: [8080]
    environment:
      STOCK_URL: http://stock:9000
  stock:
    image: stock:local
"#,
    )
    .unwrap();
    let (_, err) = run_in(&["home"], "12\nn\n\n\n\n\n\nn\n", 0, tmp.path());
    assert!(
        err.contains("Send this request") && err.contains("Offline"),
        "{err}"
    );
    assert!(!err.contains("AI unavailable") && !err.contains("AI suggestion"));
}

#[cfg(unix)]
#[test]
fn help_handles_a_closed_pager() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_chaosys"))
        .arg("help")
        .stdout(writer)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
}
