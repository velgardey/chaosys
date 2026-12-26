//! Offline inventory only. No environment expansion, reference resolution or requests.
//! Reads the first conventional local file per format (256 KiB each).
//! Image basenames are hints. Compose overrides and inherited properties are
//! omitted. Routes describe inline GET operations under OpenAPI paths only.
//! This does not validate operation schemas or establish runtime coverage.
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, IgnoredAny, MapAccess, Visitor},
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
};

const MAX_BYTES: u64 = 256 * 1024;
const OPENAPI_FILES: &[&str] = &["openapi.yaml", "openapi.yml", "openapi.json"];

#[derive(Clone, Debug, Default, Serialize)]
pub struct Inventory {
    pub services: Vec<Service>,
    pub connections: Vec<Connection>,
    pub routes: Vec<String>,
    /// True if the selected specification is absent, unsupported, partial
    /// or supplies no inline GET operations to check.
    pub incomplete_routes: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Connection {
    pub source: String,
    pub target: String,
    pub environment: String,
    pub protocol: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    pub kind: String,
    pub dependencies: Vec<String>,
}

// Read static metadata only. Never include raw definitions in diagnostics.
#[derive(Deserialize)]
pub(crate) struct Compose {
    pub services: BTreeMap<String, Definition>,
    include: Option<IgnoredAny>,
}

#[derive(Deserialize)]
pub(crate) struct Definition {
    pub ports: Option<serde_yaml::Value>,
    pub expose: Option<serde_yaml::Value>,
    pub healthcheck: Option<serde_yaml::Value>,
    pub env_file: Option<IgnoredAny>,
    pub volumes: Option<IgnoredAny>,
    pub build: Option<IgnoredAny>,
    pub command: Option<IgnoredAny>,
    pub network_mode: Option<IgnoredAny>,
    image: Option<String>,
    pub environment: Option<serde_yaml::Value>,
    depends_on: Option<Dependencies>,
    #[serde(rename = "<<")]
    merge: Option<IgnoredAny>,
    extends: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Dependencies {
    Short(Vec<String>),
    Long(BTreeMap<String, IgnoredAny>),
}

#[derive(Deserialize)]
struct OpenApi {
    openapi: String,
    #[serde(deserialize_with = "unique_paths")]
    paths: BTreeMap<String, PathItem>,
}

// Duplicate keys would allow a second path item to hide an earlier GET.
fn unique_paths<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, PathItem>, D::Error> {
    struct Paths;

    impl<'de> Visitor<'de> for Paths {
        type Value = BTreeMap<String, PathItem>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique OpenAPI paths")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut paths = BTreeMap::new();
            while let Some((key, item)) = map.next_entry()? {
                if paths.insert(key, item).is_some() {
                    return Err(de::Error::custom("duplicate path"));
                }
            }
            Ok(paths)
        }
    }
    input.deserialize_map(Paths)
}

#[derive(Deserialize)]
struct PathItem {
    #[serde(default, deserialize_with = "operation")]
    get: Option<BTreeMap<String, IgnoredAny>>,
    #[serde(rename = "$ref")]
    reference: Option<IgnoredAny>,
    #[serde(rename = "<<")]
    merge: Option<IgnoredAny>,
    #[serde(rename = "GET")]
    uppercase: Option<IgnoredAny>,
}

// A missing operation is normal. An explicit null is malformed.
fn operation<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<BTreeMap<String, IgnoredAny>>, D::Error> {
    BTreeMap::deserialize(input).map(Some)
}

fn first<T: serde::de::DeserializeOwned>(dir: &Path, names: &[&str]) -> Result<Option<T>, String> {
    for name in names {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Ok(meta) if meta.is_file() => {}
            _ => return Err(format!("cannot inspect {name} as a regular local file")),
        }
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|_| format!("cannot read {name}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!("{name} exceeds 256 KiB"));
        }
        let document = if name.ends_with(".json") {
            serde_json::from_slice(&bytes).ok()
        } else {
            serde_yaml::from_slice(&bytes).ok()
        };
        return document
            .map(Some)
            .ok_or_else(|| format!("invalid or unsupported document in {name}"));
    }
    Ok(None)
}

fn kind(image: Option<&str>) -> &'static str {
    let Some(image) = image.filter(|s| !s.contains('$')) else {
        return "unknown";
    };
    let basename = image.rsplit('/').next().unwrap_or_default();
    match basename.split([':', '@']).next().unwrap_or_default() {
        "postgres" | "postgresql" => "postgres",
        "redis" | "redis-stack" | "redis-stack-server" => "redis",
        "valkey" => "valkey",
        "mysql" => "mysql",
        "mongo" | "mongodb" => "mongodb",
        "kafka" | "cp-kafka" => "kafka",
        "rabbitmq" => "rabbitmq",
        _ => "unknown",
    }
}

fn static_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn public_route(path: &str) -> bool {
    path.len() <= 512
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-{}~".contains(&b))
}

