//! Reconcile HTTP receipts with committed orders and the independent provider ledger.
use super::Lab;
use chaosys_core::{
    invariants::{Assessment, evaluate_facts},
    verification::Verdict,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const ACCEPTED: &[u8] = include_bytes!("../policies/accepted.yaml");
const REJECTED: &[u8] = include_bytes!("../policies/rejected.yaml");

#[derive(Deserialize)]
struct Charge {
    id: String,
    amount_cents: i64,
}

#[derive(Deserialize)]
struct Ledger {
    charges: Vec<Charge>,
    total_charges: usize,
    total_cents: i64,
    attempts: usize,
    lost_acks: usize,
}

#[derive(Deserialize)]
struct Database {
    stock: i64,
    total_orders: i64,
    total_cents: i64,
    order_count: i64,
    ordered_cents: i64,
}

#[derive(Serialize)]
pub(super) struct Observation {
    pub(super) order: &'static str,
    pub(super) status: u16,
    pub(super) attempts: usize,
    lost_acks: usize,
    cached_cents: Option<i64>,
    pub(super) facts: BTreeMap<String, i64>,
    #[serde(flatten)]
    pub(super) assessment: Assessment,
}

impl Ledger {
    fn validate_retry(&self) -> Result<(), String> {
        if self
            .charges
            .iter()
            .any(|charge| charge.amount_cents != 10000)
        {
            return Err("Unexpected retry charge amount".into());
        }
        Ok(())
    }

    fn total(&self) -> Result<i64, String> {
        let mut ids = HashSet::new();
        let mut total = 0i64;
        for charge in &self.charges {
            if charge.id.trim().is_empty() || charge.amount_cents <= 0 || !ids.insert(&charge.id) {
                return Err("Invalid or duplicate provider record".into());
            }
            total = total
                .checked_add(charge.amount_cents)
                .ok_or("Invalid provider total")?;
        }
        if self.charges.len() > self.attempts || self.lost_acks > self.attempts {
            return Err("Provider evidence is inconsistent".into());
        }
        Ok(total)
    }
}

/// Running totals bind per-order facts to the whole disposable database and
/// provider. An extra write under an unrelated order ID invalidates the run.
#[derive(Default)]
pub(super) struct Totals {
    charges: usize,
    charged: i64,
    orders: i64,
    ordered: i64,
}
impl Totals {
    fn reconcile(&mut self, ledger: &Ledger, db: &Database) -> Result<i64, String> {
        let charged = ledger.total()?;
        self.charges += ledger.charges.len();
        self.charged = self
            .charged
            .checked_add(charged)
            .ok_or("Provider total overflow")?;
        self.orders = self
            .orders
            .checked_add(db.order_count)
            .ok_or("Order count overflow")?;
        self.ordered = self
            .ordered
            .checked_add(db.ordered_cents)
            .ok_or("Order total overflow")?;
        if (self.charges, self.charged) != (ledger.total_charges, ledger.total_cents)
            || (self.orders, self.ordered) != (db.total_orders, db.total_cents)
        {
            return Err("Ledger or order totals contain unaccounted changes".into());
        }
        Ok(charged)
    }
}

pub(super) async fn observe(
    totals: &mut Totals,
    lab: &mut Lab,
    id: &'static str,
    receipt: Value,
    before: i64,
) -> Result<Observation, String> {
    let rejected = id == "lock";
    let status = if rejected { 503 } else { 201 };
    let body = &receipt["body"];
    if receipt["status"] != status || (rejected && body["error"] != "inventory_busy") {
        return Err(format!("Unexpected checkout outcome for {id}"));
    }
    let cached_cents = (id == "stale").then_some(7500);
    if !rejected && body.get("cached_cents") != Some(&json!(cached_cents)) {
        return Err(format!("Unconfirmed cache observation for {id}"));
    }
    let raw = lab
        .exec(&["-T", "provider", "node", "client.ts", "ledger", id])
        .await?;
    let ledger: Ledger =
        serde_json::from_str(&raw).map_err(|_| "Malformed provider observation")?;
    let retry = id == "retry";
    if retry {
        ledger.validate_retry()?;
    }
    if ledger.lost_acks != usize::from(retry)
        || (!rejected
            && (ledger.attempts != 1 + usize::from(retry) || body["attempts"] != ledger.attempts))
    {
        return Err(format!("Unconfirmed payment attempts for {id}"));
    }
    // IDs are fixed by the scenario below. No plan or user input reaches SQL.
    let raw = lab
        .pg(&format!(
            "SELECT json_build_object('stock', (SELECT stock FROM inventory WHERE sku='book'),
        'total_orders',(SELECT count(*) FROM orders),
        'total_cents',(SELECT COALESCE(sum(amount_cents),0) FROM orders),
        'order_count', count(*), 'ordered_cents', COALESCE(sum(amount_cents),0))
        FROM orders WHERE order_id='{id}'"
        ))
        .await?;
    let db: Database = serde_json::from_str(&raw).map_err(|_| "Malformed order observation")?;
    let mut facts = BTreeMap::from([
        ("charge_count".into(), ledger.charges.len() as i64),
        ("charged_cents".into(), totals.reconcile(&ledger, &db)?),
        ("order_count".into(), db.order_count),
        ("ordered_cents".into(), db.ordered_cents),
        (
            "units_sold".into(),
            before.checked_sub(db.stock).ok_or("Invalid stock change")?,
        ),
        ("stock".into(), db.stock),
    ]);
    if !rejected {
        facts.insert(
            "receipt_cents".into(),
            body["amount_cents"]
                .as_i64()
                .ok_or("Missing receipt amount")?,
        );
    }
    let policy = if rejected { REJECTED } else { ACCEPTED };
    let assessment = evaluate_facts(policy, &facts)?;
    if assessment.verdict == Verdict::Inconclusive {
        return Err("Incomplete shop facts".into());
    }
    Ok(Observation {
        order: id,
        status,
        attempts: ledger.attempts,
        lost_acks: ledger.lost_acks,
        cached_cents,
        facts,
        assessment,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_provider_totals_and_rejects_repeated_records() {
        let mut ledger = Ledger {
            charges: vec![Charge {
                id: "a".into(),
                amount_cents: 7500,
            }],
            total_charges: 1,
            total_cents: 7500,
            attempts: 2,
            lost_acks: 1,
        };
        assert_eq!(ledger.total().unwrap(), 7500);
        let db = Database {
            stock: 9,
            order_count: 1,
            ordered_cents: 7500,
            total_orders: 1,
            total_cents: 7500,
        };
        let mut totals = Totals::default();
        assert_eq!(totals.reconcile(&ledger, &db).unwrap(), 7500);
        ledger.total_charges += 1;
        assert!(Totals::default().reconcile(&ledger, &db).is_err());
        ledger.charges.push(Charge {
            id: "a".into(),
            amount_cents: 7500,
        });
        assert!(ledger.total().is_err());
        ledger.charges[1].id = "b".into();
        ledger.charges[1].amount_cents = 12500;
        assert_eq!(ledger.total().unwrap(), 20000);
        assert!(ledger.validate_retry().is_err());
    }
}
