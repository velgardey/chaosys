//! Exercise a detached replica in a disposable Redis pair. No user-selected hosts.
use crate::{
    docker::{Project, Signals, check, invoke},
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

fn connected(role: &Value) -> bool {
    role[0] == "slave" && role[1] == "primary" && role[2] == 6379 && role[3] == "connected"
}

impl Pair {
    async fn redis(&mut self, service: &str, args: &[&str]) -> Result<Value, String> {
        let mut cmd = self.project.compose();
        cmd.args(["exec", "-T", service, "redis-cli", "-e", "--json"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let (ok, out) = invoke(
            &mut cmd,
            Some(&mut self.signals),
            Some(&[]),
            Duration::from_secs(5),
        )
        .await?;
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

    async fn prices(&mut self) -> Result<Prices, String> {
        let mut read = async |service| {
            self.redis(service, &["GET", KEY])
                .await?
                .as_str()
                .and_then(|price| price.parse::<u32>().ok())
                .ok_or_else(|| format!("Missing or invalid price on {service}."))
        };
        Ok(Prices {
            primary: read("primary").await?,
            replica: read("replica").await?,
        })
    }

    async fn synchronize(&mut self, expected: u32) -> Result<Prices, String> {
        self.expect_ok("replica", &["REPLICAOF", "primary", "6379"])
            .await?;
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

    async fn run(&mut self) -> Result<(Prices, Prices, Prices), String> {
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
            "Check local Docker access and preload redis:7.4-alpine.",
        )
        .await?;
        self.expect_ok("primary", &["SET", KEY, "100"]).await?;
        let baseline = self.synchronize(100).await?;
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
