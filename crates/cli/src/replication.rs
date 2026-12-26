//! Exercise replication and primary outages in a disposable Redis pair. No user-selected hosts.
use crate::{
    docker::{Project, Signals, check, invoke},
    lab::{ControlReport, Measurements},
    ui,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};

const KEY: &str = "chaosys:price_cents";

fn document() -> Value {
    let redis = json!({
        "image":"redis:7.4-alpine", "pull_policy":"never",
        "command":["redis-server","--save","","--appendonly","no","--repl-diskless-sync-delay","0"],
        "healthcheck":{"test":["CMD","redis-cli","PING"],"interval":"1s","timeout":"2s","retries":20}
    });
    json!({
        "networks":{"default":{"internal":true,"driver":"bridge",
            "driver_opts":{"com.docker.network.bridge.gateway_mode_ipv4":"isolated"}}},
        "services":{"primary":redis,"replica":redis}
    })
}

struct Pair {
    project: Project,
    signals: Signals,
}

#[derive(Serialize, Debug)]
struct Prices {
    primary: u32,
    replica: u32,
}

fn replica_state(role: &Value) -> Option<&str> {
    if role[0] == "slave" && role[1] == "primary" && role[2] == 6379 {
        role[3].as_str()
    } else {
        None
    }
}

fn connected(role: &Value) -> bool {
    replica_state(role) == Some("connected")
}

impl Pair {
    async fn redis_cli(
        &mut self,
        service: &str,
        options: &[&str],
        args: &[&str],
    ) -> Result<(bool, Vec<u8>), String> {
        let mut cmd = self.project.compose();
        cmd.args(["exec", "-T", service, "redis-cli"])
            .args(options)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        invoke(
            &mut cmd,
            Some(&mut self.signals),
            Some(&[]),
            Duration::from_secs(5),
        )
        .await
    }

    async fn redis(&mut self, service: &str, args: &[&str]) -> Result<Value, String> {
        let (ok, out) = self.redis_cli(service, &["-e", "--json"], args).await?;
        if !ok {
            return Err(format!("Redis {} failed on {service}.", args[0]));
        }
        serde_json::from_slice(&out).map_err(|_| format!("Invalid Redis response from {service}."))
    }

    async fn expect_ok(&mut self, service: &str, args: &[&str]) -> Result<(), String> {
        if self.redis(service, args).await? != "OK" {
            return Err(format!(
                "Redis {} was not acknowledged by {service}.",
                args[0]
            ));
        }
        Ok(())
    }

    async fn price(&mut self, service: &str) -> Result<u32, String> {
        self.redis(service, &["GET", KEY])
            .await?
            .as_str()
            .and_then(|price| price.parse::<u32>().ok())
            .ok_or_else(|| format!("Missing or invalid price on {service}."))
    }

    async fn prices(&mut self) -> Result<Prices, String> {
        Ok(Prices {
            primary: self.price("primary").await?,
            replica: self.price("replica").await?,
        })
    }

    async fn synchronize(&mut self, expected: u32) -> Result<Prices, String> {
        self.expect_ok("replica", &["REPLICAOF", "primary", "6379"])
            .await?;
        self.await_prices(expected).await
    }

