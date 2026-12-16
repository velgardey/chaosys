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

#[derive(Debug, Default, Serialize)]
pub struct Inventory {
    pub services: Vec<Service>,
    pub routes: Vec<String>,
    /// True if the selected specification is absent, unsupported, partial
    /// or supplies no inline GET operations to check.
    pub incomplete_routes: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    pub kind: String,
    pub dependencies: Vec<String>,
}

// Only deserialize fields used for discovery. In particular, skip environment
// blocks, server URLs and schema examples, even in diagnostic messages.
#[derive(Deserialize)]
struct Compose {
    services: BTreeMap<String, Definition>,
    include: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Definition {
    image: Option<String>,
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

impl Inventory {
    fn compose(&mut self, project: Compose) {
        let mut incomplete = project.include.is_some();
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
            self.services.push(Service {
                name,
                kind: kind(service.image.as_deref()).into(),
                dependencies,
            });
        }
        if incomplete {
            self.warnings.push("Compose inventory is partial. Includes, merges, extends and dynamic values are ignored.".into());
        }
    }

    fn openapi(&mut self, spec: OpenApi) {
        self.incomplete_routes = true;
        let version: Vec<_> = spec.openapi.split('.').collect();
        if !matches!(version.as_slice(), ["3", minor, patch] if minor.parse::<u32>().is_ok() && patch.parse::<u32>().is_ok())
        {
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
                || path.contains(['?', '#', '$', '\\'])
                || path.chars().any(|c| c.is_control() || c.is_whitespace())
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

pub fn discover(dir: &Path) -> Result<Inventory, String> {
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
        Ok(Some(project)) => inventory.compose(project),
        Ok(None) => inventory.warnings.push("No Compose file found.".into()),
        Err(message) => inventory.warnings.push(message),
    }
    inventory.incomplete_routes = true;
    match first(dir, &["openapi.yaml", "openapi.yml", "openapi.json"]) {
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
