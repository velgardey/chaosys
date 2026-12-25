//! Shared local Docker process management and teardown. Documents must come from trusted generators.
use std::{path::PathBuf, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

use crate::ui::{self, Spinner};

#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};
#[cfg(windows)]
use tokio::signal::windows::{CtrlBreak, CtrlC, ctrl_break, ctrl_c};
#[cfg(windows)]
pub(crate) const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;

// Never resolve Docker contexts or accept a daemon URI from the environment.
// Select once per project so that teardown targets the same endpoint.
pub(crate) fn local_host() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::home_dir() {
        let socket = home.join(".docker/run/docker.sock");
        if socket.is_absolute() && socket.exists() {
            return Ok(format!(
                "unix://{}",
                socket
                    .to_str()
                    .ok_or("Invalid Docker Desktop socket path")?
            ));
        }
    }
    match std::env::consts::OS {
        "linux" | "macos" => Ok("unix:///var/run/docker.sock".into()),
        "windows" => Ok("npipe:////./pipe/docker_engine".into()),
        _ => Err("Compose labs require Linux, macOS or Windows.".into()),
    }
}

// GUI launches may not inherit a shell PATH. Prefer the Desktop bundle
// and expose its plugins without reading the user's Docker configuration.
fn desktop_resources() -> Option<PathBuf> {
    #[cfg(windows)]
    let root = PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"Docker\Docker\resources");
    #[cfg(not(windows))]
    let root = PathBuf::from("/Applications/Docker.app/Contents/Resources");
    (cfg!(any(windows, target_os = "macos")) && root.is_absolute() && root.is_dir()).then_some(root)
}

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) struct Project {
    dir: tempfile::TempDir,
    name: String,
    host: String,
    executable: PathBuf,
}

impl Project {
    pub(crate) fn docker(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .env_clear()
            .env("COMPOSE_DISABLE_ENV_FILE", "1")
            .env("COMPOSE_ANSI", "never")
            .current_dir(self.dir.path())
            .args(["--host", &self.host, "--config"])
            .arg(self.dir.path())
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        #[cfg(windows)]
        {
            // Docker discovers system-wide plugins under Program Files.
            for key in ["SystemRoot", "ProgramFiles", "ProgramData"] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            command
                .env("TEMP", self.dir.path())
                .env("TMP", self.dir.path());
        }
        command
    }

    pub(crate) fn compose(&self) -> Command {
        let mut command = self.docker();
        command.args(["compose", "-p", &self.name, "-f", "compose.json"]);
        command
    }

    pub(crate) fn new(document: &Value, json: bool) -> Result<Self, String> {
        let host = local_host()?;
        let dir =
            tempfile::tempdir().map_err(|_| "Could not create the temporary Compose project.")?;
        let binary = if cfg!(windows) {
            "docker.exe"
        } else {
            "docker"
        };
        let mut executable = PathBuf::from(binary);
        if let Some(root) = desktop_resources() {
            let bundled = root.join("bin").join(binary);
            if bundled.is_file() {
                executable = bundled;
            }
            let config = serde_json::json!({"cliPluginsExtraDirs":[root.join("cli-plugins")]});
            std::fs::write(dir.path().join("config.json"), config.to_string())
                .map_err(|_| "Could not configure the Docker Desktop plugin directory.")?;
        }
        let document = serde_json::to_vec(document)
            .map_err(|_| "Could not serialize the Compose configuration.")?;
        std::fs::write(dir.path().join("compose.json"), document)
            .map_err(|_| "Could not write the temporary Compose configuration.")?;
        let project = Project {
            dir,
            host,
            executable,
            name: format!("chaosys-test-{}", uuid::Uuid::new_v4().simple()),
        };

        if !json {
            ui::step("Project", &project.name);
        }
        Ok(project)
    }

    async fn down(&self) -> Result<(), String> {
        check(
            None,
            self.compose()
                .args(["down", "--volumes", "--remove-orphans", "--timeout", "3"]),
            "Docker Compose could not clean up the isolated lab.",
        )
        .await
    }

    async fn verify_removed(&self) -> Result<(), String> {
        let filter = format!("label=com.docker.compose.project={}", self.name);
        for resource in ["container", "network", "volume"] {
            let mut list = self.docker();
            list.args([resource, "ls", "--quiet", "--filter", &filter]);
            if resource == "container" {
                list.arg("--all");
            }
            list.stdout(Stdio::piped()).stdin(Stdio::piped());
            let (ok, ids) = invoke(&mut list, None, Some(b""), COMMAND_TIMEOUT).await?;
            if !ok || !ids.is_empty() {
                return Err(format!(
                    "Could not confirm removal of project {resource} resources."
                ));
            }
        }
        Ok(())
    }

