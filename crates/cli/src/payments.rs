use chaosys_core::payments::{Charge, Verdict, verify_charges};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use std::{
    env,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub async fn demo(json_output: bool) -> ExitCode {
    match run().await {
        Ok((order, verdict, charges)) => {
            let (label, explanation, code) = match verdict {
                Verdict::Pass => ("PASS", "The retry reused the original charge.", 0),
                Verdict::Fail => ("FAIL", "The same order was charged more than once.", 1),
            };
            let count = charges.len();
            if json_output {
                println!(
                    "{}",
                    json!({"verdict": label, "order_key": order, "charge_count": count, "charge_ids": charges.iter().map(|c| &c.id).collect::<Vec<_>>(), "amount_cents_per_charge": 10000, "initial_status": 504, "retry_status": 200})
                );
            } else {
                println!("Order {order}");
                println!("The initial payment returned 504 (outcome unknown).");
                println!("The retry used the same idempotency key and returned 200.");
                println!("The provider recorded {count} charge(s) of $100.00 for this order.");
                println!("{label}. {explanation}");
            }
            ExitCode::from(code)
        }
        Err(error) => {
            if json_output {
                println!("{}", json!({"verdict": "ERROR", "error": error}));
            } else {
                eprintln!("ERROR. {error}");
            }
            ExitCode::from(2)
        }
    }
}

async fn run() -> Result<(String, Verdict, Vec<Charge>), String> {
    let (payments, provider) = if env::var("CHAOSYS_DOCKER").as_deref() == Ok("1") {
        ("http://payments:8080", "http://provider:8081")
    } else {
        ("http://127.0.0.1:8080", "http://127.0.0.1:8081")
    };
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|error| error.to_string())?;

    for (name, base) in [("payments", payments), ("provider", provider)] {
        let step = format!("{name} health check");
        let response = expect_status(
            client.get(format!("{base}/health")).send().await,
            StatusCode::OK,
            &step,
        )?;
        let health: Value = response
            .json()
            .await
            .map_err(|error| format!("{step}: {error}"))?;
        if health["ready"] != true || health["service"] != format!("chaosys-{name}") {
            return Err(format!("{step} did not report readiness"));
        }
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("could not generate order key: {error}"))?
        .as_nanos();
    let order = format!("chaosys-{}-{timestamp}", std::process::id());
    let payment = || {
        client
            .post(format!("{payments}/payments"))
            .header("Idempotency-Key", &order)
    };

    let response = expect_status(
        payment().send().await,
        StatusCode::GATEWAY_TIMEOUT,
        "initial payment",
    )?;
    let initial: Value = response
        .json()
        .await
        .map_err(|error| format!("invalid initial payment response: {error}"))?;
    if initial["status"] != "unknown" {
        return Err("the initial payment did not report an unknown outcome".into());
    }

    let before = lookup(&client, provider, &order).await?;
    let [first] = before.as_slice() else {
        return Err("expected one provider charge before retry".into());
    };
    verify_charges(first, &before)?;

    let response = expect_status(payment().send().await, StatusCode::OK, "payment retry")?;
    let retry: Charge = response
        .json()
        .await
        .map_err(|error| format!("invalid retry response: {error}"))?;

    let charges = lookup(&client, provider, &order).await?;
    if !charges.iter().any(|charge| charge.id == first.id) {
        return Err("original charge disappeared from provider records".into());
    }
    let verdict = verify_charges(&retry, &charges)?;
    Ok((order, verdict, charges))
}

async fn lookup(client: &Client, provider: &str, order: &str) -> Result<Vec<Charge>, String> {
    let response = expect_status(
        client
            .get(format!("{provider}/charges/{order}"))
            .send()
            .await,
        StatusCode::OK,
        "provider charge lookup",
    )?;
    let charges: Vec<Charge> = response
        .json()
        .await
        .map_err(|error| format!("invalid provider records: {error}"))?;
    Ok(charges)
}

fn expect_status(
    response: Result<Response, reqwest::Error>,
    expected: StatusCode,
    step: &str,
) -> Result<Response, String> {
    let response = response.map_err(|error| format!("{step} failed: {error}"))?;
    let actual = response.status();
    if actual != expected {
        return Err(format!("{step} returned {actual}, expected {expected}"));
    }
    Ok(response)
}
