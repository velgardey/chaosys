//! A bounded GET workload. Raw response bodies never enter reports.
use chaosys_core::plan::Experiment;
use chaosys_core::verification::{Sample, StepSample};
use reqwest::Client;
use serde_json::Value;
use std::time::{Duration, Instant};

pub fn client() -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())
}

async fn sample(
    client: &Client,
    target: &str,
    assertion: Option<(&str, &Value)>,
    trace: Option<&String>,
) -> Sample {
    let start = Instant::now();
    let mut sample = Sample {
        steps: vec![],
        status: None,
        elapsed_ms: 0,
        assertion: None,
        error: None,
    };
    let result = async {
        let mut request = client.get(target);
        if let Some(trace) = trace {
            request = request.header(chaosys_agent::TRACE_HEADER, trace);
        }
        let mut response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                "deadline exceeded"
            } else {
                "request failed"
            }
        })?;
        sample.status = Some(response.status().as_u16());
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "incomplete response")? {
            if bytes.len() + chunk.len() > 256 * 1024 {
                return Err("response exceeds 256 KiB");
            }
            bytes.extend_from_slice(&chunk);
        }
        if let Some((pointer, expected)) = assertion {
            let body: Value = serde_json::from_slice(&bytes).map_err(|_| "expected JSON")?;
            sample.assertion = Some(body.pointer(pointer) == Some(expected));
        }
        Ok(())
    }
    .await;
    sample.elapsed_ms = start.elapsed().as_millis() as u64;
    sample.error = result.err().map(String::from);
    sample
}

pub async fn measure(client: &Client, target: &str, experiment: &Experiment) -> Vec<Sample> {
    measure_with_traces(client, target, experiment, &[]).await
}

pub async fn measure_with_traces(
    client: &Client,
    target: &str,
    experiment: &Experiment,
    traces: &[String],
) -> Vec<Sample> {
    let mut samples = Vec::new();
    for i in 0..experiment.requests {
        // Prefix calls must never satisfy correlation for the final request.
        let mut steps = Vec::new();
        for (index, step) in experiment.steps.iter().enumerate() {
            let url = chaosys_core::plan::target_with_path(target, &step.path);
            let observed = sample(client, &url, Some((&step.field, &step.value)), None).await;
            steps.push(StepSample {
                index: index + 1,
                expected_status: step.status,
                max_ms: experiment.max_ms,
                status: observed.status,
                elapsed_ms: observed.elapsed_ms,
                assertion: observed.assertion,
                error: observed.error,
            });
        }
        let assertion = experiment.field.as_deref().zip(experiment.value.as_ref());
        let mut observed = sample(client, target, assertion, traces.get(i as usize)).await;
        observed.steps = steps;
        samples.push(observed);
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;
    use chaosys_core::plan::{Step, simulator};
    use chaosys_core::verification::{ResultRow, Verdict, matches};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test(flavor = "current_thread")]
    async fn workflow_preserves_order_trace_scope_and_business_evidence() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = format!("http://{}/checkout", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for phase in 0..3 {
                for path in ["/cart", "/price", "/checkout"] {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        request.push(socket.read_u8().await.unwrap());
                    }
                    let text = String::from_utf8(request).unwrap().to_lowercase();
                    assert!(text.starts_with(&format!("get {path} ")));
                    assert_eq!(
                        text.contains(chaosys_agent::TRACE_HEADER),
                        path == "/checkout"
                    );
                    let body = if phase == 1 && path == "/price" {
                        r#"{"ok":false,"private":"redacted"}"#
                    } else {
                        r#"{"ok":true}"#
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            }
        });
        let mut e = simulator().experiments.remove(0);
        e.correlate = true;
        e.during = 200;
        e.field = Some("/ok".into());
        e.value = Some(true.into());
        e.steps = ["/cart", "/price"]
            .map(|path| Step {
                path: path.into(),
                status: 200,
                field: "/ok".into(),
                value: true.into(),
            })
            .into();
        let client = client().unwrap();
        let traces = ["trace".to_string()];
        let phase = || measure_with_traces(&client, &target, &e, &traces);
        let mut row = ResultRow {
            id: e.id.clone(),
            fault: e.fault.clone(),
            verdict: Verdict::Error,
            reason: String::new(),
            baseline: phase().await,
            during: phase().await,
            recovery: phase().await,
            hits: 1,
            cleared: Some(true),
        };
        server.await.unwrap();
        assert!(matches(&row.baseline, &e, 200));
        assert_eq!(row.during[0].steps[1].assertion, Some(false));
        assert!(!serde_json::to_string(&row).unwrap().contains("redacted"));
        row.evaluate(&e);
        assert_eq!(row.verdict, Verdict::Fail);
        row.during[0].steps[1].assertion = Some(true);
        row.evaluate(&e);
        assert_eq!(row.verdict, Verdict::Pass);
        row.recovery[0].steps.swap(0, 1);
        row.evaluate(&e);
        assert_eq!(row.verdict, Verdict::Fail);
        row.recovery[0].steps.clear();
        row.evaluate(&e);
        assert_eq!(row.verdict, Verdict::Fail);
    }
}
