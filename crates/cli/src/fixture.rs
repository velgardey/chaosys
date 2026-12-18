//! Build a separate two-image fixture without executing repository build scripts.
use crate::ui;
use chaosys_core::compose;
use serde_json::json;
use std::{fs, path::Path};

const DEST: &str = "chaosys-lab";

pub(crate) fn generate(root: &Path, args: &[&str]) -> Result<(), String> {
    let [app, app_port, variable, upstream, upstream_port] = args else {
        return Err(
            "Usage: chaosys prepare APP_IMAGE APP_PORT VARIABLE_URL DEP_IMAGE DEP_PORT".into(),
        );
    };
    let port = |raw: &str| {
        raw.parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("Use TCP ports 1–65535")
    };
    let app_port = port(app_port)?;
    let upstream_port = port(upstream_port)?;
    let document = json!({"services":{
        "app":{"image":app, "expose":[app_port], "depends_on":["upstream"],
            "environment":{(*variable):format!("http://upstream:{upstream_port}")}},
        "upstream":{"image":upstream, "expose":[upstream_port]}
    }});
    // JSON is a YAML subset. Validate through the same strict importer used at run time.
    let stage = tempfile::tempdir().map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(&document).map_err(|e| e.to_string())?;
    fs::write(stage.path().join("compose.yaml"), &data).map_err(|e| e.to_string())?;
    compose::prepare(stage.path(), app_port)?;
    let dest = root.join(DEST);
    fs::create_dir(&dest).map_err(|e| format!("Cannot create a new {DEST} directory: {e}"))?;
    let mut file = fs::File::create_new(dest.join("compose.yaml")).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, &data).map_err(|e| e.to_string())
}

pub fn prepare(args: &[&str], json: bool) -> Result<u8, String> {
    generate(Path::new("."), args)?;
    if json {
        println!("{}", json!({"created":"chaosys-lab/compose.yaml"}));
    } else {
        ui::outcome(true, "Created", "chaosys-lab/compose.yaml");
        ui::step("Next", "cd chaosys-lab   →   chaosys setup");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creates_an_isolated_route_without_overwriting_files() {
        let root = tempfile::tempdir().unwrap();
        let mut args = [
            "catalog:local",
            "48080",
            "PRICING_URL",
            "pricing:local",
            "48081",
        ];
        generate(root.path(), &args).unwrap();
        let dest = root.path().join(DEST);
        args[0] = "replacement:local";
        assert!(generate(root.path(), &args).is_err());
        let prepared = compose::prepare(&dest, 48080).unwrap();
        assert_eq!(
            prepared.document["services"]["app"]["image"],
            "catalog:local"
        );
        assert_eq!(prepared.upstream, "http://upstream:48081");
    }

    #[test]
    fn rejects_invalid_inputs_before_creating_the_fixture() {
        let root = tempfile::tempdir().unwrap();
        for (index, value) in [
            (0, "$IMAGE"),
            (1, "0"),
            (2, "SECRET"),
            (3, "--help"),
            (4, "65536"),
        ] {
            let mut args = [
                "catalog:local",
                "48080",
                "PRICING_URL",
                "pricing:local",
                "48081",
            ];
            args[index] = value;
            assert!(generate(root.path(), &args).is_err());
            assert!(!root.path().join(DEST).exists());
        }
    }
}
