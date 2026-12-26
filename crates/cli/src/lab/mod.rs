//! Disposable database exercises. All commands, images and service names are
//! fixed here. Neither the CLI nor a plan accepts a database address or SQL.
mod postgres;
mod redis;
pub(crate) mod shop;
pub(crate) mod transactions;

use crate::{
    docker::{Project, Signals, check, invoke},
    ui,
};
use postgres::Lock;
use serde::Serialize;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};

/// A successful control has passed both the fixture assertions and Docker
/// cleanup. Failed or interrupted controls propagate an error instead.
#[derive(Serialize)]
pub(crate) struct ControlReport {
    pub verdict: chaosys_core::verification::Verdict,
    pub cleaned: bool,
    #[serde(flatten)]
    measurements: Measurements,
}

#[derive(Serialize)]
#[serde(tag = "scope", rename_all = "kebab-case")]
pub(crate) enum Measurements {
    PostgresTransactions {
        phases: [&'static str; 3],
        results: Vec<transactions::Observation>,
    },
    Outage {
        link: &'static str,
        replica_write: &'static str,
        prices: crate::replication::Outage,
    },
}

impl ControlReport {
    pub(crate) fn verified(measurements: Measurements) -> Self {
        Self {
            verdict: chaosys_core::verification::Verdict::Pass,
            cleaned: true,
            measurements,
        }
    }
}

struct Lab {
    project: Project,
    signals: Signals,
}

fn document() -> Value {
    json!({
        "networks":{"default":{"internal":true, "driver":"bridge",
            "driver_opts":{"com.docker.network.bridge.gateway_mode_ipv4":"isolated"}}},
        "services":{
            "pg":{"image":"postgres:17-alpine","pull_policy":"never",
                "environment":{"POSTGRES_USER":"chaosys","POSTGRES_DB":"chaosys","POSTGRES_HOST_AUTH_METHOD":"trust"},
                "healthcheck":{"test":["CMD","pg_isready","-h","127.0.0.1","-U","chaosys"],"interval":"1s","timeout":"2s","retries":20}},
            "redis":{"image":"redis:7.4-alpine","pull_policy":"never",
                "command":["redis-server","--save","","--appendonly","no"],
                "healthcheck":{"test":["CMD","redis-cli","PING"],"interval":"1s","timeout":"2s","retries":20}}
        }
    })
}

impl Lab {
    async fn start(&mut self) -> Result<(), String> {
        check(
            Some(&mut self.signals),
            self.project.compose().args([
                "up",
                "-d",
                "--pull",
                "never",
                "--no-build",
                "--wait",
                "--wait-timeout",
                "24",
            ]),
            "Could not start the lab. Check local Docker access and preloaded fixture images.",
        )
        .await?;
        postgres::setup(self).await?;
        redis::setup(self).await
    }

    async fn exec(&mut self, args: &[&str]) -> Result<String, String> {
        let mut cmd = self.project.compose();
        cmd.arg("exec")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let (ok, out) = invoke(
            &mut cmd,
            Some(&mut self.signals),
            Some(&[]),
            Duration::from_secs(12),
        )
        .await?;
        if !ok {
            return Err("Fixture command failed. No verified observation.".into());
        }
        String::from_utf8(out)
            .map(|s| s.trim().to_owned())
            .map_err(|_| "Invalid fixture output".into())
    }

    async fn pg(&mut self, sql: &str) -> Result<String, String> {
        self.exec(&[
            "-T",
            "pg",
            "psql",
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "chaosys",
            "-d",
            "chaosys",
            "-c",
            sql,
        ])
        .await
    }

    async fn pg_detached(&mut self, sql: &str) -> Result<(), String> {
        self.exec(&[
            "-d",
            "-T",
            "pg",
            "psql",
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "chaosys",
            "-d",
            "chaosys",
            "-c",
            sql,
        ])
        .await
        .map(|_| ())
    }

