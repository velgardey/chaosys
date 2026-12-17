//! Shared local Docker process management and teardown. Documents must come from trusted generators.
use std::{process::Stdio, time::Duration};

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    signal::unix::{Signal, SignalKind, signal},
    time::timeout,
};

use crate::ui::{self, Spinner};

const LOCAL_SOCKET: &str = "unix:///var/run/docker.sock";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) struct Project {
    dir: tempfile::TempDir,
    name: String,
}

impl Project {
    pub(crate) fn docker(&self) -> Command {
        let mut command = Command::new("docker");
        command
            .env_clear()
            .env("COMPOSE_DISABLE_ENV_FILE", "1")
            .env("COMPOSE_ANSI", "never")
            .current_dir(self.dir.path())
            .args(["--host", LOCAL_SOCKET, "--config"])
            .arg(self.dir.path())
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        command
    }

    pub(crate) fn compose(&self) -> Command {
        let mut command = self.docker();
        command.args(["compose", "-p", &self.name, "-f", "compose.json"]);
        command
    }

    pub(crate) fn new(document: &Value, json: bool) -> Result<Self, String> {
        if !cfg!(target_os = "linux") {
            return Err("Compose labs require Linux and a local Docker socket.".into());
        }
        let dir =
            tempfile::tempdir().map_err(|_| "Could not create the temporary Compose project.")?;
        let document = serde_json::to_vec(document)
            .map_err(|_| "Could not serialize the Compose configuration.")?;
        std::fs::write(dir.path().join("compose.json"), document)
            .map_err(|_| "Could not write the temporary Compose configuration.")?;
        let project = Project {
            dir,
            name: format!("chaosys-test-{}", uuid::Uuid::new_v4().simple()),
        };

        if !json {
            ui::step("Project", &project.name);
        }
        Ok(project)
    }

    pub(crate) async fn finish<T>(
        self,
        result: Result<T, String>,
        json: bool,
    ) -> Result<T, String> {
        let project = self;
        let _cleanup = (!json).then(|| Spinner::start("Removing isolated Compose lab"));
        let cleanup = check(
            None,
            project
                .compose()
                .args(["down", "--volumes", "--remove-orphans", "--timeout", "3"]),
            "Docker Compose could not clean up the isolated lab.",
        )
        .await;
        let cleanup = cleanup.map_err(|e| format!("{e} Inspect Docker project {}.", project.name));
        match (result, cleanup) {
            (Err(error), Err(cleanup_error)) => Err(format!("{error} {cleanup_error}")),
            (_, Err(error)) | (Err(error), _) => Err(error),
            (Ok(result), Ok(())) => Ok(result),
        }
    }
}

pub(crate) struct Signals {
    interrupt: Signal,
    terminate: Signal,
}

impl Signals {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt()).map_err(|e| e.to_string())?,
            terminate: signal(SignalKind::terminate()).map_err(|e| e.to_string())?,
        })
    }

    async fn cancelled(&mut self) {
        tokio::select! {
            _=self.interrupt.recv()=>{},
            _=self.terminate.recv()=>{},
        }
    }
}

// Docker delegates Compose to a plugin. Keep the entire command in its own
// process group and stop it before teardown, including on a stalled pipe.
pub(crate) async fn invoke(
    command: &mut Command,
    signals: Option<&mut Signals>,
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<(bool, Vec<u8>), String> {
    let mut child = command
        .process_group(0)
        .spawn()
        .map_err(|_| "Could not start Docker")?;
    let cancelled = async {
        match signals {
            Some(signals) => signals.cancelled().await,
            None => std::future::pending().await,
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancelled => Err("Compose lab interrupted.".into()),
        _ = tokio::time::sleep(limit) => Err("Docker command timed out.".into()),
        result = async {
            let mut output = Vec::new();
            if let Some(input) = input {
                let mut stdin = child.stdin.take().ok_or("Worker stdin unavailable")?;
                let mut stdout = child.stdout.take().ok_or("Worker stdout unavailable")?.take(OUTPUT_LIMIT+1);
                let (written, read) = tokio::join!(async move {stdin.write_all(input).await}, stdout.read_to_end(&mut output));
                written.map_err(|_|"Could not send the worker plan")?;
                read.map_err(|_|"Could not read worker output")?;
                if output.len() as u64 > OUTPUT_LIMIT { return Err("Worker output exceeds 4 MiB".into()); }
            }
            let status=child.wait().await.map_err(|_|"Could not wait for Docker")?;
            Ok((status.success(),output))
        } => result,
    };
    if result.is_err()
        && let Some(pid) = child
            .id()
            .and_then(|raw| rustix::process::Pid::from_raw(raw as i32))
    {
        use rustix::process::{Signal, kill_process_group};
        let _ = kill_process_group(pid, Signal::KILL);
        let _ = timeout(Duration::from_secs(5), child.kill()).await;
    }
    result
}

pub(crate) async fn check(
    signals: Option<&mut Signals>,
    command: &mut Command,
    failure: &str,
) -> Result<(), String> {
    let (ok, _) = invoke(command, signals, None, COMMAND_TIMEOUT).await?;
    if ok { Ok(()) } else { Err(failure.into()) }
}
