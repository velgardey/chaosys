//! Prepare dependency-free, single-file Node services without importing repository build logic.
use crate::{docker, fixture, ui};
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const BASE: &str = "node:24-alpine";
const USAGE: &str =
    "Usage: chaosys prepare --node APP_FILE APP_PORT VARIABLE_URL DEP_FILE DEP_PORT [--build]";

struct Service {
    role: &'static str,
    tag: String,
    extension: String,
    source: Vec<u8>,
}

impl Service {
    fn read(root: &Path, role: &'static str, name: &str) -> Result<Self, String> {
        let invalid =
            "Select a regular .ts, .js or .mjs file in this directory (no links or paths).";
        let extension = Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| matches!(*s, "ts" | "js" | "mjs"))
            .ok_or(invalid)?;
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(invalid.into());
        }
        let path = root.join(name);
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid.into());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let file = options.open(path).map_err(|_| invalid)?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid.into());
        }
        const LIMIT: u64 = 4 * 1024 * 1024;
        let mut source = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut source)
            .map_err(|e| e.to_string())?;
        if source.len() as u64 > LIMIT {
            return Err("Node source files must be at most 4 MiB each.".into());
        }
        Ok(Self {
            role,
            tag: format!("chaosys-{role}:{}", uuid::Uuid::new_v4().simple()),
            extension: extension.into(),
            source,
        })
    }

    fn write_context(&self, dir: &Path) -> std::io::Result<()> {
        let entry = format!("main.{}", self.extension);
        let dockerfile = format!(
            "FROM {BASE}\nWORKDIR /app\nUSER node\nHEALTHCHECK NONE\nCOPY --chown=node:node {entry} ./\nCMD [\"node\", \"{entry}\"]\n"
        );
        fs::File::create_new(dir.join(entry))?.write_all(&self.source)?;
        fs::File::create_new(dir.join("Dockerfile"))?.write_all(dockerfile.as_bytes())
    }

    async fn build(
        &self,
        project: &docker::Project,
        signals: &mut docker::Signals,
    ) -> Result<(), String> {
        // Build the reviewed snapshot. Never send a mutable repository directory to Docker.
        let context = tempfile::tempdir().map_err(|e| e.to_string())?;
        self.write_context(context.path())
            .map_err(|e| e.to_string())?;
        docker::check(
            Some(signals),
            project
                .docker()
                .args([
                    "build",
                    "--network",
                    "none",
                    "--pull=false",
                    "--tag",
                    &self.tag,
                ])
                .arg(context.path()),
            &format!(
                "Could not build {}. Inspect chaosys-lab/{}/Dockerfile.",
                self.tag, self.role
            ),
        )
        .await
    }
}

fn generate(root: &Path, args: &[&str]) -> Result<[Service; 2], String> {
    let [app, port, variable, dep, dep_port] = args else {
        return Err(USAGE.into());
    };
    let app = Service::read(root, "app", app)?;
    let upstream = Service::read(root, "upstream", dep)?;
    fixture::generate(root, &[&app.tag, port, variable, &upstream.tag, dep_port])?;
    for service in [&app, &upstream] {
        let dir = root.join("chaosys-lab").join(service.role);
        fs::create_dir(&dir)
            .and_then(|()| service.write_context(&dir))
            .map_err(|e| e.to_string())?;
    }
    Ok([app, upstream])
}

pub async fn prepare(args: &[&str], json: bool) -> Result<u8, String> {
    let (args, build) = match args {
        [args @ .., "--build"] => (args, true),
        _ => (args, false),
    };
    let services = generate(Path::new("."), args)?;
    if build {
        let project = docker::Project::new(&json!({}), true)?;
        let mut signals = docker::Signals::new()?;
        docker::check(
            Some(&mut signals),
            project.docker().args(["image", "inspect", BASE]),
            "Created chaosys-lab. Building requires local Docker with node:24-alpine already available.",
        ).await?;
        for service in &services {
            service.build(&project, &mut signals).await?;
        }
    }
    if json {
        println!(
            "{}",
            json!({"created":"chaosys-lab/compose.yaml","built":build,
            "images":{"app":services[0].tag,"upstream":services[1].tag}})
        );
    } else {
        ui::outcome(
            true,
            "Created",
            "chaosys-lab/compose.yaml and two Node build contexts",
        );
        for service in &services {
            if build {
                ui::step("Built", &service.tag);
            } else {
                ui::step(
                    "Build",
                    &format!(
                        "docker build --network none --pull=false --tag {} chaosys-lab/{}",
                        service.tag, service.role
                    ),
                );
            }
        }
        ui::step("Next", "cd chaosys-lab   →   chaosys setup");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARGS: [&str; 5] = ["catalog.ts", "48080", "PRICING_URL", "pricing.mjs", "48081"];

    #[test]
    fn isolates_sources_and_reuses_the_strict_importer() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for file in [
            "Dockerfile",
            ".env",
            "package.json",
            "catalog.ts",
            "pricing.mjs",
        ] {
            fs::write(root.join(file), file).unwrap();
        }
        let services = generate(root, &ARGS).unwrap();
        let lab = root.join("chaosys-lab");
        let prepared = chaosys_core::compose::prepare(&lab, 48080).unwrap();
        for (service, file) in services.iter().zip(["catalog.ts", "pricing.mjs"]) {
            let dir = lab.join(service.role);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
            assert_eq!(
                fs::read_to_string(dir.join(format!("main.{}", service.extension))).unwrap(),
                file
            );
            let recipe = fs::read_to_string(dir.join("Dockerfile")).unwrap();
            assert!(recipe.starts_with("FROM node:24-alpine\n"));
            assert!(!recipe.contains("RUN"));
            assert_eq!(
                prepared.document["services"][service.role]["image"],
                service.tag
            );
        }
        assert!(generate(root, &ARGS).is_err());
    }

    #[test]
    fn validates_both_sources_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("catalog.ts"), "").unwrap();
        fs::create_dir(root.join("dir.js")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("catalog.ts", root.join("link.ts")).unwrap();
        for file in [
            "../catalog.ts",
            "./catalog.ts",
            "dir.js",
            "link.ts",
            "missing.js",
            "Dockerfile",
        ] {
            let mut args = ARGS;
            args[3] = file;
            assert!(generate(root, &args).is_err());
            assert!(!root.join("chaosys-lab").exists());
        }
    }
}