    async fn redis(&mut self, args: &[&str]) -> Result<String, String> {
        let mut cmd = vec!["-T", "redis", "redis-cli", "--raw"];
        cmd.extend_from_slice(args);
        self.exec(&cmd).await
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Fault {
    PostgresRowLock,
    RedisStalePrice,
    PostgresTableLock,
    RedisWrongType,
}

#[derive(Serialize)]
struct Evidence {
    fault: Fault,
    metric: &'static str,
    observed: [i64; 3],
}

impl Fault {
    const ALL: [Self; 4] = [
        Self::PostgresRowLock,
        Self::RedisStalePrice,
        Self::PostgresTableLock,
        Self::RedisWrongType,
    ];

    fn contract(self) -> (&'static str, i64, i64) {
        match self {
            Self::PostgresRowLock => ("inventory row blocked", 0, 1),
            Self::RedisStalePrice => ("book price in cents", 10000, 7500),
            Self::PostgresTableLock => ("inventory read blocked", 0, 1),
            Self::RedisWrongType => ("book price GET WRONGTYPE", 0, 1),
        }
    }
    async fn observe(self, lab: &mut Lab) -> Result<i64, String> {
        match self {
            Self::PostgresRowLock => Ok(i64::from(Lock::Row.blocked(lab).await?)),
            Self::RedisStalePrice => redis::price(lab).await,
            Self::PostgresTableLock => Ok(i64::from(Lock::Table.blocked(lab).await?)),
            Self::RedisWrongType => redis::wrong_type(lab).await,
        }
    }

    /// The workload is bracketed by independent observations so expiry can
    /// never be mistaken for successful handling of a live fault.
    async fn exercise<T>(
        self,
        lab: &mut Lab,
        work: impl AsyncFnOnce(&mut Lab) -> Result<T, String>,
    ) -> Result<(Evidence, T), String> {
        let (metric, healthy, affected) = self.contract();
        let before = self.observe(lab).await?;
        if before != healthy {
            return Err(format!("Unexpected baseline for {metric}"));
        }
        let active = async {
            match self {
                Self::PostgresRowLock => Lock::Row.activate(lab).await?,
                Self::RedisStalePrice => redis::activate(lab).await?,
                Self::PostgresTableLock => Lock::Table.activate(lab).await?,
                Self::RedisWrongType => redis::activate_wrong_type(lab).await?,
            }
            let during = self.observe(lab).await?;
            if during != affected {
                return Err(format!("Unconfirmed fault for {metric}"));
            }
            let outcome = work(lab).await?;
            if self.observe(lab).await? != affected {
                return Err(format!("Fault expired during {metric}"));
            }
            Ok((during, outcome))
        }
        .await;
        match self {
            Self::PostgresRowLock => Lock::Row.clear(lab).await?,
            Self::RedisStalePrice => redis::clear(lab).await?,
            Self::PostgresTableLock => Lock::Table.clear(lab).await?,
            Self::RedisWrongType => redis::clear_wrong_type(lab).await?,
        }
        let after = self.observe(lab).await?;
        if after != healthy {
            return Err(format!("Recovery failed for {metric}"));
        }
        let (during, outcome) = active?;
        Ok((
            Evidence {
                fault: self,
                metric,
                observed: [before, during, after],
            },
            outcome,
        ))
    }
}

async fn isolated<T>(
    doc: Value,
    json: bool,
    run: impl AsyncFnOnce(&mut Lab) -> Result<T, String>,
) -> Result<T, String> {
    let mut lab = Lab {
        project: Project::new(&doc, json)?,
        signals: Signals::new()?,
    };
    let result = async {
        lab.start().await?;
        run(&mut lab).await
    }
    .await;
    lab.project.finish(result, json).await
}

pub async fn dependencies(json: bool) -> Result<u8, String> {
    let rows = isolated(document(), json, async |lab| {
        let mut rows = Vec::new();
        for fault in Fault::ALL {
            let (evidence, ()) = fault.exercise(lab, async |_| Ok(())).await?;
            rows.push(evidence);
        }
        Ok(rows)
    })
    .await?;
    if json {
        println!(
            "{}",
            json!({"verdict":"PASS","scope":"dependency-controls","phases":["baseline","fault","recovery"],"results":rows,"cleaned":true})
        );
    } else {
        for row in rows {
            let [a, b, c] = row.observed;
            ui::outcome(true, row.metric, &format!("{a} → {b} → {c}"));
        }
        ui::step("Scope", "Dependency controls verified. Project removed.");
    }
    Ok(0)
}
