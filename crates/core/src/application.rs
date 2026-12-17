//! A static graph of declared dependencies and inferred local connections.
//! No environment expansion, Docker access or runtime health claims.
use crate::discovery;
use serde::Serialize;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Serialize)]
pub struct Application {
    pub version: u32,
    pub services: Vec<Service>,
    pub connections: Vec<discovery::Connection>,
    pub incomplete_routes: bool,
    pub edges: Vec<Edge>,
    pub routes: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Service {
    pub name: String,
    pub kind: String,
    pub dependencies: Vec<String>,
    /// Container targets, independent of host publishing.
    pub ports: Vec<u16>,
    /// An enabled healthcheck is declared in this file.
    pub healthcheck: bool,
    /// Common fixture preparation steps. The strict importer is authoritative.
    pub fixture_changes: Vec<&'static str>,
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub source: String,
}

fn target(value: &Value) -> Option<u16> {
    if value.is_mapping() {
        if value
            .get("protocol")
            .is_some_and(|v| v.as_str() != Some("tcp"))
        {
            return None;
        }
        return number(value.get("target")?);
    }
    if let Some(short) = value.as_str() {
        if short.contains('$') {
            return None;
        }
        let short = short.strip_suffix("/tcp").unwrap_or(short);
        return decimal(short.rsplit(':').next()?);
    }
    number(value)
}

fn decimal(text: &str) -> Option<u16> {
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
        .filter(|p| *p != 0)
}

fn number(value: &Value) -> Option<u16> {
    match value {
        Value::String(s) => decimal(s),
        Value::Number(n) => decimal(&n.to_string()),
        _ => None,
    }
}

pub(crate) fn connection_name(name: &str) -> bool {
    name.len() <= 96
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && matches!(
            name.rsplit('_').next(),
            Some(
                "DBHOST"
                    | "REDIS"
                    | "HOST"
                    | "URL"
                    | "URI"
                    | "DSN"
                    | "ENDPOINT"
                    | "ADDR"
                    | "ADDRESS"
            )
        )
        && ![
            "PASS",
            "SECRET",
            "TOKEN",
            "KEY",
            "CREDENTIAL",
            "AUTH",
            "COOKIE",
        ]
        .iter()
        .any(|s| name.contains(s))
}

pub fn discover(dir: &Path) -> Result<Application, String> {
    let mut details = BTreeMap::new();
    let mut warnings = BTreeSet::new();
    let mut inventory = discovery::discover_with(dir, |project| {
        for (name, service) in &project.services {
            if service.env_file.is_some() || service.environment.is_some() {
                warnings.insert("Only static local connection variables are inspected. Environment files and interpolation are ignored.");
            }
            let mut ports = BTreeSet::new();
            for block in [&service.ports, &service.expose].into_iter().flatten() {
                let Some(entries) = block.as_sequence() else {
                    warnings.insert("Expected a list of container ports.");
                    continue;
                };
                for entry in entries {
                    if let Some(port) = target(entry) {
                        ports.insert(port);
                    } else {
                        warnings.insert("Skipped unsupported ports. Only static individual TCP targets are listed.");
                    }
                }
            }
            let healthcheck = service.healthcheck.as_ref().is_some_and(|check| {
                if !check.is_mapping()
                    || check.get("disable").is_some_and(|v| v.as_bool().is_none())
                {
                    warnings.insert("Skipped unsupported healthcheck declarations.");
                    return false;
                }
                check.get("disable").and_then(Value::as_bool) != Some(true)
                    && check
                        .get("test")
                        .and_then(|test| test.get(0))
                        .and_then(Value::as_str)
                        != Some("NONE")
            });
            let mut changes = Vec::new();
            if service.build.is_some() {
                changes.push("Build a trusted image separately and set image.");
            }
            if service.env_file.is_some() {
                changes.push("Replace env_file with literal synthetic settings.");
            }
            if service.volumes.is_some() {
                changes.push("Remove mounts and seed disposable data.");
            }
            if service.command.is_some() {
                changes.push("Use an image with a reviewed default command.");
            }
            if service.network_mode.is_some() {
                changes.push("Omit network_mode and use the isolated network.");
            }
            if service.healthcheck.is_some() {
                changes.push("Define health checks in the image instead of Compose.");
            }
            details.insert(
                name.clone(),
                (ports.into_iter().collect(), healthcheck, changes),
            );
        }
    })?;
    let mut services = Vec::new();
    let mut edges = BTreeSet::new();
    let names: BTreeSet<_> = inventory.services.iter().map(|s| s.name.as_str()).collect();
    for service in &inventory.services {
        let (ports, healthcheck, fixture_changes) =
            details.remove(&service.name).unwrap_or_default();
        services.push(Service {
            name: service.name.clone(),
            kind: service.kind.clone(),
            dependencies: service.dependencies.clone(),
            ports,
            healthcheck,
            fixture_changes,
        });
        for dep in &service.dependencies {
            if names.contains(dep.as_str()) {
                edges.insert(Edge {
                    from: service.name.clone(),
                    to: dep.clone(),
                    source: "depends_on".into(),
                });
            } else {
                warnings.insert("Skipped dependencies on undeclared services.");
            }
        }
    }
    inventory.connections.retain(|connection| {
        if connection_name(&connection.environment) {
            edges.insert(Edge {
                from: connection.source.clone(),
                to: connection.target.clone(),
                source: connection.environment.clone(),
            });
            true
        } else {
            warnings.insert("Skipped sensitive or unrecognized connection variable names.");
            false
        }
    });
    Ok(Application {
        version: 1,
        connections: inventory.connections,
        incomplete_routes: inventory.incomplete_routes,
        services,
        edges: edges.into_iter().collect(),
        routes: inventory.routes,
        warnings: inventory
            .warnings
            .into_iter()
            .chain(warnings.into_iter().map(String::from))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn static_graph_keeps_only_local_hints_and_container_ports() {
        let dir = std::env::temp_dir().join(format!("chaosys-graph-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("compose.yaml"),
            r#"
services:
  web:
    depends_on: {db: {condition: service_healthy}, missing: {}}
    environment:
      - DATABASE_URL=postgres://user:private@db:5432/private
      - CACHE_HOST=cache
      - API_TOKEN_URL=http://cache
      - OTHER_URL=http://${private}
    ports: ['127.0.0.1:2000:80/tcp', {target: 443, published: '9000'}, '${private}:99', '50/udp']
    expose: [80, '100']
    healthcheck: {test: [CMD, private]}
  db:
    image: registry/private/postgres:16
    healthcheck: {disable: true}
  cache:
    image: redis
    healthcheck: {test: [NONE]}
"#,
        )
        .unwrap();
        fs::write(
            dir.join("openapi.yaml"),
            r#"
openapi: 3.1.0
paths:
  /users/{id}: {get: {}}
  /user:private@host: {get: {}}
"#,
        )
        .unwrap();
        let graph = discover(&dir).unwrap();
        let json = serde_json::to_string(&graph).unwrap();
        assert_eq!(
            json,
            serde_json::to_string(&discover(&dir).unwrap()).unwrap()
        );
        fs::write(dir.join("compose.yaml"), vec![b'a'; 256 * 1024 + 1]).unwrap();
        let oversized = discover(&dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(oversized.warnings.iter().any(|w| w.contains("256 KiB")));
        assert_eq!(graph.version, 1);
        assert_eq!(graph.services[0].kind, "redis");
        assert_eq!(graph.services[1].kind, "postgres");
        assert!(!graph.services[0].healthcheck && !graph.services[1].healthcheck);
        assert_eq!(graph.services[2].ports, [80, 100, 443]);
        assert!(graph.services[2].healthcheck);
        assert_eq!(graph.services[2].dependencies, ["db", "missing"]);
        assert_eq!(graph.connections.len(), 2);
        assert_eq!(
            graph
                .edges
                .iter()
                .map(|e| (e.from.as_str(), e.to.as_str(), e.source.as_str()))
                .collect::<Vec<_>>(),
            [
                ("web", "cache", "CACHE_HOST"),
                ("web", "db", "DATABASE_URL"),
                ("web", "db", "depends_on")
            ]
        );
        assert_eq!(graph.routes, ["/users/{id}"]);
        assert!(graph.incomplete_routes);
        for sensitive in [
            "private",
            "API_TOKEN",
            "2000",
            "9000",
            "5432",
            "postgres://",
        ] {
            assert!(!json.contains(sensitive));
        }
    }
}
