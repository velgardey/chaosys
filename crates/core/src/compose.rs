//! Import the static subset of Compose used by isolated two-service labs.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, path::Path};

const FILE_NAMES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
const CLI_SERVICE: &str = "chaosys-cli";
const MAX_COMPOSE_BYTES: u64 = 256 * 1024;

pub struct Prepared {
    pub document: Value,
    pub app: String,
    pub dependency: String,
    pub variable: String,
    pub upstream: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    services: BTreeMap<String, Service>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    image: String,
    #[serde(default)]
    environment: Option<Environment>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    expose: Vec<serde_yaml::Value>,
    #[serde(default)]
    ports: Vec<Port>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Environment {
    Map(BTreeMap<String, serde_yaml::Value>),
    List(Vec<String>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Port {
    Number(u16),
    Short(String),
    Long(LongPort),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LongPort {
    target: u16,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default, deserialize_with = "published_port")]
    published: Option<u16>,
    #[serde(default)]
    host_ip: Option<std::net::IpAddr>,
    #[serde(default, rename = "mode")]
    _mode: Option<String>,
    #[serde(default, rename = "app_protocol")]
    _app_protocol: Option<String>,
    #[serde(default, rename = "name")]
    _name: Option<String>,
}

struct Lab {
    services: BTreeMap<String, Service>,
    environments: BTreeMap<String, BTreeMap<String, String>>,
    app: String,
    dependency: String,
    variable: String,
    upstream: String,
    trailing_slash: bool,
}

fn positive_port(value: &str) -> Option<u16> {
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        value.parse().ok().filter(|port| *port > 0)
    } else {
        None
    }
}

fn published_port<'de, D>(deserializer: D) -> Result<Option<u16>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_yaml::Value::deserialize(deserializer)?;
    let port = match value {
        serde_yaml::Value::Number(number) => positive_port(&number.to_string()),
        serde_yaml::Value::String(value) => positive_port(&value),
        _ => None,
    };
    port.map(Some)
        .ok_or_else(|| serde::de::Error::custom("published port must be a static positive port"))
}

fn static_host(value: &str) -> bool {
    if let Some(address) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        address.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        value.parse::<std::net::Ipv4Addr>().is_ok()
    }
}

fn port_spec(value: &str) -> Result<Option<u16>, String> {
    let (value, protocol) = value.rsplit_once('/').unwrap_or((value, "tcp"));
    let mut parts = value.rsplitn(3, ':');
    let port = parts.next().and_then(positive_port);
    let valid_published = parts
        .next()
        .is_none_or(|part| positive_port(part).is_some());
    let valid_host = parts.next().is_none_or(static_host);
    let port = port.filter(|_| valid_published && valid_host).ok_or(
        "Compose port declarations must use static single ports and numeric host addresses.",
    )?;
    match protocol {
        "tcp" => Ok(Some(port)),
        "udp" => Ok(None),
        _ => Err("Compose port protocol must be tcp or udp.".into()),
    }
}

impl Service {
    fn tcp_ports(&self) -> Result<Vec<u16>, String> {
        let mut ports = Vec::new();
        for expose in &self.expose {
            let port = match expose {
                serde_yaml::Value::Number(number) => port_spec(&number.to_string())?,
                serde_yaml::Value::String(value) if !value.contains(':') => port_spec(value)?,
                _ => return Err("Compose expose must declare static container ports.".into()),
            };
            ports.extend(port);
        }
        for port in &self.ports {
            let port = match port {
                Port::Number(port) => port_spec(&port.to_string())?,
                Port::Short(port) => port_spec(port)?,
                Port::Long(port) => {
                    if port.host_ip.is_some() && port.published.is_none() {
                        return Err("Compose host IP requires a static published port.".into());
                    }
                    match port.protocol.as_deref().unwrap_or("tcp") {
                        "tcp" if port.target > 0 => Some(port.target),
                        "udp" if port.target > 0 => None,
                        _ => {
                            return Err(
                                "Compose port must declare a positive TCP or UDP target.".into()
                            );
                        }
                    }
                }
            };
            ports.extend(port);
        }
        ports.sort_unstable();
        ports.dedup();
        Ok(ports)
    }

