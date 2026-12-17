use std::time::{Duration, Instant};

use super::Lab;

#[derive(Clone, Copy)]
pub(super) enum Lock {
    Row,
    Table,
}

impl Lock {
    fn holder(self) -> &'static str {
        match self {
            Self::Row => "chaosys-lab-inventory-lock",
            Self::Table => "chaosys-lab-inventory-table-lock",
        }
    }

    fn hold_sql(self) -> String {
        let acquire = match self {
            Self::Row => {
                "PERFORM sku FROM inventory WHERE sku = 'book' FOR UPDATE;
                IF NOT FOUND THEN
                    RAISE EXCEPTION 'lab inventory row is missing';
                END IF;"
            }
            Self::Table => "LOCK TABLE inventory IN ACCESS EXCLUSIVE MODE;",
        };
        format!(
            "
    SET application_name = '{}';
    SET statement_timeout = '16s';
    SET idle_in_transaction_session_timeout = '1s';
    DO $$
    BEGIN
        {acquire}
        PERFORM pg_sleep(15);
    END
    $$;
",
            self.holder()
        )
    }

    fn probe_sql(self) -> String {
        // Require read access outside the exception handler so a table
        // lock cannot masquerade as a row conflict.
        let (guard, clause) = match self {
            Self::Row => (
                "LOCK TABLE inventory IN ACCESS SHARE MODE NOWAIT;",
                "FOR UPDATE NOWAIT",
            ),
            Self::Table => ("", ""),
        };
        format!(
            "
    BEGIN;
    SET LOCAL lock_timeout = '200ms';
    {guard}
    DO $$
    BEGIN
        PERFORM sku FROM inventory WHERE sku = 'book' {clause};
        IF NOT FOUND THEN
            RAISE EXCEPTION 'lab inventory row is missing';
        END IF;
        PERFORM set_config('chaosys.inventory_blocked', 'false', true);
    EXCEPTION WHEN lock_not_available THEN
        PERFORM set_config('chaosys.inventory_blocked', 'true', true);
    END
    $$;
    SELECT current_setting('chaosys.inventory_blocked')::boolean;
    ROLLBACK;
"
        )
    }

    fn cancel_sql(self) -> String {
        format!(
            "
    SELECT pg_cancel_backend(pid)
    FROM pg_stat_activity
    WHERE datname = current_database()
      AND usename = current_user
      AND backend_type = 'client backend'
      AND application_name = '{}'
      AND pid <> pg_backend_pid();
",
            self.holder()
        )
    }
}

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

impl Lock {
    pub(super) async fn activate(self, lab: &mut Lab) -> Result<(), String> {
        lab.pg_detached(&self.hold_sql()).await?;
        self.wait_for_contention(lab, true).await
    }

    pub(super) async fn clear(self, lab: &mut Lab) -> Result<(), String> {
        lab.pg(&self.cancel_sql()).await?;
        self.wait_for_contention(lab, false).await?;
        check_writable(lab).await
    }

    pub(super) async fn blocked(self, lab: &mut Lab) -> Result<bool, String> {
        match lab.pg(&self.probe_sql()).await?.as_str() {
            "t" => Ok(true),
            "f" => Ok(false),
            output => Err(format!(
                "unexpected inventory contention probe result: {output:?}"
            )),
        }
    }

    async fn wait_for_contention(self, lab: &mut Lab, expected: bool) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if self.blocked(lab).await? == expected {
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
}

async fn check_writable(lab: &mut Lab) -> Result<(), String> {
    if lab.pg(CHECK_WRITABLE).await? == "book" {
        Ok(())
    } else {
        Err("lab inventory row failed the writable baseline check".into())
    }
}
