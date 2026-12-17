use std::time::{Duration, Instant};

use super::Lab;

const HOLD_LOCK: &str = "
    SET application_name = 'chaosys-lab-inventory-lock';
    SET statement_timeout = '16s';
    SET idle_in_transaction_session_timeout = '1s';
    DO $$
    BEGIN
        PERFORM sku FROM inventory WHERE sku = 'book' FOR UPDATE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'lab inventory row is missing';
        END IF;
        PERFORM pg_sleep(15);
    END
    $$;
";

const PROBE: &str = "
    DO $$
    BEGIN
        PERFORM sku FROM inventory WHERE sku = 'book' FOR UPDATE NOWAIT;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'lab inventory row is missing';
        END IF;
        PERFORM set_config('chaosys.inventory_blocked', 'false', true);
    EXCEPTION WHEN lock_not_available THEN
        PERFORM set_config('chaosys.inventory_blocked', 'true', true);
    END
    $$;
    SELECT current_setting('chaosys.inventory_blocked')::boolean;
";

const CANCEL_HOLDER: &str = "
    SELECT pg_cancel_backend(pid)
    FROM pg_stat_activity
    WHERE datname = current_database()
      AND usename = current_user
      AND backend_type = 'client backend'
      AND application_name = 'chaosys-lab-inventory-lock'
      AND pid <> pg_backend_pid();
";

const CHECK_WRITABLE: &str = "
    BEGIN;
    SET LOCAL lock_timeout = '500ms';
    UPDATE inventory SET stock = stock - 1
    WHERE sku = 'book' AND price_cents = 10000
    RETURNING sku;
    ROLLBACK;
";

pub(super) async fn setup(lab: &mut Lab) -> Result<(), String> {
    lab.pg("
        CREATE TABLE inventory (
            sku text PRIMARY KEY,
            stock int NOT NULL,
            price_cents int NOT NULL
        );
        INSERT INTO inventory (sku, stock, price_cents) VALUES ('book', 10, 10000);
        ")
        .await?;
    check_writable(lab).await
}

pub(super) async fn activate(lab: &mut Lab) -> Result<(), String> {
    lab.pg_detached(HOLD_LOCK).await?;
    wait_for_contention(lab, true).await
}

pub(super) async fn clear(lab: &mut Lab) -> Result<(), String> {
    lab.pg(CANCEL_HOLDER).await?;
    wait_for_contention(lab, false).await?;
    check_writable(lab).await
}

pub(super) async fn blocked(lab: &mut Lab) -> Result<bool, String> {
    match lab.pg(PROBE).await?.as_str() {
        "t" => Ok(true),
        "f" => Ok(false),
        output => Err(format!(
            "unexpected inventory contention probe result: {output:?}"
        )),
    }
}

async fn wait_for_contention(lab: &mut Lab, expected: bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if blocked(lab).await? == expected {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "inventory contention did not reach blocked={expected}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn check_writable(lab: &mut Lab) -> Result<(), String> {
    if lab.pg(CHECK_WRITABLE).await? == "book" {
        Ok(())
    } else {
        Err("lab inventory row failed the writable baseline check".into())
    }
}
