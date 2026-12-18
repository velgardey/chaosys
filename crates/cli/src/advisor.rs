//! AI can propose indexes into a local inventory and a fault ordering. All
//! request paths and service bindings stay local and pass through the wizard.
use crate::suggest::{self, Planner};
use chaosys_core::{
    application::Application,
    faults::CATALOG,
    plan::{self, ComposeBinding},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    dependency: usize,
    route: usize,
    ranked_fault_ids: Vec<String>,
}

pub struct Defaults {
    pub edge: usize,
    pub path: String,
    pub order: Vec<String>,
}

pub struct Advisor {
    planner: Planner,
    paths: Vec<String>,
    edge_count: usize,
    pub body: Value,
}

// Only fixed, broad categories derived locally may reach the model.
pub(crate) fn category(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    for (category, hints) in [
        ("payment", &["pay", "charge", "billing"][..]),
        ("order", &["order", "checkout"]),
        ("inventory", &["stock", "inventory"]),
        ("pricing", &["price", "pricing"]),
        ("identity", &["auth", "session", "user"]),
        ("catalog", &["catalog", "product", "item"]),
        ("monitoring", &["health", "ready", "metrics", "status"]),
    ] {
        if hints.iter().any(|hint| lower.contains(hint)) {
            return category;
        }
    }
    "other"
}

impl Advisor {
    pub fn new(graph: &Application, edges: &[ComposeBinding]) -> Result<Self, String> {
        let planner = Planner::load()?;
        let mut paths = Self::paths(graph);
        if paths.is_empty() {
            paths.push("/".to_owned());
        }
        let evidence = crate::inventory::scan(std::path::Path::new("."))?.summary();
        Ok(Self::from_evidence(planner, edges, paths, evidence))
    }

    pub fn paths(graph: &Application) -> Vec<String> {
        let mut probe = plan::simulator();
        graph
            .routes
            .iter()
            .filter(|path| {
                if !path.starts_with('/') || path.contains(['{', '}']) {
                    return false;
                }
                probe.target = format!("http://127.0.0.1:8000{path}");
                plan::validate(&probe).is_ok()
            })
            .take(64)
            .cloned()
            .collect()
    }

    pub fn from_evidence(
        planner: Planner,
        edges: &[ComposeBinding],
        paths: Vec<String>,
        evidence: Value,
    ) -> Self {
        let dependencies: Vec<_> = edges
            .iter()
            .take(64)
            .enumerate()
            .map(|(i, b)| json!({"index": i, "kind": category(&b.variable)}))
            .collect();
        let routes: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"index": i, "kind": category(p)}))
            .collect();
        let context = json!({
            "repository": evidence,
            "dependencies": dependencies,
            "get_routes": routes,
            "fault_ids": CATALOG.iter().map(|f| f.id).collect::<Vec<_>>()
        });
        let instructions = concat!(
            "Choose the most meaningful business GET and HTTP dependency pair for resilience testing. ",
            "Prefer business data with a checkable example to health probes. ",
            "Use repository hints as uncertain evidence. Prioritize delay for timeout or retry paths, ",
            "unavailable dependencies for fallback paths, and missing fields for data integrity. ",
            "Return only JSON with integer dependency and route ",
            "indexes from the given lists and ranked_fault_ids, a nonempty ordered subset of the supplied ",
            "fault IDs without duplicates. No other keys."
        );
        let mut body = planner.body(json!({
            "model": planner.model(),
            "messages": [
                {"role": "system", "content": instructions},
                {"role": "user", "content": context.to_string()}
            ]
        }));
        // Constrain field names at generation time on OpenAI v1. Local
        // validation still owns index bounds, uniqueness and fault membership.
        if !matches!(planner, Planner::Environment(_)) {
            body["response_format"] = json!({
                "type":"json_schema",
                "json_schema":{"name":"setup_proposal","strict":true,"schema":{
                    "type":"object","additionalProperties":false,
                    "required":["dependency","route","ranked_fault_ids"],
                    "properties":{
                        "dependency":{"type":"integer"},
                        "route":{"type":"integer"},
                        "ranked_fault_ids":{"type":"array","items":{"type":"string","enum":context["fault_ids"]}}
                    }
                }}
            });
        }
        Self {
            planner,
            paths,
            edge_count: edges.len().min(64),
            body,
        }
    }

    pub fn destination(&self) -> String {
        self.planner.destination()
    }

    pub async fn propose(self) -> Result<Defaults, String> {
        let answer = self.planner.complete(self.body).await?;
        parse(&answer, self.edge_count, &self.paths)
    }
}

fn parse(content: &str, edge_count: usize, paths: &[String]) -> Result<Defaults, String> {
    let response: Proposal = serde_json::from_str(content)
        .map_err(|_| "Invalid setup response. Use chaosys setup for offline configuration.")?;
    if response.dependency >= edge_count
        || response.route >= paths.len()
        || response.ranked_fault_ids.is_empty()
    {
        return Err("Planner proposed an unavailable dependency, route or empty ranking.".into());
    }
    let allowed = CATALOG.iter().map(|f| f.id).collect::<Vec<_>>();
    suggest::validate_order(&response.ranked_fault_ids, &allowed)?;
    Ok(Defaults {
        edge: response.dependency,
        path: paths[response.route].clone(),
        order: response.ranked_fault_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_local_indexes_and_catalog_ids() {
        let paths = ["/catalog".to_owned()];
        let mut data = json!({"dependency":1,"route":0,"ranked_fault_ids":["delay"]});
        let defaults = parse(&data.to_string(), 2, &paths).unwrap();
        assert_eq!(defaults.path, "/catalog");
        assert_eq!(defaults.edge, 1);
        for (key, value) in [
            ("dependency", json!(2)),
            ("route", json!(1)),
            ("route", json!("https://example.com")),
            ("ranked_fault_ids", json!(["delay", "delay"])),
            ("ranked_fault_ids", json!(["unknown"])),
            ("ranked_fault_ids", json!([])),
        ] {
            let mut bad = data.clone();
            bad[key] = value;
            assert!(parse(&bad.to_string(), 2, &paths).is_err());
        }
        data["execute"] = json!(true);
        assert!(parse(&data.to_string(), 2, &paths).is_err());
    }
}
