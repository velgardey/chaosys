//! Offline, printable readiness report. Never serialize raw samples or target URLs.
use serde_json::Value;
use std::fmt::Write;

fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> String {
    if let Some(n) = v.as_u64() {
        return n.to_string();
    }
    v.as_str()
        .unwrap_or("—")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn badge(v: &Value) -> String {
    let class = match v.as_str() {
        Some("PASS") => "pass",
        Some("FAIL" | "ERROR") => "fail",
        _ => "open",
    };
    format!("<b class=\"{class}\">{}</b>", text(v))
}

pub fn render(data: &Value) -> String {
    let rows = items(&data["results"]);
    let mut out = String::from(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Chaosys · Readiness report</title>
<style>
body{margin:0;background:#f1f5f4;color:#132e44;font:95%/1.5 system-ui,sans-serif;overflow-wrap:anywhere}
main{max-width:58rem;margin:3vw auto;padding:4%;background:white;border-top:5px solid #00766e}
header,article{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:.5rem}
strong{color:#00645e}
header strong{font-size:.8rem;letter-spacing:.08em;text-transform:uppercase}
h1,h2,h3,p{margin:.4rem 0}
h1{font-size:clamp(1.6rem,4vw,2.2rem);line-height:1.2}
h2{margin-top:1.6rem;font-size:1.25rem}
small,code{display:block;font-size:.88rem;color:#445e70}
b{display:inline-block;border:1px solid;border-radius:.3rem;padding:.1em .5em;font-size:.82em}
header b{font-size:1.3rem}
.pass{color:#00645e;background:#e4f6ef}
.fail{color:#97293b;background:#fff0ef}
.open{color:#864400;background:#fff4d9}
aside{margin:1.2rem 0;padding:.7rem 1rem;background:#eef6f6;border-left:3px solid #00766e}
ul{margin:.25rem 0;padding-left:1.2rem}
article{padding:1rem 0;border-top:1px solid #ccd9dd}
article p{width:100%}
@media print{body,main{background:white;font-size:10pt;margin:0;padding:0}
article,aside{break-inside:avoid}h2{break-after:avoid}}
</style></head><body><main>"#,
    );
    write!(out, "<header><div><strong>Chaosys / {}</strong><h1>Readiness report</h1></div>{}</header>
        <small>Run {} · Unix time {}</small>
        <aside><strong>{} of {} planned checks recorded</strong>
        <p>The verdict applies only to the listed checks. Other routes, faults and production conditions remain unverified.</p>",
        text(&data["scope"]), badge(&data["verdict"]), text(&data["run_id"]),
        text(&data["created_unix"]), rows.len(), text(&data["planned"])).unwrap();
    if data["scope"] == "simulator" {
        out.push_str(
            "<p>This run exercised the simulator only. Application behavior remains untested.</p>",
        );
    }
    out.push_str("</aside>");
    for (key, heading) in [
        ("failures", "Failures"),
        ("errors", "Errors"),
        ("gaps", "Evidence gaps"),
        ("warnings", "Warnings"),
        ("uncovered_routes", "Uncovered routes"),
        ("imports", "Imported tests"),
        ("services", "Declared services"),
    ] {
        let list = items(&data[key]);
        if list.is_empty() {
            continue;
        }
        write!(out, "<h2>{heading}</h2><ul>").unwrap();
        for item in list {
            match key {
                "imports" => write!(
                    out,
                    "<li>{} · {} · {} passed, {} failed, {} skipped</li>",
                    text(&item["name"]),
                    text(&item["format"]),
                    text(&item["passed"]),
                    text(&item["failed"]),
                    text(&item["skipped"])
                ),
                "services" => write!(
                    out,
                    "<li>{} · {} · Dependencies ({}) {}</li>",
                    text(&item["name"]),
                    text(&item["kind"]),
                    items(&item["dependencies"]).len(),
                    items(&item["dependencies"])
                        .iter()
                        .map(text)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                _ => write!(out, "<li>{}</li>", text(item)),
            }
            .unwrap();
        }
        out.push_str("</ul>");
    }
    out.push_str("<h2>Fault checks</h2>");
    if rows.is_empty() {
        out.push_str("<p>No checks recorded.</p>");
    }
    for row in rows {
        let hits = if row["correlated"] == true {
            "Correlated"
        } else {
            "Uncorrelated"
        };
        let cleanup = match row["cleared"].as_bool() {
            Some(true) => "Lease cleared",
            Some(false) => "Cleanup unconfirmed",
            None => "No lease attempted",
        };
        let reason = if row["verdict"] == "ERROR" {
            "Execution error".into()
        } else {
            text(&row["reason"])
        };
        write!(
            out,
            "<article><div><h3>{}</h3><code>{}</code><small>{}</small></div>",
            text(&row["id"]),
            text(&row["path"]),
            text(&row["fault"])
        )
        .unwrap();
        if row["write_method"].is_string() {
            write!(
                out,
                "<small>{} · GET readback</small>",
                text(&row["write_method"])
            )
            .unwrap();
        } else if !items(&row["step_statuses"]).is_empty() {
            write!(
                out,
                "<small>{} preceding GETs per sample</small>",
                items(&row["step_statuses"]).len()
            )
            .unwrap();
        }
        for (key, label) in [
            ("baseline", "Baseline"),
            ("during", "Fault active"),
            ("recovery", "Recovery"),
        ] {
            let samples = items(&row[key]);
            let peak = samples
                .iter()
                .filter_map(|s| s["elapsed_ms"].as_u64())
                .max();
            let timing = peak.map_or_else(|| "—".into(), |ms| format!("{ms} ms max"));
            write!(
                out,
                "<div>{label}<small>n={} · {timing}</small></div>",
                samples.len()
            )
            .unwrap();
        }
        write!(
            out,
            "{}<p>{reason}<small>{hits} hits · {} · {cleanup}</small></p></article>",
            badge(&row["verdict"]),
            text(&row["hits"])
        )
        .unwrap();
    }
    out.push_str("</main></body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn escapes_text_and_omits_private_fields() {
        let html = render(&json!({
            "verdict":"ERROR", "target":"SECRET", "warnings":["<script>&\"'"],
            "services":[{"name":"<img>", "dependencies":["<svg>"]}],
            "results":[{"id":"</div>", "verdict":"ERROR", "reason":"SECRET",
                "during":[{"error":"SECRET","elapsed_ms":12}]}]
        }));
        assert!(html.contains("&lt;script&gt;&amp;&quot;&#39;"));
        assert!(html.contains("&lt;svg&gt;"));
        assert!(!html.contains("SECRET") && !html.contains("<script") && !html.contains("<img"));
    }

    #[test]
    fn records_partial_coverage_and_phase_evidence() {
        let html = render(&json!({
            "errors":["Error text"],"failures":["Failure text"],"scope":"simulator","planned":2,"uncovered_routes":["/cart"],
            "imports":[{"name":"suite","format":"junit","failed":3}],
            "results":[{"path":"/orders", "correlated":true,"step_statuses":[200,200],
                "during":[{"elapsed_ms":9},{"elapsed_ms":2}]}]
        }));
        for expected in [
            "Error text",
            "Failure text",
            "1 of 2",
            "simulator only",
            "/cart",
            "3 failed",
            "/orders",
            "Correlated",
            "2 preceding GETs per sample",
            "n=2 · 9 ms max",
        ] {
            assert!(html.contains(expected), "missing {expected}");
        }
    }
}