    fn static_environment(&self) -> Result<BTreeMap<String, String>, String> {
        let mut entries = BTreeMap::new();
        let mut insert = |key: &str, value: String| -> Result<(), String> {
            let upper = key.to_ascii_uppercase();
            let sensitive = upper.split('_').any(|part| {
                matches!(
                    part,
                    "PASSWORD" | "PASSWD" | "SECRET" | "TOKEN" | "CREDENTIAL" | "CREDENTIALS"
                )
            }) || upper.ends_with("_KEY");
            let runtime = [
                "LD_", "DYLD_", "PYTHON", "RUBY", "BASH_", "DOCKER_", "COMPOSE_", "JAVA_",
            ]
            .iter()
            .any(|prefix| upper.starts_with(prefix))
                || matches!(
                    upper.as_str(),
                    "PATH" | "ENV" | "NODE_OPTIONS" | "NODE_PATH" | "PERL5OPT" | "PERL5LIB"
                );
            if !valid_env_key(key)
                || sensitive
                || runtime
                || value.contains('$')
                || value.chars().any(char::is_control)
                || entries.insert(key.to_string(), value).is_some()
            {
                return Err(
                    "Compose environment must contain unique, literal fixture settings.".into(),
                );
            }
            Ok(())
        };
        match &self.environment {
            None => {}
            Some(Environment::Map(map)) => {
                for (key, value) in map {
                    let value =
                        match value {
                            serde_yaml::Value::String(value) => value.clone(),
                            serde_yaml::Value::Number(number) => number.to_string(),
                            _ => return Err(
                                "Compose environment values must be literal strings or numbers."
                                    .into(),
                            ),
                        };
                    insert(key, value)?;
                }
            }
            Some(Environment::List(list)) => {
                for item in list {
                    let (key, value) = item
                        .split_once('=')
                        .ok_or("Compose environment entries must provide literal values.")?;
                    insert(key, value.to_string())?;
                }
            }
        }
        Ok(entries)
    }
}

fn valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn valid_service_name(name: &str) -> bool {
    let label_char = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    !matches!(name, CLI_SERVICE | "localhost")
        && !name.bytes().all(|byte| byte.is_ascii_digit())
        && !name.strip_prefix("0x").is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        && name.len() <= 63
        && name.bytes().next().is_some_and(label_char)
        && name.bytes().last().is_some_and(label_char)
        && name.bytes().all(|byte| label_char(byte) || byte == b'-')
}

fn edge(value: &str) -> Option<(&str, u16, bool)> {
    let address = value.strip_prefix("http://")?;
    let host_port = address.strip_suffix('/').unwrap_or(address);
    let (host, port) = host_port.split_once(':')?;
    Some((host, positive_port(port)?, address.ends_with('/')))
}

fn read_lab(dir: &Path) -> Result<Lab, String> {
    let mut path = None;
    for name in FILE_NAMES {
        let candidate = dir.join(name);
        match fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.is_file() && path.is_none() => path = Some(candidate),
            Ok(_) => {
                return Err("Use exactly one regular Compose file in the lab directory.".into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Could not inspect the local Compose file.".into()),
        }
    }
    let path = path.ok_or("Could not find a local Compose file.")?;
    let mut contents = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_COMPOSE_BYTES + 1).read_to_end(&mut contents))
        .map_err(|_| "Could not read the local Compose file.")?;
    if contents.len() as u64 > MAX_COMPOSE_BYTES {
        return Err("The local Compose file exceeds 256 KiB.".into());
    }
    // Parse into a YAML value first, so duplicate mapping keys are errors.
    let Document { services } = serde_yaml::from_slice::<serde_yaml::Value>(&contents)
        .and_then(serde_yaml::from_value)
        .map_err(|_| "Compose uses unsupported or invalid configuration for the isolated lab.")?;
    if services.len() != 2 || services.keys().any(|name| !valid_service_name(name)) {
        return Err("Compose must declare two services with simple lowercase DNS names.".into());
    }
    let mut environments = BTreeMap::new();
    let mut candidates = Vec::new();
    for (name, service) in &services {
        if service.image.is_empty()
            || !service.image.as_bytes()[0].is_ascii_alphanumeric()
            || !service
                .image
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"/:@._-".contains(&byte))
        {
            return Err("Compose services must specify literal, prebuilt images.".into());
        }
        service.tcp_ports()?;
        let environment = service.static_environment()?;
        for (key, value) in &environment {
            if key.ends_with("_URL") {
                let (host, port, trailing_slash) = edge(value)
                    .filter(|(host, _, _)| *host != name && services.contains_key(*host))
                    .ok_or(
                        "Compose *_URL settings must point to the other service by name and port.",
                    )?;
                candidates.push((
                    name.clone(),
                    host.to_string(),
                    key.clone(),
                    port,
                    trailing_slash,
                ));
            }
        }
        environments.insert(name.clone(), environment);
    }
    let [(app, dependency, variable, port, trailing_slash)] = candidates.as_slice() else {
        return Err(
            "Compose must declare one unambiguous HTTP dependency in a *_URL setting.".into(),
        );
    };
    if !services[dependency].depends_on.is_empty()
        || (!services[app].depends_on.is_empty()
            && services[app].depends_on.as_slice() != [dependency.as_str()])
    {
        return Err("Only the app may depend on the inferred dependency.".into());
    }
    Ok(Lab {
        services,
        environments,
        app: app.clone(),
        dependency: dependency.clone(),
        variable: variable.clone(),
        upstream: format!("http://{dependency}:{port}"),
        trailing_slash: *trailing_slash,
    })
}

