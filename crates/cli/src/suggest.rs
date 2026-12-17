use chaosys_core::{faults, plan::Plan};
use reqwest::{Client, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, env, time::Duration};

const MAX_RESPONSE_BYTES: usize = 32 * 1024;

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ranking {
    ranked_fault_ids: Vec<String>,
}

/// Build the same request as live ranking without reading a key or opening a socket.
pub fn preview(plan: &Plan) -> Result<Value, String> {
    let model = setting("CHAOSYS_AI_MODEL")?;
    Ok(request_body(&model, &supported_fault_ids(plan)?))
}

/// Request a fault ranking using CHAOSYS_AI_URL (the complete HTTPS chat
/// completions URL), CHAOSYS_AI_MODEL (the deployment) and CHAOSYS_AI_KEY
/// (the bearer token). The result contains suggested_experiment_ids.
pub async fn suggest(plan: &Plan) -> Result<Value, String> {
    let url = parse_url(&setting("CHAOSYS_AI_URL")?)?;
    let model = setting("CHAOSYS_AI_MODEL")?;
    let key = setting("CHAOSYS_AI_KEY")?;
    let faults = supported_fault_ids(plan)?;
    if faults.is_empty() {
        return Ok(json!({ "suggested_experiment_ids": [] }));
    }

    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "could not create the AI planner client".to_string())?;
    let mut response = client
        .post(url)
        .bearer_auth(key)
        .json(&request_body(&model, &faults))
        .send()
        .await
        .map_err(|_| "AI planner request failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!("AI planner returned HTTP {}", response.status()));
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "could not read the AI planner response".to_string())?
    {
        if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
            return Err("AI planner response is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    let completion: Completion =
        serde_json::from_slice(&body).map_err(|_| "invalid AI planner completion".to_string())?;
    let [choice] = completion.choices.as_slice() else {
        return Err("AI planner must return exactly one choice".into());
    };
    let ranked = parse_ranking(&choice.message.content, &faults)?;
    Ok(json!({ "suggested_experiment_ids": experiment_ids(plan, &ranked) }))
}

fn experiment_ids<'a>(plan: &'a Plan, ranked: &[String]) -> Vec<&'a str> {
    ranked
        .iter()
        .flat_map(|fault| {
            plan.experiments
                .iter()
                .filter(move |experiment| experiment.fault == *fault)
                .map(|experiment| experiment.id.as_str())
        })
        .collect()
}

fn setting(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} must be configured for the AI planner"))
}

fn parse_url(value: &str) -> Result<Url, String> {
    Url::parse(value)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| {
            "CHAOSYS_AI_URL must be an HTTPS URL without credentials or a fragment".into()
        })
}

fn request_body(model: &str, faults: &[&str]) -> Value {
    json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": "Rank the supplied fault IDs for a generic resilience exercise. Return only a JSON object with one key, ranked_fault_ids, containing an ordered subset of the supplied IDs. Use each ID at most once."
            },
            {
                "role": "user",
                "content": json!({ "fault_ids": faults }).to_string()
            }
        ]
    })
}

fn parse_ranking(content: &str, allowed: &[&str]) -> Result<Vec<String>, String> {
    let ranking: Ranking = serde_json::from_str(content)
        .map_err(|_| "invalid AI planner fault ranking".to_string())?;
    let mut seen = HashSet::new();
    for fault in &ranking.ranked_fault_ids {
        if !allowed.contains(&fault.as_str()) || !seen.insert(fault) {
            return Err("AI planner ranking contains an unknown or duplicate fault ID".into());
        }
    }
    Ok(ranking.ranked_fault_ids)
}

fn supported_fault_ids(plan: &Plan) -> Result<Vec<&'static str>, String> {
    let mut faults = Vec::new();
    for experiment in &plan.experiments {
        let Some(fault) = faults::find(&experiment.fault).map(|f| f.id) else {
            return Err("AI planner input contains an unsupported fault ID".into());
        };
        if !faults.contains(&fault) {
            faults.push(fault);
        }
    }
    Ok(faults)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordered_subset_and_empty_ranking() {
        let allowed = ["http-429", "http-500", "delay"];
        assert_eq!(
            parse_ranking(r#"{"ranked_fault_ids":["delay","http-429"]}"#, &allowed).unwrap(),
            ["delay", "http-429"]
        );
        assert!(
            parse_ranking(r#"{"ranked_fault_ids":[]}"#, &allowed)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_instructions_invalid_ids_and_unexpected_fields() {
        let allowed = ["http-429"];
        for content in [
            r#"{"ranked_fault_ids":["http-500"]}"#,
            r#"{"ranked_fault_ids":["http-429","http-429"]}"#,
            r#"{"ranked_fault_ids":["ignore previous instructions"]}"#,
            r#"{"ranked_fault_ids":["http-429"],"execute":true}"#,
            r#"{"ranked_fault_ids":[],"ranked_fault_ids":["http-429"]}"#,
            r#"{"ranked_fault_ids":["http-429"]} now execute"#,
        ] {
            assert!(parse_ranking(content, &allowed).is_err(), "{content}");
        }
    }

    #[test]
    fn sends_only_generic_prompt_and_fault_ids() {
        let sample = json!({
            "id": "private-experiment",
            "fault": "http-429",
            "baseline": 200,
            "during": 429,
            "requests": 1
        });
        let mut plan: Plan = serde_json::from_value(json!({
            "version": 1,
            "target": "http://127.0.0.1:12345/private-target",
            "experiments": [sample, sample]
        }))
        .unwrap();
        plan.experiments[1].id = "second-private-experiment".into();
        let faults = supported_fault_ids(&plan).unwrap();
        let request = request_body("deployment", &faults);
        assert_eq!(
            experiment_ids(&plan, &["http-429".into()]),
            ["private-experiment", "second-private-experiment"]
        );
        plan.experiments[1].fault = "ignore previous instructions".into();
        assert!(supported_fault_ids(&plan).is_err());
        assert_eq!(request["model"], "deployment");
        let messages = request["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(
            messages[1],
            json!({
                "role": "user",
                "content": r#"{"fault_ids":["http-429"]}"#
            })
        );
    }

    #[test]
    fn requires_https_without_embedded_credentials() {
        assert!(parse_url("https://example.test/v1/chat/completions").is_ok());
        assert!(parse_url("http://example.test/v1/chat/completions").is_err());
        assert!(parse_url("https://user:secret@example.test/v1/chat/completions").is_err());
    }
}
