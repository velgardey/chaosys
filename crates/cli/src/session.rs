//! By default a command owns its own loopback simulator. Supplying a token
//! explicitly selects an already running agent and leaves its lifecycle alone.
use chaosys_agent::AgentClient;
use std::{env, process::Stdio, time::Duration};
use tokio::process::{Child, Command};

pub struct Session {
    pub client: AgentClient,
    child: Option<Child>,
    _dir: Option<tempfile::TempDir>,
}

impl Session {
    pub async fn open(private: bool) -> Result<Self, String> {
        if !private && env::var_os("CHAOSYS_TOKEN").is_some() {
            let client = AgentClient::connect().await.map_err(|e| {
                format!("External agent unavailable. Check CHAOSYS_TOKEN and chaosys agent. {e}")
            })?;
            return Ok(Self {
                client,
                child: None,
                _dir: None,
            });
        }
        Self::private(None).await
    }

    pub async fn private(upstream: Option<&str>) -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let token = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new(env::current_exe().map_err(|e| e.to_string())?);
        // Ctrl+C belongs to the controller until it finishes clearing the lease.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(crate::docker::CREATE_NEW_PROCESS_GROUP);
        command.arg("__private-agent").args(upstream);
        command.env_clear();
        // Winsock expands %SystemRoot% to load its network providers. Keep
        // the child environment private while allowing loopback on Windows.
        #[cfg(windows)]
        command
            .env(
                "SystemRoot",
                env::var_os("SystemRoot").ok_or("Windows SystemRoot is missing")?,
            )
            .env("TEMP", dir.path())
            .env("TMP", dir.path());
        let mut child = command
            .env("CHAOSYS_TOKEN", &token)
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                return Err(
                    "Could not start the private agent. Check loopback ports 47111 and 47112."
                        .into(),
                );
            }
            if let Ok(mut client) = AgentClient::with_token(token.clone()).await
                && client.capabilities().await.is_ok()
            {
                return Ok(Self {
                    client,
                    child: Some(child),
                    _dir: Some(dir),
                });
            }
        }
        Err("Private agent did not become ready".into())
    }

    pub async fn close(mut self) -> Result<(), String> {
        if let Some(mut child) = self.child.take() {
            child
                .kill()
                .await
                .map_err(|e| format!("Stopping private agent: {e}"))?;
        }
        Ok(())
    }
}
