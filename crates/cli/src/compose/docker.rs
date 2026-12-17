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
        for (name, service) in services {
            let image = service["image"]
                .as_str()
                .ok_or("Compose lab is missing a generated image reference.")?;
            let message = format!(
                "Missing local image for {name}. Build it first and check the local Docker socket."
            );
            check(
                Some(signals),
                self.docker().args(["image", "inspect", "--", image]),
                &message,
            )
            .await?;
        }

        let startup = (!json).then(|| Spinner::start("Starting isolated Compose lab"));
        check(
            Some(signals),
            self.compose()
                .args(["up", "-d", "--pull", "never", "--no-build"])
                .args(services.keys().filter(|name| *name != "chaosys-cli")),
            "Docker Compose could not start the lab.",
        )
        .await?;
        drop(startup);

        let _worker = (!json).then(|| Spinner::start("Running Compose lab"));
        self.worker(signals, &prepared.upstream, input).await
    }

    async fn worker(
        &self,
        signals: &mut Signals,
        upstream: &str,
        input: &[u8],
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
                "--json",
            ])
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
    let result = project.run(&mut signals, prepared, &input, json).await;
    project.finish(result, json).await
}
