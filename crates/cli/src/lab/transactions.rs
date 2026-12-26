//! Fixed failure cases for inventory writes in disposable PostgreSQL sessions.
use super::{ControlReport, Lab, Measurements, document, isolated, ui};
use serde::Serialize;
use std::time::{Duration, Instant};

const STOCK: &str = "SELECT stock FROM inventory WHERE sku = 'book'";
const WRITE: &str = "UPDATE inventory SET stock = stock - 1 WHERE sku = 'book' RETURNING stock";

#[derive(Serialize)]
pub(crate) struct Observation {
    fault: &'static str,
    signal: String,
    stock: [i32; 3],
}

async fn disconnect(lab: &mut Lab) -> Result<String, String> {
    lab.pg_detached(&format!(
        "SET application_name = 'chaosys-stock-writer';
         SET statement_timeout = '10s';
         BEGIN;
         {WRITE};
         SELECT pg_sleep(8);
         ROLLBACK;"
    ))
    .await?;
    // A transaction ID and PgSleep together establish that the update ran.
    // Require successful termination while it is still holding the row lock.
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let terminated = lab
            .pg("SELECT pg_terminate_backend(pid, 2000)
             FROM pg_stat_activity
             WHERE datname = current_database() AND usename = current_user
               AND backend_type = 'client backend'
               AND application_name = 'chaosys-stock-writer'
               AND backend_xid IS NOT NULL AND wait_event = 'PgSleep';")
            .await?;
        match terminated.as_str() {
            "t" => return Ok("writer terminated".into()),
            "" if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(100)).await,
            _ => return Err("Could not confirm termination of the active inventory writer".into()),
        }
    }
}

async fn rejection(
    lab: &mut Lab,
    setup: &str,
    query: &str,
    expected: &str,
) -> Result<String, String> {
    // Continue past only the intentional error and inspect the server's result
    // in the same session before ROLLBACK overwrites psql's SQLSTATE.
    let output = lab
        .exec(&[
            "-T",
            "pg",
            "psql",
            "-XAtq",
            "-U",
            "chaosys",
            "-d",
            "chaosys",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            setup,
            "-c",
            r"\set ON_ERROR_STOP off",
            "-c",
            query,
            "-c",
            r"\echo :SQLSTATE",
            "-c",
            r"\set ON_ERROR_STOP on",
            "-c",
            "ROLLBACK",
        ])
        .await?;
    if output != expected {
        return Err(format!(
            "Expected {expected:?} from inventory transaction, received {output:?}"
        ));
    }
    Ok(output.lines().next_back().unwrap_or_default().into())
}

async fn stock(lab: &mut Lab) -> Result<i32, String> {
    lab.pg(STOCK)
        .await?
        .parse()
        .map_err(|_| "Invalid inventory stock".into())
}

async fn exercise(json: bool) -> Result<Vec<Observation>, String> {
    isolated(document(), json, async |lab| {
        let mut rows = Vec::new();
        for fault in ["backend-disconnect", "statement-timeout", "read-only-write"] {
            let before = stock(lab).await?;
            if before != 10 {
                return Err(format!("{fault}: unexpected initial stock {before}"));
            }
            let signal = match fault {
                "backend-disconnect" => disconnect(lab).await?,
                "statement-timeout" => {
                    rejection(
                        lab,
                        &format!("BEGIN; {WRITE}; SET LOCAL statement_timeout = '150ms'"),
                        "SELECT pg_sleep(3)",
                        "9\n57014",
                    )
                    .await?
                }
                _ => rejection(lab, "BEGIN READ ONLY", WRITE, "25006").await?,
            };
            let preserved = stock(lab).await?;
            if preserved != before {
                return Err(format!(
                    "{fault}: failed transaction changed stock to {preserved}"
                ));
            }
            // Verify a committed write from a fresh connection, then restore.
            lab.pg(&format!(
                "BEGIN; SET LOCAL lock_timeout = '1s'; {WRITE}; COMMIT"
            ))
            .await?;
            let committed = stock(lab).await?;
            if committed != 9 {
                return Err(format!("{fault}: recovery write left stock at {committed}"));
            }
            lab.pg("UPDATE inventory SET stock = 10 WHERE sku = 'book'")
                .await?;
            rows.push(Observation {
                fault,
                signal,
                stock: [before, preserved, committed],
            });
        }
        Ok(rows)
    })
    .await
}

/// Return only verified observations from a cleaned-up, disposable fixture.
pub(crate) async fn collect(json: bool) -> Result<ControlReport, String> {
    let results = exercise(json).await?;
    Ok(ControlReport::verified(
        Measurements::PostgresTransactions {
            phases: ["baseline", "after-failure", "after-commit"],
            results,
        },
    ))
}

pub(crate) async fn demo(json: bool) -> Result<u8, String> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&collect(json).await?).map_err(|e| e.to_string())?
        );
    } else {
        for row in exercise(json).await? {
            let [before, preserved, committed] = row.stock;
            ui::outcome(
                true,
                row.fault,
                &format!(
                    "{} · stock {before} → {preserved} after failure → {committed} after commit",
                    row.signal
                ),
            );
        }
        ui::step(
            "Scope",
            "Disposable PostgreSQL transactions verified. Project removed.",
        );
    }
    Ok(0)
}
