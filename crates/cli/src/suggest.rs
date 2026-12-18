use chaosys_core::{
    application::Application,
    faults,
    plan::{self, Plan},
};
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

/// Resolve one destination for both preview and execution. An environment URL
/// must never receive a key stored for a different endpoint.
pub(crate) enum Planner {
    Foundry(crate::ai_config::Profile),
    Environment(String),
    OpenAi(crate::ai_config::Profile),
}

impl Planner {
    pub fn environment_override() -> bool {
        Self::legacy()
            || env::var_os("OPENAI_API_ENDPOINT").is_some()
            || env::var_os("OPENAI_MODEL_NAME").is_some()
    }

    fn legacy() -> bool {
        env::var_os("CHAOSYS_AI_URL").is_some() || env::var_os("CHAOSYS_AI_MODEL").is_some()
    }

    pub fn destination(&self) -> String {
        match self {
            Self::Foundry(profile) | Self::OpenAi(profile) => profile.endpoint.clone(),
            Self::Environment(_) => env::var("CHAOSYS_AI_URL")
                .ok()
                .and_then(|raw| parse_url(&raw).ok())
                .map_or_else(
                    || "Environment override · no valid CHAOSYS_AI_URL".into(),
                    |url| {
                        format!(
                            "Environment override · {}",
                            url.origin().ascii_serialization()
                        )
                    },
                ),
        }
    }

    pub fn load() -> Result<Self, String> {
        if Self::legacy() {
            return Ok(Self::Environment(setting("CHAOSYS_AI_MODEL")?));
        }
        if Self::environment_override() {
            return Ok(Self::OpenAi(crate::ai_config::openai_environment()?));
        }
        crate::ai_config::load()?
            .map(Self::Foundry)
            .ok_or_else(|| "Run chaosys config ai to configure your Foundry deployment.".into())
    }

    pub fn model(&self) -> &str {
        match self {
            Self::Foundry(profile) | Self::OpenAi(profile) => &profile.deployment,
            Self::Environment(model) => model,
        }
    }

    pub fn reasoning(&self) -> Option<&str> {
        match self {
            Self::Foundry(profile) | Self::OpenAi(profile) => profile.reasoning.as_deref(),
            Self::Environment(_) => None,
        }
    }

    pub fn body(&self, mut request: Value) -> Value {
        if !matches!(self, Self::Environment(_)) {
            request["max_completion_tokens"] = json!(4096);
            if let Some(effort) = self.reasoning() {
                request["reasoning_effort"] = json!(effort);
            }
        }
        request
    }

    pub async fn complete(&self, body: Value) -> Result<String, String> {
        let (url, key) = match self {
            Self::OpenAi(profile) => (
                parse_url(&profile.endpoint)?,
                crate::ai_config::environment_key()?,
            ),
            Self::Foundry(profile) => (parse_url(&profile.endpoint)?, profile.key()?),
            Self::Environment(_) => (
                parse_url(&setting("CHAOSYS_AI_URL")?)?,
                setting("CHAOSYS_AI_KEY")?,
            ),
        };
        complete(url, key, body).await
    }
}

pub fn preview(plan: &Plan) -> Result<Value, String> {
    let planner = Planner::load()?;
    Ok(planner.body(request_body(planner.model(), &supported_fault_ids(plan)?)))
}

pub async fn suggest(plan: &Plan) -> Result<Value, String> {
    let planner = Planner::load()?;
    let faults = supported_fault_ids(plan)?;
    let request = planner.body(request_body(planner.model(), &faults));
    let ranked = parse_ranking(&planner.complete(request).await?, &faults)?;
    Ok(json!({ "suggested_experiment_ids": experiment_ids(plan, &ranked) }))
}

pub async fn order_draft(
    plan: &mut Plan,
    graph: &Application,
    preview: bool,
) -> Result<Value, String> {
    plan::encode(plan)?;
    let faults = supported_fault_ids(plan)?;
    let planner = Planner::load()?;
    let request = planner.body(draft_request(planner.model(), &faults, plan, graph));
    if preview {
        return Ok(request);
    }
    let ranked = parse_ranking(&planner.complete(request).await?, &faults)?;
    apply_order(plan, &ranked)?;
    Ok(json!({ "ranked_fault_ids": ranked }))
}

pub(crate) fn apply_order(plan: &mut Plan, ranked: &[String]) -> Result<(), String> {
    let mut draft = plan.clone();
    // Stable sort keeps ties and all unranked experiments in their original order.
    draft.experiments.sort_by_key(|experiment| {
        ranked
            .iter()
            .position(|fault| *fault == experiment.fault)
            .unwrap_or(ranked.len())
    });
    plan::validate(&draft)?;
    *plan = draft;
    Ok(())
}

async fn complete(url: Url, key: String, request: Value) -> Result<String, String> {
    if request.to_string().len() > 16 * 1024 {
        return Err("AI request exceeds 16 KiB. Use offline setup.".into());
    }
    let builder = Client::builder();
    // Linux development environments may use a managed HTTPS gateway.
    // Trust only the system bundle in addition to the embedded WebPKI roots.
    #[cfg(target_os = "linux")]
    let builder = if let Ok(pem) = std::fs::read("/etc/ssl/certs/ca-certificates.crt") {
        reqwest::Certificate::from_pem_bundle(&pem)
            .map_err(|_| "Cannot parse the system CA bundle")?
            .into_iter()
            .fold(builder, reqwest::ClientBuilder::add_root_certificate)
    } else {
        builder
    };
    let client = builder
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(150))
        .build()
        .map_err(|_| "could not create the AI planner client".to_string())?;
    let mut response = client
        .post(url)
        .bearer_auth(key)
        .json(&request)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "AI planner timed out"
            } else if e.is_connect() {
                "AI planner connection failed. Check network and trusted certificates."
            } else {
                "AI planner request failed"
            }
        })?;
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
    Ok(choice.message.content.clone())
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
    chat_body(
        model,
        "Rank the supplied fault IDs for a generic resilience exercise.",
        json!({ "fault_ids": faults }),
    )
}