    pub(crate) async fn finish<T>(
        self,
        result: Result<T, String>,
        json: bool,
    ) -> Result<T, String> {
        let _cleanup = (!json).then(|| Spinner::start("Removing isolated Compose lab"));
        let mut cleanup = self.down().await;
        if result.is_err() || cleanup.is_err() {
            // Cancelling the Docker client cannot cancel all daemon-side work.
            // Sweep the same randomly named project again after a grace period.
            tokio::time::sleep(Duration::from_secs(2)).await;
            cleanup = self.down().await;
        }
        if cleanup.is_ok() {
            cleanup = self.verify_removed().await;
        }
        let cleanup = cleanup.map_err(|e| format!("{e} Inspect Docker project {}.", self.name));
        let result = result.map_err(|e| format!("{e} Project {}.", self.name));
        match (result, cleanup) {
            (Err(error), Err(cleanup_error)) => Err(format!("{error} {cleanup_error}")),
            (_, Err(error)) | (Err(error), _) => Err(error),
            (Ok(result), Ok(())) => Ok(result),
        }
    }
}

pub(crate) struct Signals {
    #[cfg(unix)]
    interrupt: Signal,
    #[cfg(unix)]
    terminate: Signal,
    #[cfg(windows)]
    interrupt: CtrlC,
    #[cfg(windows)]
    terminate: CtrlBreak,
}

impl Signals {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            #[cfg(windows)]
            interrupt: ctrl_c().map_err(|e| e.to_string())?,
            #[cfg(windows)]
            terminate: ctrl_break().map_err(|e| e.to_string())?,
            #[cfg(unix)]
            interrupt: signal(SignalKind::interrupt()).map_err(|e| e.to_string())?,
            #[cfg(unix)]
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
    // Spawn suspended and assign the process to a kill-on-close Windows
    // job before Docker can start a plugin. Only the controller handles Ctrl+C.
    #[cfg(windows)]
    let mut job = {
        use command_group::AsyncCommandGroup;
        command
            .group()
            .creation_flags(CREATE_NEW_PROCESS_GROUP)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Could not start Docker in a Windows job")?
    };
    #[cfg(windows)]
    let child = job.inner();
    #[cfg(unix)]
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
    #[cfg(windows)]
    if result.is_err() {
        let _ = timeout(Duration::from_secs(5), job.kill()).await;
    }
    #[cfg(unix)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_pins_local_endpoint_and_temporary_config() {
        let project = Project::new(&serde_json::json!({}), true).unwrap();
        let command = project.compose();
        let cmd = command.as_std();
        #[cfg(windows)]
        assert_eq!(project.host, "npipe:////./pipe/docker_engine");
        #[cfg(target_os = "linux")]
        assert_eq!(project.host, "unix:///var/run/docker.sock");
        #[cfg(target_os = "macos")]
        assert!(project.host.starts_with("unix:///"));
        let mut args = cmd.get_args();
        assert_eq!(args.next().unwrap(), "--host");
        assert_eq!(args.next().unwrap(), project.host.as_str());
        assert_eq!(args.next().unwrap(), "--config");
        assert_eq!(args.next().unwrap(), project.dir.path());
        assert_eq!(cmd.get_current_dir(), Some(project.dir.path()));
        assert_eq!(args.next().unwrap(), "compose");
        assert_eq!(args.next().unwrap(), "-p");
        assert_eq!(args.next().unwrap(), project.name.as_str());
        assert!(
            cmd.get_envs()
                .all(|(key, _)| !key.to_string_lossy().starts_with("DOCKER_"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn late_container_requires_a_second_sweep_and_cleanup_is_checked() {
        use std::os::unix::fs::PermissionsExt;
        let mut project = Project::new(&serde_json::json!({}), true).unwrap();
        let log = tempfile::tempdir().unwrap();
        let docker = log.path().join("docker");
        // Simulate a daemon that exposes an unstarted container after the first down.
        std::fs::write(
            &docker,
            r#"#!/bin/sh
echo "$*" >> "$0.log"
case "$*" in
    *" down "*) if test -e first; then touch second; else touch first; fi ;;
    *" container ls "*) if ! test -e second; then echo late; fi ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o700)).unwrap();
        project.executable = docker.clone();
        let name = project.name.clone();
        assert!(project.verify_removed().await.is_err());
        let error = project
            .finish::<()>(Err("interrupted".into()), true)
            .await
            .unwrap_err();
        assert_eq!(error, format!("interrupted Project {name}."));
        let calls = std::fs::read_to_string(docker.with_extension("log")).unwrap();
        assert_eq!(calls.matches(" down ").count(), 2);
        for kind in ["container", "network", "volume"] {
            assert!(calls.contains(&format!(
                "{kind} ls --quiet --filter label=com.docker.compose.project={name}"
            )));
        }
    }

    #[tokio::test]
    async fn stalled_child_is_stopped_on_timeout() {
        if std::env::var_os("CHAOSYS_TEST_STALL").is_some() {
            std::thread::sleep(Duration::from_secs(15));
            return;
        }
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "docker::tests::stalled_child_is_stopped_on_timeout",
        ])
        .env("CHAOSYS_TEST_STALL", "1")
        .stdout(Stdio::null())
        .kill_on_drop(true);
        assert_eq!(
            invoke(&mut cmd, None, None, Duration::from_millis(100))
                .await
                .unwrap_err(),
            "Docker command timed out."
        );
    }
}
