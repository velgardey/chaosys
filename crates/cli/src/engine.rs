//! Serial execution keeps one fault in flight. Once a lease exists every
//! control path attempts cleanup before interpreting application evidence.
use crate::{ui, workload};
use chaosys_agent::AgentClient;
use chaosys_core::plan::{Experiment, Plan};
use chaosys_core::verification::{ResultRow, Verdict, matches};
use reqwest::Client;
use std::{future::Future, io, pin::Pin};

pub async fn preflight(agent: &mut AgentClient, plan: &Plan) -> Result<Vec<String>, String> {
    let capabilities = agent.capabilities().await?;
    if !agent.status().await?.0.is_empty() {
        return Err("Agent already has an active lease".into());
    }
    if plan.experiments.iter().any(|e| e.correlate) && !agent.supports_correlation().await? {
        return Err("Agent does not support request correlation".into());
    }
    for e in &plan.experiments {
        if !capabilities.contains(&e.fault) {
            return Err(format!("Agent does not provide {}", e.fault));
        }
    }
    Ok(capabilities)
}

async fn execute(
    agent: &mut AgentClient,
    client: &Client,
    target: &str,
    e: &Experiment,
    row: &mut ResultRow,
    pretty: bool,
    mut interrupt: Pin<&mut impl Future<Output = io::Result<()>>>,
) -> Result<(), String> {
    let progress =
        |phase: &str| pretty.then(|| ui::Spinner::start(&format!("{}  /  {phase}", e.id)));
    {
        let _spinner = progress("Baseline");
        tokio::select! {
            biased;
            signal = interrupt.as_mut() => {
                signal.map_err(|e| format!("Listening for Ctrl+C: {e}"))?;
                row.decide(Verdict::Aborted, "Interrupted before activation");
                return Ok(());
            },
            samples = workload::measure(client,target,e) => row.baseline = samples,
        }
    }
    if !matches(&row.baseline, e, e.baseline) {
        row.decide(
            Verdict::Inconclusive,
            "Baseline mismatch. No fault applied.",
        );
        return Ok(());
    }
    row.cleared = Some(false);
    let traces = if e.correlate {
        (0..e.requests)
            .map(|_| uuid::Uuid::new_v4().to_string())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let lease = agent
        .activate_with_traces(&e.fault, 10_000, &traces)
        .await?;
    let interrupt_result = {
        let _spinner = progress("Fault active");
        tokio::select! {
            biased;
            signal = interrupt.as_mut() => Some(signal),
            samples = workload::measure_with_traces(client, target, e, &traces) => {
                row.during = samples;
                None
            }
        }
    };
    // A status RPC can fail too. Defer its error until after the clear attempt.
    let observed = if e.correlate {
        agent.correlated_status().await
    } else {
        agent.status().await
    };
    agent.clear(&lease).await?;
    if !agent.status().await?.0.is_empty() {
        return Err("Agent did not return to idle".into());
    }
    row.cleared = Some(true);
    let _spinner = progress("Recovery");
    let cancelled = interrupt_result.is_some();
    if let Some(signal) = interrupt_result {
        signal.map_err(|e| format!("Listening for Ctrl+C: {e}"))?;
        row.recovery = workload::measure(client, target, e).await;
    } else {
        tokio::select! {
            biased;
            signal = interrupt.as_mut() => {
                signal.map_err(|e| format!("Listening for Ctrl+C: {e}"))?;
                row.decide(Verdict::Aborted, "Interrupted after clearing the lease");
                return Ok(());
            }
            samples = workload::measure(client, target, e) => row.recovery = samples,
        }
    }
    let (active, hits) = observed?;
    row.hits = hits;
    if cancelled {
        row.decide(Verdict::Aborted, "Interrupted. Lease cleared.");
    } else if active != lease {
        row.decide(Verdict::Inconclusive, "Lease expired before observation");
    } else {
        row.evaluate(e);
        // Direct controls must prove the delay actually reached the caller.
        // A real application may legitimately return a fast cached fallback.
        if target == "http://127.0.0.1:47112/"
            && row.verdict == Verdict::Pass
            && let Some(chaosys_core::faults::Effect::DelayMs(ms)) =
                chaosys_core::faults::find(&e.fault).map(|f| f.effect)
            && row.during.iter().any(|sample| sample.elapsed_ms < ms)
        {
            row.decide(
                Verdict::Fail,
                "The simulator returned before the requested delay",
            );
        }
    }
    Ok(())
}

pub async fn run(
    agent: &mut AgentClient,
    plan: &Plan,
    pretty: bool,
) -> Result<Vec<ResultRow>, String> {
    // Keep the signal subscription alive while activation and cleanup RPCs finish.
    let mut interrupt = std::pin::pin!(tokio::signal::ctrl_c());
    tokio::select! {
        biased;
        signal = interrupt.as_mut() => {
            signal.map_err(|e| format!("Listening for Ctrl+C: {e}"))?;
            return Err("Interrupted during preflight".into());
        }
        result = preflight(agent, plan) => result?,
    };
    let client = workload::client()?;
    let mut rows = Vec::new();
    for (i, e) in plan.experiments.iter().enumerate() {
        if pretty {
            ui::progress(i + 1, plan.experiments.len(), &e.id, &e.fault);
        }
        let mut row = ResultRow {
            id: e.id.clone(),
            fault: e.fault.clone(),
            verdict: Verdict::Error,
            reason: String::new(),
            baseline: vec![],
            during: vec![],
            recovery: vec![],
            hits: 0,
            cleared: None,
        };
        if let Err(err) = execute(
            agent,
            &client,
            &plan.target_for(e),
            e,
            &mut row,
            pretty,
            interrupt.as_mut(),
        )
        .await
        {
            row.decide(Verdict::Error, &err);
        }
        if pretty {
            display(&row);
        }
        let stop = matches!(row.verdict, Verdict::Error | Verdict::Aborted)
            || !matches(&row.recovery, e, e.baseline);
        rows.push(row);
        if stop {
            break;
        }
    }
    Ok(rows)
}

pub fn display(row: &ResultRow) {
    let summary = [&row.baseline, &row.during, &row.recovery].map(|samples| {
        samples
            .iter()
            .map(|s| {
                s.status
                    .map_or_else(|| "ERR".into(), |code| code.to_string())
            })
            .collect::<Vec<_>>()
            .join("/")
    });
    let latency = row
        .during
        .iter()
        .map(|s| s.elapsed_ms)
        .max()
        .unwrap_or_default();
    ui::outcome(
        row.verdict == Verdict::Pass,
        &format!("{:?}  {}", row.verdict, row.id),
        &format!(
            "{}  ·  calls {}  ·  {} ms",
            summary.join(" → "),
            row.hits,
            latency
        ),
    );
    if row.verdict != Verdict::Pass {
        ui::step("Evidence", &row.reason);
        for (phase, samples) in [
            ("Baseline", &row.baseline),
            ("During", &row.during),
            ("Recovery", &row.recovery),
        ] {
            if let Some(error) = samples.iter().find_map(|s| s.error.as_deref()) {
                ui::step(phase, error);
            } else if samples.iter().any(|s| s.assertion == Some(false)) {
                ui::step(phase, "JSON value mismatch");
            }
        }
    }
    if row.cleared == Some(false) {
        ui::outcome(
            false,
            "Cleanup unconfirmed",
            "Check agent status before retrying",
        );
    }
}