    async fn await_prices(&mut self, expected: u32) -> Result<Prices, String> {
        // Check the link as well as the data. A matching value alone could be stale.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while tokio::time::Instant::now() < deadline {
            if connected(&self.redis("replica", &["ROLE"]).await?) {
                let prices = self.prices().await?;
                if prices.primary == expected && prices.replica == expected {
                    return Ok(prices);
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err("Redis replica did not converge before the timeout.".into())
    }

    async fn start(&mut self) -> Result<(), String> {
        check(
            Some(&mut self.signals),
            self.project.compose().args([
                "up",
                "-d",
                "--pull",
                "never",
                "--no-build",
                "--no-recreate",
                "--wait",
                "--wait-timeout",
                "24",
            ]),
            "Check local Docker access and preload redis:7.4-alpine.",
        )
        .await
    }

    async fn baseline(&mut self) -> Result<Prices, String> {
        self.start().await?;
        self.expect_ok("primary", &["SET", KEY, "100"]).await?;
        self.synchronize(100).await
    }

    async fn run(&mut self) -> Result<(Prices, Prices, Prices), String> {
        let baseline = self.baseline().await?;
        self.expect_ok("replica", &["REPLICAOF", "NO", "ONE"])
            .await?;
        if self.redis("replica", &["ROLE"]).await?[0] != "master" {
            return Err("Redis replica did not detach.".into());
        }
        self.expect_ok("primary", &["SET", KEY, "125"]).await?;
        let detached = self.prices().await?;
        if detached.primary != 125 || detached.replica != 100 {
            return Err(format!(
                "Expected a stale replica read, observed {detached:?}."
            ));
        }
        let recovered = self.synchronize(125).await?;
        Ok((baseline, detached, recovered))
    }

    async fn verify_readonly(&mut self) -> Result<(), String> {
        // Without -e, the Redis error itself is available on stdout. A
        // transport failure or any other Redis error must fail the exercise.
        let (ok, out) = self
            .redis_cli("replica", &["--raw"], &["SET", KEY, "999"])
            .await?;
        if !ok || !out.starts_with(b"READONLY ") {
            return Err("Expected Redis READONLY when writing to the replica.".into());
        }
        Ok(())
    }

    async fn outage(&mut self) -> Result<Outage, String> {
        let baseline = self.baseline().await?;
        check(
            Some(&mut self.signals),
            self.project
                .compose()
                .args(["kill", "-s", "SIGKILL", "primary"]),
            "Could not kill the isolated Redis primary.",
        )
        .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let role = self.redis("replica", &["ROLE"]).await?;
            if matches!(replica_state(&role), Some("connect" | "connecting")) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("Replica did not report a disconnected primary.".into());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        self.verify_readonly().await?;
        let last_read = self.price("replica").await?;
        if last_read != baseline.primary {
            return Err("Replica lost the last acknowledged price during the outage.".into());
        }
        self.start().await?;
        // Require automatic reconnection and restoration before any new SET.
        let restarted = self.await_prices(100).await?;
        self.expect_ok("primary", &["SET", KEY, "125"]).await?;
        let recovered = self.await_prices(125).await?;
        Ok(Outage {
            baseline,
            last_read,
            restarted,
            recovered,
        })
    }
}

#[derive(Serialize)]
pub(crate) struct Outage {
    baseline: Prices,
    last_read: u32,
    restarted: Prices,
    recovered: Prices,
}

/// Measure a disposable primary restart. No application connection is used.
pub(crate) async fn collect_outage(json: bool) -> Result<ControlReport, String> {
    if !json {
        ui::banner("Redis primary outage");
    }
    let mut doc = document();
    // Limit blocking DNS retries while Compose removes the stopped primary from DNS.
    doc["services"]["replica"]["dns_opt"] = json!(["timeout:1", "attempts:1"]);
    doc["services"]["primary"]["command"] = json!([
        "redis-server",
        "--save",
        "",
        "--appendonly",
        "yes",
        "--appendfsync",
        "always",
        "--repl-diskless-sync-delay",
        "0"
    ]);
    let mut pair = Pair {
        project: Project::new(&doc, json)?,
        signals: Signals::new()?,
    };
    let result = pair.outage().await;
    let prices = pair.project.finish(result, json).await?;
    Ok(ControlReport::verified(Measurements::Outage {
        link: "disconnected",
        replica_write: "READONLY",
        prices,
    }))
}

pub(crate) async fn outage(json: bool) -> Result<u8, String> {
    let report = collect_outage(json).await?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|e| e.to_string())?
        );
    } else {
        ui::step("Baseline", "Both nodes returned a price of 100 cents");
        ui::step(
            "Primary killed",
            "Disconnected replica returned 100 cents and refused SET with READONLY",
        );
        ui::step(
            "Restart",
            "Primary restored 100 cents and replica reconnected",
        );
        ui::outcome(
            true,
            "outage",
            "Verified replication of a new price of 125 cents",
        );
    }
    Ok(0)
}

pub(crate) async fn demo(json: bool) -> Result<u8, String> {
    if !json {
        ui::banner("Redis replication");
    }
    let mut pair = Pair {
        project: Project::new(&document(), json)?,
        signals: Signals::new()?,
    };
    let result = pair.run().await;
    let (baseline, detached, recovered) = pair.project.finish(result, json).await?;
    if json {
        println!(
            "{}",
            json!({"scope":"replication","verdict":"PASS","baseline":baseline,
            "detached":detached,"recovered":recovered,"cleaned":true})
        );
    } else {
        for (phase, prices) in [
            ("Baseline", baseline),
            ("Detached", detached),
            ("Recovered", recovered),
        ] {
            ui::step(
                phase,
                &format!(
                    "Price in cents on primary {}, replica {}",
                    prices.primary, prices.replica
                ),
            );
        }
        ui::outcome(
            true,
            "replication",
            "Observed a stale read and verified convergence after rejoining",
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_connected_replica_of_the_fixture_primary() {
        assert!(connected(&json!([
            "slave",
            "primary",
            6379,
            "connected",
            99
        ])));
        for role in [
            json!(["master", 99, []]),
            json!(["slave", "primary", 6379, "sync", 99]),
            json!(["slave", "other", 6379, "connected", 99]),
            Value::Null,
        ] {
            assert!(!connected(&role));
        }
    }

    #[test]
    fn isolates_both_preloaded_services() {
        let doc = document();
        assert_eq!(doc["networks"]["default"]["internal"], true);
        for service in ["primary", "replica"] {
            let config = &doc["services"][service];
            assert_eq!(config["image"], "redis:7.4-alpine");
            assert_eq!(config["pull_policy"], "never");
            assert!(config.get("ports").is_none());
            assert!(config.get("volumes").is_none());
        }
    }
}
