//! Only the archive beside the installed binary is eligible for import.
//! Repository files and environment variables cannot select a Docker archive.
use crate::{
    docker::{Project, Signals, invoke},
    ui::{self, Spinner},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn bundle_dir() -> Result<PathBuf, String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
        .ok_or_else(|| "Cannot locate the installed executable.".into())
}

fn verified_archive(dir: &Path) -> Result<PathBuf, String> {
    let archive = dir.join("worker.tar");
    let checksum = fs::read_to_string(dir.join("worker.tar.sha256"))
        .map_err(|_| "Missing worker.tar.sha256. Extract the complete Chaosys package.")?;
    let mut file = fs::File::open(&archive)
        .map_err(|_| "Missing worker.tar. Extract the complete Chaosys package.")?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(|_| "Cannot read worker.tar.")?;
    if checksum.trim_end() != format!("{:x}  worker.tar", hash.finalize()) {
        return Err("Worker archive checksum mismatch. Reinstall the trusted package.".into());
    }
    Ok(archive)
}

async fn load(project: &Project, signals: &mut Signals, json: bool) -> Result<(), String> {
    let _spinner = (!json).then(|| Spinner::start("Verifying and importing bundled Linux images"));
    let archive = verified_archive(&bundle_dir()?)?;
    let (ok, _) = invoke(
        project
            .docker()
            .args(["image", "load", "--input"])
            .arg(archive),
        Some(signals),
        None,
        Duration::from_secs(180),
    )
    .await?;
    if !ok {
        return Err("Cannot import images. Start local Docker in Linux container mode and check disk space.".into());
    }
    Ok(())
}

pub async fn bootstrap(json: bool) -> Result<u8, String> {
    let project = Project::new(&serde_json::json!({}), true)?;
    load(&project, &mut Signals::new()?, json).await?;
    if json {
        println!("{}", serde_json::json!({"imported":true}));
    } else {
        ui::outcome(
            true,
            "Images imported",
            "Run chaosys test in the packaged example directory",
        );
    }
    Ok(0)
}

const IMAGES: [&str; 4] = [
    "chaosys-cli:local",
    "chaosys-storefront:local",
    "chaosys-stock:local",
    "chaosys-example-pricing:local",
];

// A single archive sets all four tags. Avoid silently replacing local builds
// when a machine has a partial installation or a failed daemon connection.
async fn require_empty_bundle(project: &Project, signals: &mut Signals) -> Result<(), String> {
    let mut list = project.docker();
    list.args(["image", "ls", "--quiet"]);
    for image in IMAGES {
        list.arg("--filter").arg(format!("reference={image}"));
    }
    list.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let (ok, output) = invoke(&mut list, Some(signals), Some(&[]), Duration::from_secs(30)).await?;
    if !ok {
        return Err("Cannot check local image tags. Check the local Docker engine.".into());
    }
    if !output.is_empty() {
        return Err("Partial installation. Run chaosys bootstrap to replace all four bundled image tags, or load only the missing image yourself.".into());
    }
    Ok(())
}

pub async fn ensure_images(
    project: &Project,
    signals: &mut Signals,
    services: &serde_json::Map<String, serde_json::Value>,
    json: bool,
) -> Result<(), String> {
    let mut imported = false;
    for (name, service) in services {
        let image = service["image"]
            .as_str()
            .ok_or("Missing generated image reference.")?;
        loop {
            let (found, _) = invoke(
                project.docker().args(["image", "inspect", "--", image]),
                Some(signals),
                None,
                Duration::from_secs(30),
            )
            .await?;
            if found {
                break;
            }
            if !imported && IMAGES.contains(&image) && bundle_dir()?.join("worker.tar").is_file() {
                require_empty_bundle(project, signals).await?;
                load(project, signals, json).await?;
                imported = true;
                continue;
            }
            return Err(format!(
                "Missing local image for {name}. Build or load {image} first and check the local Docker engine."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_verification_accepts_windows_line_endings_and_rejects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        assert!(verified_archive(path).is_err());
        fs::write(
            path.join("worker.tar.sha256"),
            format!("{:x}  worker.tar\r\n", Sha256::digest(b"sample")),
        )
        .unwrap();
        assert!(verified_archive(path).is_err());
        fs::write(path.join("worker.tar"), b"sample").unwrap();
        assert_eq!(verified_archive(path).unwrap(), path.join("worker.tar"));
        fs::write(path.join("worker.tar"), b"changed").unwrap();
        assert!(verified_archive(path).is_err());
    }
}
