use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write as _};
use std::path::Path;

use crate::faults;
const DEFAULT_TARGET: &str = "http://127.0.0.1:47112/";
pub const MAX_DEADLINE_MS: u64 = 2000;
const MAX_YAML_BYTES: u64 = 256 * 1024;
const PLAN_NAME: &str = "chaosys.yaml";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeBinding {
    pub app: String,
    pub variable: String,
    pub dependency: String,
    pub upstream_port: u16,
    /// Optional, application-owned synthetic fixture seed for disposable runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub path: String,
    pub status: u16,
    pub field: String,
    pub value: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<ComposeBinding>,
    #[serde(default)]
    pub readiness: crate::gate::Policy,
    pub version: u32,
    pub target: String,
    pub experiments: Vec<Experiment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub method: String,
    pub body: Value,
    pub capture: String,
    pub verify: Step,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Experiment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<Write>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    pub id: String,
    pub fault: String,
    #[serde(default)]
    pub correlate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub baseline: u16,
    pub during: u16,
    pub requests: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
}

impl Experiment {
    /// Additional GET assertions in evidence order.
    pub fn checks(&self) -> &[Step] {
        match &self.write {
            Some(write) => std::slice::from_ref(&write.verify),
            None => &self.steps,
        }
    }
}

fn deserialize_present_value<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn parse_port(port: &str) -> Option<u16> {
    if !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    port.parse().ok().filter(|&port| port != 0)
}

fn valid_target(target: &str) -> bool {
    let Some((port, path)) = target
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    !port.starts_with('0') && parse_port(port).is_some() && valid_path_tail(path)
}

fn valid_path_tail(path: &str) -> bool {
    !path.starts_with('/')
        && !path.split('/').any(|segment| {
            matches!(
                segment.to_ascii_lowercase().replace("%2e", ".").as_str(),
                "." | ".."
            )
        })
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@%".contains(&byte))
        && path.bytes().enumerate().all(|(index, byte)| {
            byte != b'%'
                || path
                    .as_bytes()
                    .get(index + 1..index + 3)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
        })
}

impl Plan {
    pub fn path_for<'a>(&'a self, e: &'a Experiment) -> &'a str {
        e.path
            .as_deref()
            .unwrap_or_else(|| &self.target[self.target[7..].find('/').unwrap() + 7..])
    }
    pub fn is_simulator(&self) -> bool {
        self.target.starts_with("http://127.0.0.1:47112/")
    }
    /// An experiment may change the path, never the authority of its request.
    pub fn target_for(&self, experiment: &Experiment) -> String {
        match &experiment.path {
            None => self.target.clone(),
            Some(path) => target_with_path(&self.target, path),
        }
    }
}

pub fn target_with_path(target: &str, path: &str) -> String {
    format!(
        "{}{}",
        target.split('/').take(3).collect::<Vec<_>>().join("/"),
        path
    )
}

/// A recorded path may come from an escaped primary target or a stricter
/// experiment override. Always reject authority changes and dot segments.
pub fn valid_target_path(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(valid_path_tail)
}

pub(crate) fn valid_local_path(path: &str) -> bool {
    !path.contains('%') && valid_target_path(path)
}

fn valid_pointer(pointer: &str) -> bool {
    (pointer.is_empty() || pointer.starts_with('/'))
        && pointer.bytes().enumerate().all(|(index, byte)| {
            byte != b'~' || matches!(pointer.as_bytes().get(index + 1), Some(b'0' | b'1'))
        })
}

fn read_yaml(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_YAML_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_YAML_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "YAML exceeds 256 KiB",
        ));
    }
    Ok(bytes)
}