fn draft_request(model: &str, faults: &[&str], plan: &Plan, graph: &Application) -> Value {
    chat_body(
        model,
        "Prioritize the supplied fault IDs for an HTTP resilience test using the static application counts and verification flags.",
        json!({
            "fault_ids": faults,
            "service_count": graph.services.len(),
            "edge_count": graph.edges.len(),
            "static_route_count": graph.routes.iter().filter(|route| !route.contains(['{', '}'])).count(),
            "has_assertion": plan.experiments.iter().any(|e| e.field.is_some()),
            "trace": plan.experiments.iter().any(|e| e.correlate)
        }),
    )
}

fn chat_body(model: &str, instruction: &str, context: Value) -> Value {
    json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": format!("{instruction} Return only a JSON object with one key, ranked_fault_ids, containing an ordered subset of the supplied IDs. Use each ID at most once.")
            },
            {
                "role": "user",
                "content": context.to_string()
            }
        ]
    })
}

fn parse_ranking(content: &str, allowed: &[&str]) -> Result<Vec<String>, String> {
    let ranking: Ranking = serde_json::from_str(content)
        .map_err(|_| "invalid AI planner fault ranking".to_string())?;
    validate_order(&ranking.ranked_fault_ids, allowed)?;
    Ok(ranking.ranked_fault_ids)
}

pub(crate) fn validate_order(ids: &[String], allowed: &[&str]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for fault in ids {
        if !allowed.contains(&fault.as_str()) || !seen.insert(fault) {
            return Err("AI planner ranking contains an unknown or duplicate fault ID".into());
        }
    }
    Ok(())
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
    fn draft_context_exposes_only_catalog_ids_counts_and_flags() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("compose.yaml"),
            "services: {private-app: {depends_on: [private-db]}, private-db: {}}",
        )
        .unwrap();
        let mut graph = chaosys_core::application::discover(dir.path()).unwrap();
        graph.routes = vec!["/private".into(), "/private/{id}".into()];
        let mut plan = plan::simulator();
        plan.experiments.truncate(1);
        let experiment = &mut plan.experiments[0];
        experiment.id = "private-id".into();
        experiment.path = Some("/private".into());
        experiment.correlate = true;
        experiment.field = Some("/private-field".into());
        experiment.value = Some(json!("private-value"));
        let faults = supported_fault_ids(&plan).unwrap();
        let body = draft_request("deployment", &faults, &plan, &graph);
        assert!(!body.to_string().contains("private"));
        let content = body["messages"][1]["content"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(content).unwrap(),
            json!({
                "fault_ids": [faults::CATALOG[0].id],
                "service_count": 2, "edge_count": 1, "static_route_count": 1,
                "has_assertion": true, "trace": true
            })
        );
    }

    #[test]
    fn draft_order_keeps_all_experiments_and_stable_ties() {
        let mut plan = plan::simulator();
        plan.experiments.truncate(3);
        let mut repeated = plan.experiments[1].clone();
        repeated.id = "another".into();
        plan.experiments.push(repeated);
        let original = plan.experiments.clone();
        apply_order(&mut plan, &[original[1].fault.clone()]).unwrap();
        let expected = [1, 3, 0, 2].map(|i| &original[i]);
        assert_eq!(json!(plan.experiments), json!(expected));
        apply_order(&mut plan, &[]).unwrap();
        assert_eq!(json!(plan.experiments), json!(expected));
    }

    #[test]
    fn invalid_draft_is_never_replaced() {
        let mut plan = plan::simulator();
        plan.version = 0;
        let original = json!(plan);
        let ranked = [plan.experiments[1].fault.clone()];
        assert!(apply_order(&mut plan, &ranked).is_err());
        assert_eq!(json!(plan), original);
    }

    #[test]
    fn requires_https_without_embedded_credentials() {
        assert!(parse_url("https://example.test/v1/chat/completions").is_ok());
        assert!(parse_url("http://example.test/v1/chat/completions").is_err());
        assert!(parse_url("https://user:secret@example.test/v1/chat/completions").is_err());
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    // Call only the internal transport with a loopback URL. The user-facing
    // URL parser still requires HTTPS and rejects embedded credentials.
    #[tokio::test]
    async fn completion_request_and_reply_match_the_chat_contract() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://{}/openai/v1/chat/completions",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let body = json!({"model":"local-test","reasoning_effort":"medium","messages":[]});
        let request = body.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut part = [0; 4096];
            while !buf.ends_with(request.to_string().as_bytes()) {
                let n = socket.read(&mut part).await.unwrap();
                assert!(n > 0 && buf.len() < 8192);
                buf.extend_from_slice(&part[..n]);
            }
            let wire = String::from_utf8(buf).unwrap().to_ascii_lowercase();
            assert!(wire.starts_with("post /openai/v1/chat/completions "));
            assert!(wire.contains("authorization: bearer test-key\r\n"));
            let content = json!({"ranked_fault_ids":["delay"]});
            let reply =
                json!({"choices":[{"message":{"content":content.to_string()}}]}).to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let result = complete(url, "test-key".into(), body).await.unwrap();
        server.await.unwrap();
        assert_eq!(parse_ranking(&result, &["delay"]).unwrap(), ["delay"]);
    }
}
