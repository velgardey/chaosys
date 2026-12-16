//! Pure decisions on imported test reports. Never echo untrusted report contents.
use roxmltree::Node;
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Summary {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
}

pub fn evaluate(format: &str, bytes: &[u8]) -> Result<Summary, String> {
    let result = match format {
        "k6" => k6(bytes)?,
        "junit" => junit(bytes)?,
        _ => return Err("Unsupported test report format".into()),
    };
    if result == Summary::default() {
        return Err("No test cases or thresholds found".into());
    }
    Ok(result)
}

// Reject duplicate metric and threshold names so later results cannot mask failures.
struct Entries<T>(Vec<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Entries<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Named<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Named<T> {
            type Value = Entries<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a map of unique names")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut names = std::collections::HashSet::new();
                let mut values = Vec::new();
                while let Some(name) = map.next_key::<String>()? {
                    if name.trim().is_empty() || !names.insert(name) {
                        return Err(serde::de::Error::custom("invalid name"));
                    }
                    values.push(map.next_value()?);
                }
                Ok(Entries(values))
            }
        }
        d.deserialize_map(Named(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
// Flatten extra fields to require JSON objects. Serde otherwise also accepts
// positional arrays for structs, which are not k6 reports.
struct Report {
    #[serde(flatten)]
    _extra: std::collections::HashMap<String, serde::de::IgnoredAny>,
    metrics: Entries<Metric>,
}

#[derive(Deserialize)]
struct Metric {
    #[serde(flatten)]
    _extra: std::collections::HashMap<String, serde::de::IgnoredAny>,
    #[serde(default = "empty")]
    thresholds: Entries<Threshold>,
}

fn empty() -> Entries<Threshold> {
    Entries(vec![])
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Threshold {
    Failed(bool),
    Result { ok: bool },
}

fn k6(bytes: &[u8]) -> Result<Summary, String> {
    const INVALID: &str = "Invalid k6 summary";
    let report: Report = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let mut result = Summary::default();
    let mut legacy = None;
    for metric in report.metrics.0 {
        for threshold in metric.thresholds.0 {
            // Legacy --summary-export stores the inverse of handleSummary's ok.
            let (old, pass) = match threshold {
                Threshold::Failed(failed) => (true, !failed),
                Threshold::Result { ok } => (false, ok),
            };
            if legacy.replace(old).is_some_and(|prev| prev != old) {
                return Err(INVALID.into());
            }
            let n = if pass {
                &mut result.passed
            } else {
                &mut result.failed
            };
            *n = n.checked_add(1).ok_or(INVALID)?;
        }
    }
    Ok(result)
}

const INVALID: &str = "Invalid or incomplete JUnit report";

fn junit(bytes: &[u8]) -> Result<Summary, String> {
    let xml = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, options).map_err(|_| INVALID)?;
    let root = doc.root_element();
    if !matches!(root.tag_name().name(), "testsuite" | "testsuites") {
        return Err(INVALID.into());
    }
    let mut counts = Counts::default();
    suite(root, 0, &mut counts)?;
    Ok(counts.summary)
}

#[derive(Default)]
struct Counts {
    summary: Summary,
    errors: u32,
}

impl Counts {
    fn totals(&self) -> [u32; 4] {
        let s = &self.summary;
        [
            s.passed + s.failed + s.skipped,
            s.failed - self.errors,
            self.errors,
            s.skipped,
        ]
    }
}

fn suite(node: Node<'_, '_>, depth: usize, counts: &mut Counts) -> Result<(), String> {
    if depth > 64 {
        return Err(INVALID.into());
    }
    let before = counts.totals();
    for child in node.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "testsuite" => suite(child, depth + 1, counts)?,
            "testcase" if node.has_tag_name("testsuite") => case(child, counts)?,
            "properties" | "system-out" | "system-err" => metadata(child)?,
            _ => return Err(INVALID.into()),
        }
    }
    for ((key, start), end) in ["tests", "failures", "errors", "skipped"]
        .into_iter()
        .zip(before)
        .zip(counts.totals())
    {
        if let Some(value) = node.attribute(key)
            && value.parse::<u32>() != Ok(end - start)
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

fn metadata(node: Node<'_, '_>) -> Result<(), String> {
    for child in node.children().filter(Node::is_element) {
        if !node.has_tag_name("properties")
            || !child.has_tag_name("property")
            || child.children().any(|n| n.is_element())
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

fn case(node: Node<'_, '_>, counts: &mut Counts) -> Result<(), String> {
    if node.attribute("name").is_none_or(|s| s.trim().is_empty()) {
        return Err(INVALID.into());
    }
    let mut outcome = None;
    for child in node.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "properties" | "system-out" | "system-err" => metadata(child)?,
            kind @ ("error" | "failure" | "skipped") if outcome.is_none() => outcome = Some(kind),
            _ => return Err(INVALID.into()),
        }
    }
    match (node.attribute("status"), outcome) {
        (None | Some("run"), _)
        | (Some("passed"), None)
        | (Some("notrun" | "skipped"), Some("skipped"))
        | (Some("failed"), Some("error" | "failure")) => {}
        _ => return Err(INVALID.into()),
    }
    match outcome {
        None => counts.summary.passed += 1,
        Some("skipped") => counts.summary.skipped += 1,
        Some(kind) => {
            counts.summary.failed += 1;
            counts.errors += u32::from(kind == "error");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k6_export_and_handle_summary_have_opposite_polarity() {
        for (result, failed) in [
            ("false", 0),
            ("true", 1),
            (r#"{"ok":false}"#, 1),
            (r#"{"ok":true}"#, 0),
        ] {
            let json =
                format!(r#"{{"metrics":{{"latency":{{"thresholds":{{"p(95)<50":{result}}}}}}}}}"#);
            assert_eq!(
                evaluate("k6", json.as_bytes()).unwrap(),
                Summary {
                    passed: 1 - failed,
                    failed,
                    skipped: 0
                }
            );
        }
    }

    #[test]
    fn rejects_missing_and_ambiguous_thresholds() {
        for json in [
            "",
            r#"[{"x":{"thresholds":{"a":false}}}]"#,
            r#"{"metrics":{"x":[{"a":false}]}}"#,
            r#"{"metrics":{"x":{"thresholds":{"a":[true]}}}}"#,
            r#"{"metrics":{"x":{}}}"#,
            r#"{"metrics":{"x":{"thresholds":{"secret":true,"secret":false}}}}"#,
            r#"{"metrics":{"x":{"thresholds":{"a":{"ok":true},"secret":{}}}}}"#,
        ] {
            assert!(
                !evaluate("k6", json.as_bytes())
                    .unwrap_err()
                    .contains("secret")
            );
        }
    }

    #[test]
    fn junit_checks_nested_counts() {
        let xml=br#"<testsuites tests="4" errors="1" failures="1" skipped="1"><testsuite><testcase name="one"/><testsuite tests="3"><testcase name="two"><error/></testcase><testcase name="three"><failure/></testcase><testcase name="four"><skipped/></testcase></testsuite></testsuite></testsuites>"#;
        assert_eq!(
            evaluate("junit", xml).unwrap(),
            Summary {
                passed: 1,
                failed: 2,
                skipped: 1
            }
        );
    }

    #[test]
    fn rejects_incomplete_and_unsafe_junit() {
        for xml in [
            "<testsuite/>",
            "<testsuite>",
            "<testsuite tests='2'><testcase name='secret'/></testsuite>",
            "<testsuite failures='1'><testcase name='secret'/></testsuite>",
            r#"<!DOCTYPE testsuite [<!ENTITY x SYSTEM "file:///secret">]><testsuite><testcase name="a"/></testsuite>"#,
        ] {
            assert!(
                !evaluate("junit", xml.as_bytes())
                    .unwrap_err()
                    .contains("secret")
            );
        }
    }
}