pub fn valid_id(id: &str) -> bool {
    id.len() <= 48
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub fn load(path: &Path) -> Result<Plan, String> {
    let file =
        File::open(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
    load_from(file, path)
}

/// Apply the same size, schema and experiment checks to a file a caller has
/// opened with stricter path controls. The path is only used for diagnostics.
pub fn load_from(file: File, path: &Path) -> Result<Plan, String> {
    let bytes =
        read_yaml(file).map_err(|error| format!("could not read {}: {error}", path.display()))?;
    let plan: Plan = serde_yaml::from_slice(&bytes).map_err(|error| {
        let location = error.location().map_or_else(String::new, |location| {
            format!(" at line {}, column {}", location.line(), location.column())
        });
        format!(
            "invalid plan YAML or schema in {}{location}",
            path.display()
        )
    })?;
    validate(&plan)?;
    Ok(plan)
}

/// Apply the same constraints to generated and deserialized experiment plans.
pub fn validate(plan: &Plan) -> Result<(), String> {
    plan.readiness.validate()?;
    if plan.version != 1 {
        return Err("plan version must be 1".into());
    }
    if !valid_target(&plan.target) {
        return Err("target must be http://127.0.0.1:PORT/path without a query or fragment".into());
    }
    if !(1..=12).contains(&plan.experiments.len()) {
        return Err("a plan must contain between 1 and 12 experiments".into());
    }
    let mut ids = HashSet::new();
    for (index, experiment) in plan.experiments.iter().enumerate() {
        let number = index + 1;
        if experiment
            .path
            .as_deref()
            .is_some_and(|path| !valid_local_path(path))
        {
            return Err(format!("experiment {number} needs an absolute local path"));
        }
        if !(1..=3).contains(&experiment.requests) {
            return Err(format!(
                "experiment {number} must use between 1 and 3 requests per phase"
            ));
        }
        if let Some(write) = &experiment.write {
            if plan.compose.is_none() || experiment.requests != 1 || !experiment.steps.is_empty() {
                return Err(format!(
                    "experiment {number} write requires Compose, requests: 1 and no preceding steps"
                ));
            }
            if !matches!(write.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE") {
                return Err(format!(
                    "experiment {number} write method must be POST, PUT, PATCH or DELETE"
                ));
            }
            if !write.body.is_object() || write.body.to_string().len() > 4096 {
                return Err(format!(
                    "experiment {number} write body must be a JSON object of at most 4096 bytes"
                ));
            }
            if !valid_pointer(&write.capture) {
                return Err(format!(
                    "experiment {number} write capture must be a JSON pointer"
                ));
            }
        }
        let checks = experiment.checks();
        if !checks.is_empty() {
            if !experiment.correlate || experiment.field.is_none() {
                return Err(format!(
                    "experiment {number} with additional checks requires correlate: true and a main JSON assertion"
                ));
            }
            // Leave time to observe the ten-second lease after two seconds per GET.
            if (checks.len() + 1) * experiment.requests as usize > 4 {
                return Err(format!(
                    "experiment {number} exceeds four GETs per phase including steps"
                ));
            }
            for (i, step) in checks.iter().enumerate() {
                let path = if experiment.write.is_some() {
                    step.path
                        .strip_suffix("{id}")
                        .filter(|prefix| prefix.ends_with('/'))
                        .ok_or_else(|| {
                            format!(
                                "experiment {number} write verification path must end in /{{id}}"
                            )
                        })?
                } else {
                    &step.path
                };
                if !valid_local_path(path)
                    || !(100..=599).contains(&step.status)
                    || !valid_pointer(&step.field)
                {
                    return Err(format!(
                        "experiment {number} step {} needs a local path, HTTP status and JSON pointer",
                        i + 1
                    ));
                }
            }
        }
        if !valid_id(&experiment.id) || !ids.insert(&experiment.id) {
            return Err(format!(
                "experiment {number} must have a unique id of 1 to 48 ASCII letters, digits, hyphens, or underscores, starting with a letter or digit"
            ));
        }
        let Some(fault) = faults::find(&experiment.fault) else {
            return Err(format!("experiment {number} has an unsupported fault"));
        };
        if matches!(
            fault.effect,
            faults::Effect::MalformedJson
                | faults::Effect::EmptyBody
                | faults::Effect::MissingFields
        ) && experiment.field.is_none()
        {
            return Err(format!(
                "experiment {number} must verify a JSON field for this response body fault"
            ));
        }
        if !(100..=599).contains(&experiment.baseline) || !(100..=599).contains(&experiment.during)
        {
            return Err(format!(
                "experiment {number} must use HTTP status codes from 100 to 599"
            ));
        }
        if experiment
            .max_ms
            .is_some_and(|ms| !(1..=MAX_DEADLINE_MS).contains(&ms))
        {
            return Err(format!(
                "experiment {number} must use max_ms between 1 and {MAX_DEADLINE_MS}"
            ));
        }
        if experiment.field.is_some() != experiment.value.is_some()
            || experiment
                .field
                .as_deref()
                .is_some_and(|pointer| !valid_pointer(pointer))
        {
            return Err(format!(
                "experiment {number} must specify field as a JSON pointer and value together"
            ));
        }
    }
    Ok(())
}

fn compose_port(port: &serde_yaml::Value) -> Option<u16> {
    if let Some(short) = port.as_str() {
        let (published, target) = short.strip_prefix("127.0.0.1:")?.split_once(':')?;
        parse_port(target.strip_suffix("/tcp").unwrap_or(target))?;
        return parse_port(published);
    }
    if port.get("host_ip")?.as_str()? != "127.0.0.1" {
        return None;
    }
    if port
        .get("protocol")
        .is_some_and(|protocol| protocol.as_str() != Some("tcp"))
    {
        return None;
    }
    let static_port = |value: &serde_yaml::Value| {
        if let Some(value) = value.as_str() {
            return parse_port(value);
        }
        u16::try_from(value.as_u64()?)
            .ok()
            .filter(|&port| port != 0)
    };
    static_port(port.get("target")?)?;
    static_port(port.get("published")?)
}

fn discover_compose(dir: &Path) -> (Vec<String>, Option<u16>) {
    let project = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yaml",
        "docker-compose.yml",
    ]
    .iter()
    .find_map(
        |name| match File::open(dir.join(name)).and_then(read_yaml) {
            Ok(bytes) => Some(serde_yaml::from_slice::<serde_yaml::Value>(&bytes).ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(None),
        },
    )
    .flatten();
    let Some(services) = project
        .as_ref()
        .and_then(|project| project.get("services"))
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return (Vec::new(), None);
    };
    let mut names = Vec::new();
    let mut ports = Vec::new();
    for (name, service) in services {
        let Some(name) = name.as_str() else { continue };
        names.push(name.to_owned());
        if let Some(entries) = service
            .get("ports")
            .and_then(serde_yaml::Value::as_sequence)
        {
            ports.extend(entries.iter().filter_map(compose_port));
        }
    }
    names.sort();
    let port = match ports.as_slice() {
        [port] => Some(*port),
        _ => None,
    };
    (names, port)
}

pub fn simulator() -> Plan {
    simulator_plan(faults::CATALOG.iter().filter(|fault| fault.default))
}

/// Draft only. Supply an application target and JSON assertions before validation.
pub fn expanded() -> Plan {
    simulator_plan(faults::CATALOG.iter())
}

fn simulator_plan(faults: impl Iterator<Item = &'static faults::Fault>) -> Plan {
    Plan {
        compose: None,
        version: 1,
        readiness: Default::default(),
        target: DEFAULT_TARGET.into(),
        experiments: faults
            .map(|fault| Experiment {
                write: None,
                steps: vec![],
                id: fault.id.into(),
                fault: fault.id.into(),
                correlate: false,
                path: None,
                baseline: 200,
                during: fault.simulator_status(),
                requests: 1,
                max_ms: None,
                field: None,
                value: None,
            })
            .collect(),
    }
}

pub fn init(dir: &Path) -> Result<Vec<String>, String> {
    let (services, port) = discover_compose(dir);
    let mut plan = simulator();
    if let Some(port) = port {
        plan.target = format!("http://127.0.0.1:{port}/");
        for experiment in &mut plan.experiments {
            experiment.during = 200;
        }
    }
    create(dir, &plan)?;
    Ok(services)
}

/// Check the exact serialized size before making any external requests.
pub fn encode(plan: &Plan) -> Result<String, String> {
    validate(plan)?;
    let yaml = serde_yaml::to_string(plan).map_err(|error| error.to_string())?;
    if yaml.len() as u64 > MAX_YAML_BYTES {
        return Err("Generated plan exceeds 256 KiB.".into());
    }
    Ok(yaml)
}

pub fn create(dir: &Path, plan: &Plan) -> Result<(), String> {
    let yaml = encode(plan)?;
    let path = dir.join(PLAN_NAME);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    file.write_all(yaml.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_discovers_a_port_preserves_existing_plans_and_limits_yaml() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("chaosys-plan-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("compose.yaml"),
            "services:\n  db: {}\n  api:\n    ports: ['127.0.0.1:8080:80']\n",
        )
        .unwrap();
        let names = init(&dir).unwrap();
        let path = dir.join(PLAN_NAME);
        let plan = load(&path).unwrap();
        let original = fs::read(&path).unwrap();
        assert!(init(&dir).is_err());
        let retained = fs::read(&path).unwrap();
        fs::write(&path, vec![b' '; MAX_YAML_BYTES as usize + 1]).unwrap();
        let oversized = load(&path).unwrap_err();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(names, ["api", "db"]);
        assert_eq!(plan.target, "http://127.0.0.1:8080/");
        assert!(
            plan.experiments
                .iter()
                .all(|experiment| experiment.during == 200)
        );
        assert_eq!(original, retained);
        assert!(oversized.contains("YAML exceeds 256 KiB"));
    }

    #[test]
    fn experiment_ids_are_bounded_and_ascii() {
        assert!(valid_id("a-B_9"));
        assert!(valid_id(&"a".repeat(48)));
        assert!(!valid_id(&"a".repeat(49)));
        for id in ["", "-start", "é", "space here", "sub/path"] {
            assert!(!valid_id(id), "{id}");
        }
    }

    #[test]
    fn simulator_defaults_match_the_faults() {
        let plan = simulator();
        assert_eq!(plan.target, DEFAULT_TARGET);
        let statuses: Vec<_> = plan
            .experiments
            .iter()
            .map(|experiment| experiment.during)
            .collect();
        assert_eq!(statuses, [429, 500, 503, 200]);
    }

    #[test]
    fn expanded_plan_includes_the_full_catalog() {
        let mut plan = expanded();
        for id in ["malformed-json", "empty-body", "missing-fields"] {
            assert!(validate(&plan).unwrap_err().contains("JSON field"));
            let case = plan.experiments.iter_mut().find(|e| e.id == id).unwrap();
            case.field = Some("/price".into());
            case.value = Some(100.into());
        }
        validate(&plan).unwrap();
        let cases: Vec<_> = plan
            .experiments
            .iter()
            .map(|e| (e.fault.as_str(), e.during))
            .collect();
        assert_eq!(
            cases,
            [
                ("http-429", 429),
                ("http-500", 500),
                ("http-503", 503),
                ("delay", 200),
                ("http-502", 502),
                ("http-504", 504),
                ("malformed-json", 200),
                ("empty-body", 200),
                ("http-404", 404),
                ("http-408", 408),
                ("http-409", 409),
                ("missing-fields", 200),
            ]
        );
    }

    #[test]
    fn target_is_an_explicit_loopback_http_path() {
        assert!(valid_target("http://127.0.0.1:8080/api/status%20ok"));
        for target in [
            "http://127.0.0.1:047112/",
            "http://127.0.0.1:8080/api/%2e./catalog",
            "http://127.0.0.1:8080//catalog",
            "https://127.0.0.1:8080/",
            "http://localhost:8080/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080@elsewhere/",
            "http://127.0.0.1:8080/?secret",
            "http://127.0.0.1:8080/#fragment",
            "http://127.0.0.1:8080/%n",
        ] {
            assert!(!valid_target(target), "{target}");
        }
    }

    #[test]
    fn compose_ports_require_explicit_static_loopback_tcp() {
        let examples = [
            ("'127.0.0.1:8080:80/tcp'", Some(8080)),
            ("'127.0.0.1:8080:80/udp'", None),
            ("'8080:80'", None),
            ("'127.0.0.1:${PORT}:80'", None),
            (
                "{host_ip: 127.0.0.1, published: '8080', target: 80}",
                Some(8080),
            ),
            (
                "{host_ip: 127.0.0.1, published: '8080-8081', target: 80}",
                None,
            ),
            (
                "{host_ip: 127.0.0.1, published: 8080, target: 80, protocol: udp}",
                None,
            ),
        ];
        for (yaml, wanted) in examples {
            assert_eq!(compose_port(&serde_yaml::from_str(yaml).unwrap()), wanted);
        }
    }

    #[test]
    fn workflows_are_local_bounded_and_correlated() {
        let mut plan = simulator();
        let step = "path: /cart\nstatus: 200\nfield: /discount\nvalue: null";
        assert!(serde_yaml::from_str::<Step>(step.split("\nvalue").next().unwrap()).is_err());
        let e = &mut plan.experiments[0];
        e.steps.push(serde_yaml::from_str(step).unwrap());
        e.field = Some("/total".into());
        e.value = Some(Value::from(42));
        assert!(validate(&plan).is_err());
        plan.experiments[0].correlate = true;
        plan.experiments[0].requests = 2;
        validate(&plan).unwrap();
        plan.experiments[0].requests = 3;
        assert!(validate(&plan).is_err());
        plan.experiments[0].requests = 1;
        for path in [
            "//host",
            "http://host/",
            "/../app",
            "/%2f",
            "/?token",
            "/#frag",
        ] {
            plan.experiments[0].steps[0].path = path.into();
            assert!(validate(&plan).is_err());
        }
    }

    #[test]
    fn writes_require_isolation_and_a_bounded_correlated_check() {
        let plan: Plan = serde_yaml::from_str(
            r#"
version: 1
target: http://127.0.0.1:8080/orders
compose: {app: shop, variable: URL, dependency: stock, upstream_port: 8080}
experiments:
  - id: create
    fault: delay
    baseline: 201
    during: 201
    requests: 1
    correlate: true
    field: /accepted
    value: true
    write:
      method: POST
      body: {sku: sample}
      capture: /order/id
      verify: {path: '/orders/{id}', status: 200, field: /paid, value: true}
"#,
        )
        .unwrap();
        validate(&plan).unwrap();
        let mut direct = plan.clone();
        direct.compose = None;
        assert!(validate(&direct).is_err());
        let reject = |change: fn(&mut Experiment)| {
            let mut bad = plan.clone();
            change(&mut bad.experiments[0]);
            assert!(validate(&bad).is_err());
        };
        reject(|e| e.requests = 2);
        reject(|e| e.correlate = false);
        reject(|e| {
            e.field = None;
            e.value = None;
        });
        reject(|e| e.steps.push(e.checks()[0].clone()));
        reject(|e| e.write.as_mut().unwrap().method = "GET".into());
        reject(|e| e.write.as_mut().unwrap().body = Value::Null);
        reject(|e| e.write.as_mut().unwrap().body = serde_json::json!({"a":"x".repeat(4096)}));
        reject(|e| e.write.as_mut().unwrap().capture = "/~2".into());
        reject(|e| e.write.as_mut().unwrap().verify.status = 600);
        reject(|e| e.write.as_mut().unwrap().verify.field = "bad".into());
        for path in [
            "//host/{id}",
            "/../{id}",
            "/orders",
            "/orders/{id}/extra",
            "/orders/{id}/{id}",
            "/orders/x{id}",
        ] {
            let mut bad = plan.clone();
            bad.experiments[0].write.as_mut().unwrap().verify.path = path.into();
            assert!(validate(&bad).is_err(), "{path}");
        }
    }

    #[test]
    fn explicit_null_is_a_json_equality_value() {
        let experiment: Experiment = serde_yaml::from_str(
            "id: check\nfault: delay\nbaseline: 200\nduring: 200\nrequests: 1\nfield: /item\nvalue: null",
        ).unwrap();
        assert_eq!(experiment.value, Some(Value::Null));
        assert!(valid_pointer("/item/~0/~1"));
        assert!(!valid_pointer("/item/~2"));
    }
}