impl Inventory {
    fn compose(&mut self, project: Compose) {
        let mut incomplete = project.include.is_some();
        let names: std::collections::BTreeSet<_> = project
            .services
            .keys()
            .filter(|n| static_name(n))
            .cloned()
            .collect();
        for (name, service) in project.services {
            if !static_name(&name) {
                incomplete = true;
                continue;
            }
            incomplete |= service.merge.is_some()
                || service.extends.is_some()
                || service.image.as_ref().is_some_and(|s| s.contains('$'));
            let mut dependencies = match service.depends_on {
                Some(Dependencies::Short(names)) => names,
                Some(Dependencies::Long(entries)) => entries.into_keys().collect(),
                None => Vec::new(),
            };
            dependencies.retain(|dep| {
                let valid = static_name(dep);
                incomplete |= !valid;
                valid
            });
            dependencies.sort();
            dependencies.dedup();
            let entries: Vec<(String, String)> = match service.environment {
                Some(serde_yaml::Value::Mapping(map)) => map
                    .into_iter()
                    .filter_map(|(k, v)| Some((k.as_str()?.to_owned(), v.as_str()?.to_owned())))
                    .collect(),
                Some(serde_yaml::Value::Sequence(list)) => list
                    .into_iter()
                    .filter_map(|v| {
                        let s = v.as_str()?;
                        let (k, v) = s.split_once('=')?;
                        Some((k.to_owned(), v.to_owned()))
                    })
                    .collect(),
                _ => vec![],
            };
            for (key, value) in entries {
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                    || value.contains('$')
                {
                    continue;
                }
                let parsed = ["http", "https", "redis", "postgres", "postgresql"]
                    .into_iter()
                    .find_map(|scheme| {
                        let rest = value.strip_prefix(&format!("{scheme}://"))?;
                        let authority = rest.split(['/', '?', '#']).next()?;
                        let host = authority.rsplit('@').next()?.split(':').next()?;
                        Some((host, scheme))
                    })
                    .or_else(|| {
                        if key.ends_with("_HOST") || key.ends_with("_DBHOST") {
                            Some((value.as_str(), "host"))
                        } else {
                            None
                        }
                    });
                if let Some((target, protocol)) = parsed.filter(|(host, _)| names.contains(*host)) {
                    self.connections.push(Connection {
                        source: name.clone(),
                        target: target.into(),
                        environment: key,
                        protocol: protocol.into(),
                    });
                }
            }
            self.services.push(Service {
                name,
                kind: kind(service.image.as_deref()).into(),
                dependencies,
            });
        }
        self.connections.sort();
        self.connections.dedup();
        if incomplete {
            self.warnings.push("Compose inventory is partial. Includes, merges, extends and dynamic values are ignored.".into());
        }
    }

    fn openapi(&mut self, spec: OpenApi) {
        self.incomplete_routes = true;
        if !openapi_v3(&spec.openapi) {
            self.warnings.push("Only OpenAPI 3.x is supported.".into());
            return;
        }
        let mut skipped = false;
        for (path, item) in spec.paths {
            if item.reference.is_some() || item.merge.is_some() {
                skipped = true;
                continue;
            }
            skipped |= item.uppercase.is_some();
            let Some(get) = item.get else { continue };
            if get.contains_key("$ref")
                || !path.starts_with('/')
                || path.starts_with("//")
                || !public_route(&path)
            {
                skipped = true;
                continue;
            }
            self.routes.push(path);
        }
        self.incomplete_routes = skipped || self.routes.is_empty();
        if self.routes.is_empty() {
            self.warnings
                .push("No inline OpenAPI GET routes discovered.".into());
        }
        if skipped {
            self.warnings.push(
                "OpenAPI inventory is partial. Skipped references, merges or unsupported paths."
                    .into(),
            );
        }
    }
}

fn openapi_v3(version: &str) -> bool {
    let parts: Vec<_> = version.split('.').collect();
    matches!(parts.as_slice(), ["3", minor, patch] if minor.parse::<u32>().is_ok() && patch.parse::<u32>().is_ok())
}

/// Read inline contract examples using the same file selection and size limit
/// as route discovery. The document may contain secrets. Keep it local.
pub fn openapi_document(dir: &Path) -> Option<serde_json::Value> {
    let doc: serde_json::Value = first(dir, OPENAPI_FILES).ok()??;
    openapi_v3(doc["openapi"].as_str()?).then_some(doc)
}

pub fn discover(dir: &Path) -> Result<Inventory, String> {
    discover_with(dir, |_| {})
}

