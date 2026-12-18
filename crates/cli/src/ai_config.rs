//! User-wide Azure Foundry settings. Offline operations open only ai.json.
use crate::onboarding::read_answer;
use serde::{Deserialize, Serialize};
use std::{env, io, path::PathBuf};

const SETTINGS: &str = "ai.json";
const KEY_ENV: &str = "CHAOSYS_AI_KEY";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    endpoint: String,
    deployment: String,
    reasoning_effort: Option<String>,
    saved_key: bool,
}

pub struct Profile {
    pub endpoint: String,
    pub deployment: String,
    pub reasoning: Option<String>,
    saved_key: bool,
}

fn resource(input: &str) -> Result<String, String> {
    let invalid = "Use https://RESOURCE.openai.azure.com or https://RESOURCE.services.ai.azure.com with an optional /openai/v1/ path.";
    let input = input.to_ascii_lowercase();
    let host = input.strip_prefix("https://").ok_or(invalid)?;
    let (host, path) = host.split_once('/').unwrap_or((host, ""));
    let name = host
        .strip_suffix(".openai.azure.com")
        .or_else(|| host.strip_suffix(".services.ai.azure.com"))
        .ok_or(invalid)?;
    if !matches!(path, "" | "openai/v1" | "openai/v1/")
        || !(1..=63).contains(&name.len())
        || name.starts_with('-')
        || name.ends_with('-')
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(invalid.into());
    }
    Ok(format!("https://{host}"))
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        resource(&self.endpoint)?;
        self.validate_options()
    }

    fn validate_options(&self) -> Result<(), String> {
        if !(1..=128).contains(&self.deployment.len())
            || !self
                .deployment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(
                "Enter a deployment name using letters, digits, dots, underscores or hyphens."
                    .into(),
            );
        }
        if !matches!(
            self.reasoning_effort.as_deref(),
            None | Some("none" | "minimal" | "low" | "medium" | "high" | "xhigh")
        ) {
            return Err("Invalid reasoning effort.".into());
        }
        Ok(())
    }
}

fn config_dir() -> Result<PathBuf, String> {
    #[cfg(unix)]
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    #[cfg(not(unix))]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    base.filter(|p| p.is_absolute())
        .map(|p| p.join("chaosys"))
        .ok_or_else(|| "Cannot locate an absolute user configuration directory.".into())
}

#[cfg(unix)]
mod storage {
    use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, open, openat, renameat, unlinkat};
    use std::{
        fs::File,
        io::{self, Read, Write},
        os::unix::fs::MetadataExt,
        path::{Component, Path},
    };

    pub const SECRET: &str = "ai.key";

    // Pin the directory for every operation, rejecting symlinks in any component.
    fn directory(path: &Path, create: bool) -> io::Result<File> {
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC;
        let mut dir = open("/", flags, Mode::empty())?;
        for component in path.components() {
            let name = match component {
                Component::RootDir => continue,
                Component::Normal(name) => name,
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            };
            dir = match openat(&dir, name, flags, Mode::empty()) {
                Err(rustix::io::Errno::NOENT) if create => {
                    mkdirat(&dir, name, Mode::RWXU)?;
                    openat(&dir, name, flags, Mode::empty())?
                }
                result => result?,
            };
        }
        let dir = File::from(dir);
        let meta = dir.metadata()?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(dir)
    }

    pub fn read(path: &Path, name: &str) -> io::Result<Vec<u8>> {
        let dir = directory(path, false)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = File::from(openat(dir, name, flags, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || meta.len() > 16384
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut bytes = vec![];
        file.take(16384).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn replace(dir: &File, name: &str, bytes: &[u8]) -> io::Result<()> {
        let tmp = uuid::Uuid::new_v4().to_string();
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mut file = File::from(openat(dir, tmp.as_str(), flags, Mode::RUSR | Mode::WUSR)?);
        let result = file.write_all(bytes).and_then(|_| {
            renameat(dir, tmp.as_str(), dir, name)?;
            Ok(())
        });
        if result.is_err() {
            let _ = unlinkat(dir, tmp.as_str(), AtFlags::empty());
        }
        result
    }

    pub fn save(path: &Path, settings: &[u8], key: Option<&[u8]>) -> io::Result<()> {
        let dir = directory(path, true)?;
        if let Some(key) = key {
            replace(&dir, SECRET, key)?;
        } else if let Err(err) = unlinkat(&dir, SECRET, AtFlags::empty())
            && err != rustix::io::Errno::NOENT
        {
            return Err(err.into());
        }
        replace(&dir, super::SETTINGS, settings)
    }
}

#[cfg(not(unix))]
mod storage {
    use std::{
        fs,
        io::{self, Write},
        path::Path,
    };
    pub fn read(path: &Path, name: &str) -> io::Result<Vec<u8>> {
        fs::read(path.join(name))
    }
    pub fn save(path: &Path, settings: &[u8], _: Option<&[u8]>) -> io::Result<()> {
        fs::create_dir_all(path)?;
        let mut file = tempfile::NamedTempFile::new_in(path)?;
        file.write_all(settings)?;
        file.persist(path.join(super::SETTINGS))?;
        Ok(())
    }
}

pub fn openai_environment() -> Result<Profile, String> {
    let base = env::var("OPENAI_API_ENDPOINT").map_err(|_| "Set OPENAI_API_ENDPOINT.")?;
    let endpoint = if matches!(
        base.trim_end_matches('/'),
        "https://api.openai.com" | "https://api.openai.com/v1"
    ) {
        "https://api.openai.com/v1/chat/completions".into()
    } else {
        format!("{}/openai/v1/chat/completions", resource(&base)?)
    };
    let settings = Settings {
        endpoint,
        deployment: env::var("OPENAI_MODEL_NAME").map_err(|_| "Set OPENAI_MODEL_NAME.")?,
        reasoning_effort: env::var("OPENAI_REASONING_EFFORT")
            .ok()
            .filter(|v| !v.is_empty()),
        saved_key: false,
    };
    settings.validate_options()?;
    Ok(Profile {
        endpoint: settings.endpoint,
        deployment: settings.deployment,
        reasoning: settings.reasoning_effort,
        saved_key: false,
    })
}

pub fn environment_key() -> Result<String, String> {
    valid_key(env::var("OPENAI_API_KEY").map_err(|_| "Set OPENAI_API_KEY to use this deployment.")?)
}

pub fn load() -> Result<Option<Profile>, String> {
    let bytes = match storage::read(&config_dir()?, SETTINGS) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("Cannot read private AI settings. Check ownership and permissions.".into());
        }
    };
    let settings: Settings = serde_json::from_slice(&bytes)
        .map_err(|_| "Invalid AI settings. Run chaosys config ai.")?;
    settings.validate()?;
    Ok(Some(Profile {
        endpoint: format!(
            "{}/openai/v1/chat/completions",
            resource(&settings.endpoint)?
        ),
        deployment: settings.deployment,
        reasoning: settings.reasoning_effort,
        saved_key: settings.saved_key && cfg!(unix),
    }))
}

