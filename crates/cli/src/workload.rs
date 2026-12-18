//! A bounded HTTP workload. Raw response bodies never enter reports.
use chaosys_core::plan::{Experiment, Step, Write, target_with_path};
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

// Only a single opaque path segment may come from an application response.
fn capture_id(value: &Value) -> Option<String> {
    if let Some(id) = value.as_u64() {
        return Some(id.to_string());
    }
    let id = value.as_str()?;
    ((1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then(|| id.to_owned())
}

async fn sample(
    client: &Client,
    target: &str,
    assertion: Option<(&str, &Value)>,
    trace: Option<&String>,
    write: Option<&Write>,
) -> (Sample, Option<String>) {
    let mut captured = None;
    let start = Instant::now();
    let mut sample = Sample {
        steps: vec![],
        status: None,
        elapsed_ms: 0,
        assertion: None,
        error: None,
    };
    let result = async {
        let mut request = if let Some(write) = write {
            let key = trace
                .filter(|s| !s.trim().is_empty())
                .ok_or("missing write trace")?;
            let method = match write.method.as_str() {
                "POST" => reqwest::Method::POST,
                "PUT" => reqwest::Method::PUT,
                "PATCH" => reqwest::Method::PATCH,
                "DELETE" => reqwest::Method::DELETE,
                _ => return Err("unsupported write method"),
            };
            client
                .request(method, target)
                .header("Idempotency-Key", key)
                .json(&write.body)
        } else {
            client.get(target)
        };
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
        if assertion.is_some() || write.is_some() {
            let body: Value = serde_json::from_slice(&bytes).map_err(|_| "expected JSON")?;
            sample.assertion =
                assertion.map(|(pointer, expected)| body.pointer(pointer) == Some(expected));
            if let Some(write) = write {
                captured = Some(
                    body.pointer(&write.capture)
                        .and_then(capture_id)
                        .ok_or("missing or invalid write ID")?,
                );
            }
        }
        Ok(())
    }
    .await;
    sample.elapsed_ms = start.elapsed().as_millis() as u64;
    sample.error = result.err().map(String::from);
    (sample, captured)
}

async fn read_step(
    client: &Client,
    url: &str,
    step: &Step,
    index: usize,
    max_ms: Option<u64>,
) -> StepSample {
    let (observed, _) = sample(client, url, Some((&step.field, &step.value)), None, None).await;
    StepSample {
        index,
        expected_status: step.status,
        max_ms,
        status: observed.status,
        elapsed_ms: observed.elapsed_ms,
        assertion: observed.assertion,
        error: observed.error,
    }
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
        // Only the primary request may satisfy correlation.
        let mut steps = Vec::new();
        for (index, step) in experiment.steps.iter().enumerate() {
            let url = target_with_path(target, &step.path);
            steps.push(read_step(client, &url, step, index + 1, experiment.max_ms).await);
        }
        let assertion = experiment.field.as_deref().zip(experiment.value.as_ref());
        let write = experiment.write.as_ref();
        let (mut observed, captured) =
            sample(client, target, assertion, traces.get(i as usize), write).await;
        if let (Some(write), Some(id)) = (write, captured) {
            let step = &write.verify;
            let url = target_with_path(target, &step.path.replace("{id}", &id));
            steps.push(read_step(client, &url, step, steps.len() + 1, experiment.max_ms).await);
        }
        observed.steps = steps;
        samples.push(observed);
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;
    use chaosys_core::plan::simulator;
    use chaosys_core::verification::{ResultRow, Verdict, matches};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn capture_is_one_bounded_segment() {
        assert_eq!(
            capture_id(&Value::from(u64::MAX)),
            Some(u64::MAX.to_string())
        );
        assert_eq!(
            capture_id(&Value::from("a".repeat(64))),
            Some("a".repeat(64))
        );
        for invalid in serde_json::json!([
            null,
            -1,
            1.2,
            true,
            {},
            [],
            "",
            "..",
            "a/b",
            "%2f",
            "?",
            "x#y",
            "é",
            "a".repeat(65)
        ])
        .as_array()
        .unwrap()
        {
            assert!(capture_id(invalid).is_none());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn write_captures_id_and_records_untraced_readback_without_raw_data() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = format!("http://{}/items", listener.local_addr().unwrap());
        let mut e = simulator().experiments.remove(0);
        e.correlate = true;
        e.field = Some("/ok".into());
        e.value = Some(true.into());
        e.write = Some(Write {
            method: "POST".into(),
            body: serde_json::json!({"name":"private"}),
            capture: "/item/id".into(),
            verify: Step {
                path: "/items/{id}".into(),
                status: 200,
                field: "/saved".into(),
                value: true.into(),
            },
        });
        let client = client().unwrap();
        let missing = measure(&client, &target, &e).await;
        assert_eq!(missing[0].error.as_deref(), Some("missing write trace"));
        let server = tokio::spawn(async move {
            for (path, body) in [
                ("POST /items", r#"{"ok":true,"item":{"id":"Secret_1-x"}}"#),
                (
                    "GET /items/Secret_1-x",
                    r#"{"saved":false,"name":"private"}"#,
                ),
                ("POST /items", r#"{"ok":true,"item":{"id":"../private"}}"#),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                }
                let headers = String::from_utf8(request).unwrap();
                assert!(headers.starts_with(&format!("{path} ")));
                let headers = headers.to_lowercase();
                if path.starts_with("POST") {
                    assert!(headers.contains(&format!(
                        "{}: trace-secret\r\n",
                        chaosys_agent::TRACE_HEADER
                    )));
                    assert!(headers.contains("idempotency-key: trace-secret\r\n"));
                    assert!(headers.contains("content-type: application/json"));
                    let expected = br#"{"name":"private"}"#;
                    let mut payload = vec![0; expected.len()];
                    socket.read_exact(&mut payload).await.unwrap();
                    assert_eq!(payload.as_slice(), expected);
                } else {
                    assert!(!headers.contains(chaosys_agent::TRACE_HEADER));
                    assert!(!headers.contains("idempotency-key"));
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let traces = ["trace-secret".to_owned()];
        let run = || measure_with_traces(&client, &target, &e, &traces);
        let samples = run().await;
        assert_eq!(samples[0].assertion, Some(true));
        assert_eq!(samples[0].steps.len(), 1);
        assert_eq!(samples[0].steps[0].assertion, Some(false));
        assert!(!matches(&samples, &e, 200));
        let invalid = run().await;
        server.await.unwrap();
        assert_eq!(
            invalid[0].error.as_deref(),
            Some("missing or invalid write ID")
        );
        assert!(invalid[0].steps.is_empty());
        let report = serde_json::to_string(&(samples, invalid))
            .unwrap()
            .to_lowercase();
        assert!(!report.contains("private") && !report.contains("secret"));
    }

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
