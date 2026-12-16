//! A bounded GET workload. Raw response bodies never enter reports.
use chaosys_core::plan::Experiment;
use chaosys_core::verification::Sample;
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
    experiment: &Experiment,
    trace: Option<&String>,
) -> Sample {
    let start = Instant::now();
    let mut sample = Sample {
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
        if let (Some(pointer), Some(expected)) = (&experiment.field, &experiment.value) {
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
        samples.push(sample(client, target, experiment, traces.get(i as usize)).await);
    }
    samples
}