fn valid_key(key: String) -> Result<String, String> {
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid AI key.".into());
    }
    Ok(key)
}

fn prompt_key() -> Result<String, String> {
    let key = rpassword::prompt_password("API key (hidden) › ")
        .map_err(|_| "Cannot read a hidden key. Use a terminal or CHAOSYS_AI_KEY.")?;
    valid_key(key)
}

impl Profile {
    pub fn key(&self) -> Result<String, String> {
        if let Some(value) = env::var_os(KEY_ENV) {
            return valid_key(value.into_string().map_err(|_| "Invalid AI key.")?);
        }
        #[cfg(unix)]
        if self.saved_key {
            return saved_key(&config_dir()?, &self.endpoint);
        }
        #[cfg(windows)]
        {
            use io::IsTerminal;
            if io::stdin().is_terminal()
                && io::stderr().is_terminal()
                && env::var_os("CI").is_none()
            {
                return prompt_key();
            }
        }
        Err("Set CHAOSYS_AI_KEY to use this profile.".into())
    }
}

fn ask(question: &str) -> Result<String, String> {
    read_answer(question)?.ok_or_else(|| "Configuration cancelled.".into())
}

fn configure() -> Result<(), String> {
    let dir = config_dir()?;
    eprintln!("Azure Foundry · Replace user settings in {}", dir.display());
    let endpoint = resource(&ask(
        "Resource endpoint (https://RESOURCE.openai.azure.com)",
    )?)?;
    let deployment = ask("Deployment name")?;
    let effort =
        ask("Reasoning effort [Enter for model default, none/minimal/low/medium/high/xhigh]")?;
    #[cfg(unix)]
    let saved_key = match ask("Store a new API key locally in a private file (0600)? [y/N, default uses CHAOSYS_AI_KEY and clears saved key]")?.to_ascii_lowercase().as_str() {
        "y" | "yes" => true,
        "" | "n" | "no" => false,
        _ => return Err("Answer yes or no.".into()),
    };
    #[cfg(not(unix))]
    let saved_key = false;
    let settings = Settings {
        endpoint,
        deployment,
        reasoning_effort: (!effort.is_empty()).then_some(effort),
        saved_key,
    };
    settings.validate()?;
    #[cfg(unix)]
    let key = if saved_key {
        let url = format!("{}/openai/v1/chat/completions", settings.endpoint);
        Some(serde_json::to_vec(&(url, prompt_key()?)).map_err(|_| "Cannot encode key.")?)
    } else {
        None
    };
    #[cfg(not(unix))]
    let key: Option<Vec<u8>> = None;
    let bytes = serde_json::to_vec_pretty(&settings).map_err(|_| "Cannot encode settings.")?;
    storage::save(&dir, &bytes, key.as_deref()).map_err(
        |_| "Cannot save private AI settings. Check directory ownership and permissions.",
    )?;
    #[cfg(unix)]
    println!("Saved Azure Foundry settings. CHAOSYS_AI_KEY overrides any saved key.");
    #[cfg(windows)]
    println!(
        "Saved Azure Foundry settings. Set CHAOSYS_AI_KEY or enter a key when prompted during interactive use."
    );
    Ok(())
}

