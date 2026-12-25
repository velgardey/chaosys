//! Pure checks for two fixed lab protocols. Runtime adapters collect measurements
//! and own cleanup. Matching the protocol says nothing about evidence provenance.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Serialize)]
pub struct Assessment {
    pub verdict: &'static str,
    pub phases: [&'static str; 4],
    pub observations: Value,
    pub failures: Vec<&'static str>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sentinel {
    members: u32,
    required: u32,
    usable: [u32; 4],
    quorum: [bool; 4],
    replicated: [bool; 4],
    cleaned: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pods {
    endpoints: [u32; 4],
    responders: [u32; 4],
    attempts: [u32; 4],
    successes: [u32; 4],
    concurrency: u32,
    control: [bool; 4],
    cleaned: bool,
}

fn parse<T: DeserializeOwned>(input: &[u8]) -> Result<T, String> {
    serde_json::from_slice(input)
        .map_err(|_| "Expected one complete four-phase JSON measurement for this lab.".into())
}

pub fn evaluate(lab: &str, input: &[u8]) -> Result<Assessment, String> {
    let mut failures = Vec::new();
    let mut require = |condition: bool, reason| {
        if !condition {
            failures.push(reason);
        }
    };
    let (phases, observations, cleaned) = match lab {
        "quorum" => {
            let s: Sentinel = parse(input)?;
            require(
                s.members == 3 && s.required == 2,
                "Expected three Sentinels with quorum two",
            );
            require(
                s.usable == [3, 2, 1, 3],
                "Expected usable Sentinel counts 3 → 2 → 1 → 3",
            );
            require(
                s.quorum == [true, true, false, true],
                "Expected quorum loss only with two Sentinels down",
            );
            require(
                s.replicated == [true; 4],
                "A synthetic write failed to reach the replica",
            );
            (
                ["baseline", "one_down", "two_down", "recovery"],
                serde_json::json!(s),
                s.cleaned,
            )
        }
        "pods" => {
            let p: Pods = parse(input)?;
            require(
                p.endpoints == [3, 2, 0, 3],
                "Expected ready endpoints 3 → 2 → 0 → 3",
            );
            require(
                p.responders == p.endpoints,
                "Distinct responding pods differ from ready endpoints",
            );
            require(
                p.control == [true; 4],
                "Independent control service unavailable",
            );
            require(
                p.concurrency == 12 && p.attempts == [120; 4],
                "Expected 120 requests per phase at concurrency 12",
            );
            require(
                p.successes == [120, 120, 0, 120],
                "Expected HTTP success except during complete endpoint loss",
            );
            (
                ["baseline", "reduced", "unavailable", "recovery"],
                serde_json::json!(p),
                p.cleaned,
            )
        }
        _ => return Err("Choose verify quorum or verify pods.".into()),
    };
    require(cleaned, "Lab cleanup was not confirmed");
    Ok(Assessment {
        verdict: if failures.is_empty() { "PASS" } else { "FAIL" },
        phases,
        observations,
        failures,
    })
}
