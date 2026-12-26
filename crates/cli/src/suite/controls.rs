//! Only disposable fixtures are registered here. Detection never supplies an
//! address, command, password or container name to the collector.
use crate::lab::ControlReport;
use chaosys_core::discovery::Inventory;
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Control {
    PostgresTransactions,
    RedisOutage,
}

impl Control {
    pub(super) fn detect(inventory: &Inventory) -> Vec<Self> {
        let mut controls = Vec::new();
        for (kind, control) in [
            ("postgres", Self::PostgresTransactions),
            ("redis", Self::RedisOutage),
        ] {
            if inventory.services.iter().any(|s| s.kind == kind)
                || inventory.connections.iter().any(|c| {
                    c.protocol == kind || (kind == "postgres" && c.protocol == "postgresql")
                })
            {
                controls.push(control);
            }
        }
        controls
    }

    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::PostgresTransactions => {
                "PostgreSQL rollback and recovery · postgres:17-alpine + redis:7.4-alpine"
            }
            Self::RedisOutage => "Redis primary restart and replica convergence · redis:7.4-alpine",
        }
    }

    pub(super) async fn run(self, json: bool) -> Result<ControlReport, String> {
        match self {
            Self::PostgresTransactions => crate::lab::transactions::collect(json).await,
            Self::RedisOutage => crate::replication::collect_outage(json).await,
        }
    }
}