pub fn dispatch(args: &[&str], json: bool) -> Result<u8, String> {
    match args {
        ["ai"] if !json => configure()?,
        ["ai"] => return Err("chaosys config ai is interactive.".into()),
        ["show"] if crate::suggest::Planner::environment_override() => {
            let planner = crate::suggest::Planner::load()?;
            let destination = planner.destination();
            let key_source = if matches!(planner, crate::suggest::Planner::OpenAi(_)) {
                "OPENAI_API_KEY"
            } else {
                KEY_ENV
            };
            let effort = planner.reasoning();
            if json {
                println!(
                    "{}",
                    serde_json::json!({"source":"environment","destination":destination,"deployment":planner.model(),"key_source":key_source,"reasoning_effort":effort})
                );
            } else {
                crate::ui::step("Destination", &destination);
                crate::ui::step("Deployment", planner.model());
                crate::ui::step("Key source", key_source);
                crate::ui::step("Reasoning", effort.unwrap_or("model default"));
            }
        }
        ["show"] => match load()? {
            Some(p) => {
                let source = if p.saved_key {
                    "private file or CHAOSYS_AI_KEY"
                } else if cfg!(windows) {
                    "CHAOSYS_AI_KEY or interactive prompt"
                } else {
                    KEY_ENV
                };
                if json {
                    println!(
                        "{}",
                        serde_json::json!({"configured": true, "endpoint": p.endpoint, "deployment": p.deployment, "reasoning_effort": p.reasoning, "key_source": source})
                    );
                } else {
                    println!(
                        "Azure Foundry\nEndpoint  {}\nDeployment  {}\nReasoning effort  {}\nAPI key source  {}",
                        p.endpoint,
                        p.deployment,
                        p.reasoning.as_deref().unwrap_or("model default"),
                        source
                    );
                }
            }
            None if json => println!("{{\"configured\":false}}"),
            None => println!("No saved AI profile. Run chaosys config ai."),
        },
        _ => return Err("Use chaosys config ai or chaosys config show [--json].".into()),
    }
    Ok(0)
}

#[cfg(unix)]
fn saved_key(dir: &std::path::Path, expected: &str) -> Result<String, String> {
    let invalid = "Cannot use saved key for this endpoint. Run chaosys config ai.";
    let bytes = storage::read(dir, storage::SECRET).map_err(|_| invalid)?;
    let (endpoint, key): (String, String) = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    if endpoint != expected {
        return Err(invalid.into());
    }
    valid_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trusted_resource_authorities_and_paths_are_accepted() {
        for invalid in [
            "http://lab.openai.azure.com",
            "https://lab.openai.azure.com.attacker.com",
            "https://lab.openai.azure.com:443",
            "https://key@lab.openai.azure.com",
            "https://sub.lab.openai.azure.com",
            "https://lab.openai.azure.com?key=secret",
            "https://lab.openai.azure.com/openai/v1/#key",
            "https://lab.services.ai.azure.com/../openai/v1",
        ] {
            assert!(resource(invalid).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_key_is_bound_to_endpoint_and_removed_in_environment_mode() {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap().join("chaosys");
        let endpoint = "https://old.openai.azure.com/openai/v1/chat/completions";
        let secret = serde_json::to_vec(&(endpoint, "test-only-key")).unwrap();
        storage::save(&dir, b"{}", Some(&secret)).unwrap();
        let key = dir.join(storage::SECRET);
        assert_eq!(
            fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(saved_key(&dir, endpoint).unwrap(), "test-only-key");
        assert!(saved_key(&dir, &endpoint.replace("old", "new")).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(saved_key(&dir, endpoint).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        let target = home.path().join("other");
        fs::rename(&key, &target).unwrap();
        symlink(&target, &key).unwrap();
        assert!(saved_key(&dir, endpoint).is_err());
        storage::save(&dir, b"{}", None).unwrap();
        assert!(!key.exists());
        assert!(target.exists());
        let link = home.path().join("link");
        symlink(&dir, &link).unwrap();
        assert!(storage::save(&link, b"{}", Some(&secret)).is_err());
    }
}