pub(crate) fn discover_with(
    dir: &Path,
    inspect: impl FnOnce(&Compose),
) -> Result<Inventory, String> {
    if !dir.is_dir() {
        return Err("discovery requires a local directory".into());
    }
    let mut inventory = Inventory::default();
    match first(
        dir,
        &[
            "compose.yaml",
            "compose.yml",
            "docker-compose.yaml",
            "docker-compose.yml",
        ],
    ) {
        Ok(Some(project)) => {
            inspect(&project);
            inventory.compose(project);
        }
        Ok(None) => inventory.warnings.push("No Compose file found.".into()),
        Err(message) => inventory.warnings.push(message),
    }
    inventory.incomplete_routes = true;
    match first(dir, OPENAPI_FILES) {
        Ok(Some(spec)) => inventory.openapi(spec),
        Ok(None) => inventory.warnings.push("No OpenAPI file found.".into()),
        Err(message) => inventory.warnings.push(message),
    }
    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_inventory_is_sorted_and_omits_sensitive_fields() {
        let mut inventory = Inventory::default();
        inventory.compose(
            serde_yaml::from_str(
                r#"
services:
  db:
    image: registry:5000/team/postgres:16@sha256:123
    environment: {PASSWORD: sensitive}
  api:
    image: ${sensitive}
    depends_on: [db, cache, db]
  cache:
    image: redis@sha256:123
    depends_on:
      db: {condition: service_healthy}
"#,
            )
            .unwrap(),
        );
        assert_eq!(inventory.services[0].name, "api");
        assert_eq!(inventory.services[0].kind, "unknown");
        assert_eq!(inventory.services[0].dependencies, ["cache", "db"]);
        assert_eq!(inventory.services[1].kind, "redis");
        assert_eq!(inventory.services[1].dependencies, ["db"]);
        assert_eq!(inventory.services[2].kind, "postgres");
        assert!(
            !serde_json::to_string(&inventory)
                .unwrap()
                .contains("sensitive")
        );
    }

    #[test]
    fn connections_are_static_and_redacted() {
        let mut inventory = Inventory::default();
        inventory.compose(
            serde_yaml::from_str(
                r#"
services:
  api:
    environment:
      DATABASE_URL: postgres://user:secret@db:5432/app
      CACHE_HOST: cache
      EXTERNAL: https://example.com/path
      DYNAMIC: redis://${CACHE_HOST}
  worker:
    environment:
      - CACHE_URL=redis://cache:6379
      - API_URL=http://api:8080
  db: {image: postgres}
  cache: {image: redis}
"#,
            )
            .unwrap(),
        );
        assert_eq!(inventory.connections.len(), 4);
        let serialized = serde_json::to_string(&inventory).unwrap();
        for secret in ["secret", "user", "6379", "example.com", "${CACHE_HOST}"] {
            assert!(!serialized.contains(secret));
        }
        assert_eq!(inventory.connections[0].target, "cache");
    }

    #[test]
    fn only_inline_get_templates_are_listed() {
        let mut inventory = Inventory::default();
        inventory.openapi(
            serde_yaml::from_str(
                r#"
openapi: 3.1.0
paths:
  /orders/{id}:
    get: {}
  /write:
    post: {}
  /external:
    $ref: https://example.invalid/spec
  /health:
    get: {}
  /query?key=secret:
    get: {}
"#,
            )
            .unwrap(),
        );
        assert_eq!(inventory.routes, ["/health", "/orders/{id}"]);
        assert_eq!(inventory.warnings.len(), 1);
        assert!(inventory.incomplete_routes);
    }

    #[test]
    fn partial_discovery_with_missing_and_oversized_files() {
        let dir = std::env::temp_dir().join(format!("chaosys-discovery-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let empty = discover(&dir).unwrap();
        assert_eq!(empty.warnings.len(), 2);
        assert!(empty.incomplete_routes);
        fs::write(dir.join("compose.yml"), vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        fs::write(
            dir.join("openapi.json"),
            r#"{"openapi":"3.0.3","paths":{"/test":{"get":{}}}}"#,
        )
        .unwrap();
        let inventory = discover(&dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(inventory.routes, ["/test"]);
        assert!(!inventory.incomplete_routes);
        assert!(inventory.warnings[0].contains("256 KiB"));
    }

    #[test]
    fn malformed_or_unsupported_documents_are_rejected_or_flagged() {
        for input in [
            "openapi: 3.0.0",
            "openapi: 3.0.0\npaths: {/a: {get: null}}",
            "openapi: 3.0.0\npaths: {/a: {get: {}}, /a: {post: {}}}",
        ] {
            assert!(serde_yaml::from_str::<OpenApi>(input).is_err(), "{input}");
        }
        for input in [
            "openapi: 3.invalid\npaths: {/a: {get: {}}}",
            "openapi: 3.0.0\npaths: {}",
            "openapi: 3.0.0\npaths: {/a: {GET: {}}}",
        ] {
            let mut inventory = Inventory::default();
            inventory.openapi(serde_yaml::from_str(input).unwrap());
            assert!(inventory.routes.is_empty());
            assert!(!inventory.warnings.is_empty());
            assert!(inventory.incomplete_routes);
        }
    }
}
