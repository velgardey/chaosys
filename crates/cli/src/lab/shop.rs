//! Isolated order workflow. Compare the HTTP receipt with two independent
//! sources of truth, the provider ledger and committed PostgreSQL state.
use super::{Evidence, Fault, Lab, document, isolated};
use crate::ui;
mod evidence;
use chaosys_core::verification::Verdict;
use evidence::{Observation, Totals, observe};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
struct Run {
    mode: &'static str,
    verdict: Verdict,
    controls: Vec<Evidence>,
    orders: Vec<Observation>,
}

fn shop_document(mode: &str) -> Value {
    let mut doc = document();
    for service in ["orders", "provider"] {
        doc["services"][service] = json!({
            "image":"chaosys-shop:local", "pull_policy":"never",
            "command":["node",format!("{service}.ts")],
            "cap_drop":["ALL"],"read_only":true,"security_opt":["no-new-privileges:true"],
            "healthcheck":{
                "test":["CMD","node","-e","fetch('http://127.0.0.1:8080/health').then(r=>process.exit(r.ok?0:1))"],
                "interval":"1s","timeout":"3s","retries":12
            }
        });
    }
    doc["services"]["orders"]["environment"] = json!({"MODE":mode});
    doc["services"]["orders"]["depends_on"] = json!({"pg":{"condition":"service_healthy"},"redis":{"condition":"service_healthy"},"provider":{"condition":"service_healthy"}});
    doc
}

async fn checkout(lab: &mut Lab, id: &'static str) -> Result<Value, String> {
    let raw = lab
        .exec(&["-T", "orders", "node", "client.ts", "checkout", id])
        .await?;
    serde_json::from_str(&raw).map_err(|_| "Malformed checkout receipt".into())
}

async fn scenario(lab: &mut Lab, mode: &'static str, pretty: bool) -> Result<Run, String> {
    lab.pg("CREATE TABLE orders(order_id text PRIMARY KEY, amount_cents int NOT NULL)")
        .await?;
    let mut totals = Totals::default();
    let mut controls = Vec::new();
    let mut orders = Vec::new();
    // Carry stock forward so a write between checkouts cannot disappear.
    let mut before = 10;
    let steps = [
        ("lock", Some(Fault::PostgresRowLock)),
        ("recovery", None),
        ("stale", Some(Fault::RedisStalePrice)),
        ("retry", None),
        ("final", None),
    ];
    for (i, (id, fault)) in steps.into_iter().enumerate() {
        if pretty {
            ui::progress(i + 1, steps.len(), id, mode);
        }
        let receipt = if let Some(fault) = fault {
            let (control, response) = fault
                .exercise(lab, async |db| checkout(db, id).await)
                .await?;
            controls.push(control);
            response
        } else {
            checkout(lab, id).await?
        };
        let order = observe(&mut totals, lab, id, receipt, before).await?;
        if pretty {
            for rule in &order.assessment.results {
                if rule.verdict == Verdict::Fail {
                    ui::outcome(
                        false,
                        &rule.id,
                        &format!(
                            "observed {}, expected {}",
                            rule.observed.unwrap_or_default(),
                            rule.expected
                        ),
                    );
                }
            }
            ui::outcome(
                order.assessment.verdict == Verdict::Pass,
                id,
                &format!(
                    "HTTP {}  ·  {} charge(s)",
                    order.status, order.facts["charge_count"]
                ),
            );
        }
        before = order.facts["stock"];
        orders.push(order);
    }
    let verdict = if orders.iter().all(|o| o.assessment.verdict == Verdict::Pass) {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    Ok(Run {
        mode,
        verdict,
        controls,
        orders,
    })
}

fn expected(run: &Run) -> bool {
    let Some(lock) = run.orders.first() else {
        return false;
    };
    let orphan = usize::from(run.mode == "faulty");
    if lock.order != "lock"
        || lock.attempts != orphan
        || lock.facts["charged_cents"] != orphan as i64 * 10000
    {
        return false;
    }
    let failures: Vec<_> = run
        .orders
        .iter()
        .flat_map(|order| {
            order
                .assessment
                .results
                .iter()
                .filter(|rule| rule.verdict == Verdict::Fail)
                .map(|rule| (order.order, rule.id.as_str(), rule.observed))
        })
        .collect();
    match run.mode {
        "fixed" => run.verdict == Verdict::Pass && failures.is_empty(),
        "faulty" => {
            failures
                == [
                    ("lock", "no-orphan-charge", Some(1)),
                    ("stale", "correct-charge", Some(7500)),
                    ("stale", "correct-order-price", Some(7500)),
                    ("stale", "correct-receipt", Some(7500)),
                    ("retry", "exactly-once", Some(2)),
                    ("retry", "correct-charge", Some(20000)),
                ]
        }
        _ => false,
    }
}

pub(crate) async fn demo(mode: Option<&str>, json: bool) -> Result<u8, String> {
    let modes: &[&'static str] = match mode {
        None => &["faulty", "fixed"],
        Some("faulty") => &["faulty"],
        Some("fixed") => &["fixed"],
        _ => return Err("Use chaosys demo shop [faulty|fixed]".into()),
    };
    let mut runs = Vec::new();
    for &mode in modes {
        if !json {
            ui::banner(&format!("Shop / {mode}"));
        }
        runs.push(
            isolated(shop_document(mode), json, async |lab| {
                scenario(lab, mode, !json).await
            })
            .await?,
        );
    }
    let pass = if mode.is_some() {
        runs[0].verdict == Verdict::Pass
    } else {
        runs.iter().all(expected)
    };
    let scope = if mode.is_some() {
        "shop"
    } else {
        "shop-controls"
    };
    if json {
        println!(
            "{}",
            json!({"scope":scope,"verdict":if pass{"PASS"}else{"FAIL"},"runs":runs,"cleaned":true})
        );
    } else {
        ui::outcome(
            pass,
            scope,
            if mode.is_some() {
                "Business checks complete"
            } else {
                "Expected defect and repair comparison"
            },
        );
    }
    Ok(if pass { 0 } else { 1 })
}