/// Infer the app port when the app declares a single distinct TCP port.
pub fn detect(dir: &Path) -> Result<u16, String> {
    let lab = read_lab(dir)?;
    match lab.services[&lab.app].tcp_ports()?.as_slice() {
        [47111 | 47112] => Err("The app port is reserved for the local agent.".into()),
        [port] => Ok(*port),
        _ => Err("Compose must declare one app TCP port to infer the target.".into()),
    }
}

/// Generate a standalone Compose definition for an isolated lab.
pub fn prepare(dir: &Path, target_port: u16) -> Result<Prepared, String> {
    let Lab {
        services,
        mut environments,
        app,
        dependency,
        variable,
        upstream,
        trailing_slash,
    } = read_lab(dir)?;
    if matches!(target_port, 47111 | 47112) {
        return Err("The app port is reserved for the local agent.".into());
    }
    if !services[&app].tcp_ports()?.contains(&target_port) {
        return Err("The inferred app must expose or publish the target TCP port.".into());
    }
    let mut isolated = serde_json::Map::new();
    for (name, service) in services {
        let mut environment = environments.remove(&name).unwrap_or_default();
        if name == app {
            let agent_url = if trailing_slash {
                "http://127.0.0.1:47112/"
            } else {
                "http://127.0.0.1:47112"
            };
            environment.insert(variable.clone(), agent_url.into());
        }
        let mut definition = json!({
            "image": service.image,
            "pull_policy": "never",
            "environment": environment,
            "networks": ["lab"],
            "cap_drop": ["ALL"],
            "security_opt": ["no-new-privileges:true"],
        });
        if name == app {
            definition["depends_on"] = json!([dependency]);
        }
        isolated.insert(name, definition);
    }
    isolated.insert(
        CLI_SERVICE.into(),
        json!({
            "image": "chaosys-cli:local",
            "pull_policy": "never",
            "network_mode": format!("service:{app}"),
            "working_dir": "/tmp",
            "depends_on": [app],
            "cap_drop": ["ALL"],
            "security_opt": ["no-new-privileges:true"],
        }),
    );
    Ok(Prepared {
        document: json!({
            "services": isolated,
            "networks": {"lab": {
                "driver": "bridge", "internal": true,
                "driver_opts": {"com.docker.network.bridge.gateway_mode_ipv4": "isolated"}
            }},
        }),
        app,
        dependency,
        variable,
        upstream,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LAB: &str = r#"
services:
  catalog:
    image: catalog:local
    environment:
      FALLBACK: 'off'
      PRICING_URL: http://pricing:48081/
    expose: ["48080"]
    ports:
      - '127.0.0.1:8080:48080'
  pricing:
    image: pricing:local
    expose: ["48081"]
"#;

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(yaml: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "chaosys-compose-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("compose.yaml"), yaml).unwrap();
            Self(dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn generates_an_internal_lab_and_replaces_only_the_dependency_url() {
        let fixture = Fixture::new(LAB);
        assert_eq!(detect(&fixture.0).unwrap(), 48080);
        let prepared = prepare(&fixture.0, 48080).unwrap();
        assert_eq!(prepared.app, "catalog");
        assert_eq!(prepared.dependency, "pricing");
        assert_eq!(prepared.variable, "PRICING_URL");
        assert_eq!(prepared.upstream, "http://pricing:48081");
        let services = &prepared.document["services"];
        assert_eq!(services["catalog"]["environment"]["FALLBACK"], "off");
        assert_eq!(
            services["catalog"]["environment"]["PRICING_URL"],
            "http://127.0.0.1:47112/"
        );
        assert_eq!(services["catalog"]["depends_on"], json!(["pricing"]));
        assert!(services["catalog"].get("ports").is_none());
        for name in ["catalog", "pricing", CLI_SERVICE] {
            assert_eq!(services[name]["pull_policy"], "never");
            assert_eq!(services[name]["cap_drop"], json!(["ALL"]));
            assert_eq!(
                services[name]["security_opt"],
                json!(["no-new-privileges:true"])
            );
        }
        assert_eq!(services[CLI_SERVICE]["network_mode"], "service:catalog");
        assert_eq!(prepared.document["networks"]["lab"]["internal"], true);
        assert!(prepare(&fixture.0, 8080).is_err());
    }

    #[test]
    fn supports_list_environment_and_long_container_port() {
        let yaml = LAB
            .replace(
                "      FALLBACK: 'off'\n      PRICING_URL: http://pricing:48081/",
                "      - FALLBACK=on\n      - PRICING_URL=http://pricing:48081",
            )
            .replace(
                "    expose: [\"48080\"]\n    ports:\n      - '127.0.0.1:8080:48080'",
                "    ports:\n      - target: 48080\n        published: '8080'",
            );
        let fixture = Fixture::new(&yaml);
        assert_eq!(detect(&fixture.0).unwrap(), 48080);
        let prepared = prepare(&fixture.0, 48080).unwrap();
        assert_eq!(
            prepared.document["services"]["catalog"]["environment"]["PRICING_URL"],
            "http://127.0.0.1:47112"
        );
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_inputs_without_echoing_values() {
        for setting in [
            "    volumes: [./private-fixture:/mnt]\n",
            "    build: ./private-fixture\n",
            "    command: private-fixture\n",
            "    entrypoint: private-fixture\n",
            "    secrets: [private-fixture]\n",
            "    network_mode: host\n",
            "    profiles: [private-fixture]\n",
        ] {
            let fixture = Fixture::new(
                &LAB.replace("    environment:", &format!("{setting}    environment:")),
            );
            let error = prepare(&fixture.0, 48080).err().unwrap();
            assert!(!error.contains("private-fixture"), "{setting}");
        }
        for setting in [
            "      SECOND_URL: http://pricing:48081\n",
            "      SECRET: private-fixture\n",
            "      FALLBACK: private-fixture\n",
            "      LD_PRELOAD: private-fixture\n",
            "      EXTERNAL_URL: https://private-fixture\n",
            "      IMPLICIT:\n",
            "      INTERPOLATED: ${PRIVATE_FIXTURE}\n",
        ] {
            let fixture =
                Fixture::new(&LAB.replace("      FALLBACK:", &format!("{setting}      FALLBACK:")));
            let error = prepare(&fixture.0, 48080).err().unwrap();
            assert!(!error.contains("private-fixture"), "{setting}");
        }
    }

    #[test]
    fn rejects_reserved_addresses_duplicate_services_and_oversized_input() {
        for name in ["localhost", "127", "0x7f000001"] {
            let fixture = Fixture::new(&LAB.replace("pricing", name));
            assert!(prepare(&fixture.0, 48080).is_err(), "{name}");
        }
        let fixture = Fixture::new(&LAB.replace("48080", "47112"));
        assert!(detect(&fixture.0).is_err());
        assert!(prepare(&fixture.0, 47112).is_err());
        let fixture = Fixture::new(&format!("{LAB}  pricing:\n    image: pricing:duplicate\n"));
        assert!(prepare(&fixture.0, 48080).is_err());
        fs::write(
            fixture.0.join("compose.yaml"),
            " ".repeat(MAX_COMPOSE_BYTES as usize + 1),
        )
        .unwrap();
        assert!(
            prepare(&fixture.0, 48080)
                .err()
                .unwrap()
                .contains("256 KiB")
        );
    }

    #[test]
    fn validates_the_entire_port_declaration() {
        for mapping in [
            "'garbage:48080'",
            "'${HOST_PORT}:48080'",
            "'127.0.0.1:65536:48080'",
            "'localhost:8080:48080'",
            "'8080:48080/sctp'",
            "{target: 48080, published: '${HOST_PORT}'}",
            "{target: 48080, published: [8080]}",
            "{target: 48080, published: null}",
        ] {
            let fixture = Fixture::new(&LAB.replace("'127.0.0.1:8080:48080'", mapping));
            assert!(prepare(&fixture.0, 48080).is_err(), "{mapping}");
        }
        for mapping in [
            "'8080:48080'",
            "'[::1]:8080:48080/udp'",
            "{target: 48080, published: 8080, host_ip: '::1'}",
        ] {
            let fixture = Fixture::new(&LAB.replace("'127.0.0.1:8080:48080'", mapping));
            assert!(prepare(&fixture.0, 48080).is_ok(), "{mapping}");
        }
    }

    #[test]
    fn rejects_multiple_compose_files_and_ambiguous_app_ports() {
        let fixture = Fixture::new(&LAB.replace("48080\"]", "48080\", \"48082\"]"));
        assert!(detect(&fixture.0).is_err());
        assert!(prepare(&fixture.0, 48080).is_ok());
        fs::write(fixture.0.join("compose.yml"), LAB).unwrap();
        assert!(prepare(&fixture.0, 48080).is_err());
    }
}
