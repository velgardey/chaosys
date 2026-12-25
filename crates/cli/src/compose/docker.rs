use crate::docker::{Project, Signals, check, invoke};
use crate::ui::{self, Spinner};
use chaosys_core::{compose::Prepared, plan::Plan};
use serde_json::Value;
use std::{process::Stdio, time::Duration};
const WORKER_TIMEOUT: Duration = Duration::from_secs(300);

impl Project {
    async fn run(
        &self,
        signals: &mut Signals,
        prepared: &Prepared,
        input: &[u8],
        writes: bool,
        json: bool,
    ) -> Result<Value, String> {
        if !json {
            ui::step("Checking Docker Compose", "Local images only");
        }
        check(
            Some(signals),
            self.compose().args(["config", "--quiet"]),
            "Docker Compose could not validate the lab configuration.",
        )
        .await?;

        let services = prepared.document["services"]
            .as_object()
            .ok_or("Compose lab has no generated services.")?;
        crate::bootstrap::ensure_images(self, signals, services, json).await?;

        let startup = (!json).then(|| Spinner::start("Starting isolated Compose lab"));
        // Creating containers from large images can outlive a short CLI check,
        // especially with Docker's copy-based vfs driver.
        let (started, _) = invoke(
            self.compose()
                .args(["up", "-d", "--pull", "never", "--no-build"])
                .args(services.keys().filter(|name| *name != "chaosys-cli")),
            Some(signals),
            None,
            Duration::from_secs(120),
        )
        .await?;
        if !started {
            return Err("Docker Compose could not start the lab.".into());
        }
        drop(startup);

        let _worker = (!json).then(|| Spinner::start("Running Compose lab"));
        self.worker(signals, &prepared.upstream, input, writes)
            .await
    }

    async fn worker(
        &self,
        signals: &mut Signals,
        upstream: &str,
        input: &[u8],
        writes: bool,
    ) -> Result<Value, String> {
        let mut command = self.compose();
        command
            .args([
                "run",
                "--rm",
                "-T",
                "--no-deps",
                "--pull",
                "never",
                "chaosys-cli",
                "__compose-worker-v1",
                upstream,
            ])
            .args(writes.then_some("--allow-writes"))
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let (ok, output) = invoke(&mut command, Some(signals), Some(input), WORKER_TIMEOUT).await?;
        let result = serde_json::from_slice::<Value>(&output).ok();
        if ok {
            result.ok_or_else(|| "Compose worker returned an invalid result.".into())
        } else {
            Err(result
                .as_ref()
                .and_then(|v| v["error"].as_str())
                .unwrap_or("Compose worker failed. Build the matching chaosys-cli:local image.")
                .to_owned())
        }
    }
}

pub async fn execute(
    prepared: &Prepared,
    plan: &Plan,
    doctor: bool,
    json: bool,
) -> Result<Value, String> {
    let input = serde_json::to_vec(&(doctor, plan))
        .map_err(|_| "Could not serialize the Compose worker plan.")?;
    let project = Project::new(&prepared.document, json)?;
    let mut signals = Signals::new()?;
    let writes = plan.experiments.iter().any(|e| e.write.is_some());
    let result = project
        .run(&mut signals, prepared, &input, writes, json)
        .await;
    project.finish(result, json).await
}
