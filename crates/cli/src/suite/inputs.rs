//! Collect the entire suite before any lab starts. An unexpected entry is an
//! error so a typo cannot silently remove an application check from CI.
use chaosys_core::plan::{self, Plan};
use std::{
    fs::{self, File},
    io,
    path::Path,
};

pub(super) const MAX_PLANS: usize = 8;
const PRIMARY: &str = "chaosys.yaml";
const EXTRA: &str = "chaosys.d";

fn optional(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect suite inputs: {e}")),
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".yaml") else {
        return false;
    };
    // Device stems can denote Windows devices even when followed by .yaml.
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
    {
        return false;
    }
    stem.len() <= 48
        && stem
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

// Open relative to the directory handle, so replacing a plan or its parent
// with a symlink cannot redirect a read. NONBLOCK protects against FIFO swaps.
#[cfg(unix)]
fn open(parent: &Path, name: &str) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = open(parent, flags | OFlags::DIRECTORY, Mode::empty())?;
    Ok(File::from(openat(
        dir,
        name,
        flags | OFlags::NONBLOCK,
        Mode::empty(),
    )?))
}

#[cfg(not(unix))]
fn open(parent: &Path, name: &str) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options.open(parent.join(name))
}

fn read(parent: &Path, name: &str, label: &str) -> Result<Plan, String> {
    let invalid = || format!("{label} must be a regular file, not a link or directory.");
    if !optional(&parent.join(name))?.is_some_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let file = open(parent, name).map_err(|e| format!("Cannot open {label}: {e}"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let plan = plan::load_from(file, Path::new(label)).map_err(|e| format!("{label}: {e}"))?;
    if plan.compose.is_none() {
        return Err(format!(
            "{label} must be a Compose plan. Use chaosys setup."
        ));
    }
    if plan.experiments.iter().any(|e| e.write.is_some()) {
        return Err(format!(
            "{label} contains writes. Review it separately as chaosys.yaml and use chaosys test --allow-writes."
        ));
    }
    Ok(plan)
}

pub(super) fn load(dir: &Path) -> Result<Vec<(String, Plan)>, String> {
    if !optional(dir)?.is_some_and(|meta| meta.is_dir()) {
        return Err("Suite root must be a regular directory.".into());
    }
    let mut plans = Vec::new();
    if optional(&dir.join(PRIMARY))?.is_some() {
        plans.push((PRIMARY.to_owned(), read(dir, PRIMARY, PRIMARY)?));
    }
    let extra = dir.join(EXTRA);
    let Some(meta) = optional(&extra)? else {
        return Ok(plans);
    };
    if !meta.is_dir() {
        return Err("chaosys.d must be a directory without symlinks.".into());
    }
    let mut names = Vec::new();
    let failed = |e| format!("Cannot list chaosys.d: {e}");
    for entry in fs::read_dir(&extra).map_err(failed)? {
        if plans.len() + names.len() >= MAX_PLANS {
            return Err(format!("A suite can contain at most {MAX_PLANS} plans."));
        }
        let raw = entry.map_err(failed)?.file_name();
        let Some(name) = raw.to_str().filter(|name| valid_name(name)) else {
            return Err("chaosys.d accepts only NAME.yaml files. Use 1–48 ASCII letters, digits, '-' or '_', starting with a letter or digit. Avoid reserved device names.".into());
        };
        names.push(name.to_owned());
    }
    names.sort_unstable();
    for name in names {
        let label = format!("{EXTRA}/{name}");
        let plan = read(&extra, &name, &label)?;
        plans.push((label, plan));
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GET: &str = include_str!("../../../../examples/storefront/chaosys.yaml");

    #[test]
    fn optional_primary_precedes_sorted_extras_with_a_shared_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(load(root).unwrap().is_empty());
        let extra = root.join(EXTRA);
        fs::create_dir(&extra).unwrap();
        for i in (0..MAX_PLANS).rev() {
            fs::write(extra.join(format!("service-{i}.yaml")), GET).unwrap();
        }
        let plans = load(root).unwrap();
        assert_eq!(plans.len(), MAX_PLANS);
        assert_eq!(plans[0].0, "chaosys.d/service-0.yaml");
        fs::write(root.join(PRIMARY), GET).unwrap();
        assert!(load(root).unwrap_err().contains("at most 8"));
        fs::remove_file(extra.join("service-0.yaml")).unwrap();
        let plans = load(root).unwrap();
        assert_eq!(plans[0].0, PRIMARY);
        assert_eq!(plans[1].0, "chaosys.d/service-1.yaml");
    }

    #[test]
    fn rejects_invalid_names_and_never_skips_bad_entries() {
        for name in [
            "x.yml",
            "con.yaml",
            "Lpt3.yaml",
            "x.yaml.bak",
            ".x.yaml",
            "a b.yaml",
            "a/b.yaml",
            "../x.yaml",
            "a\nb.yaml",
        ] {
            assert!(!valid_name(name));
        }
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(PRIMARY), GET).unwrap();
        let extra = tmp.path().join(EXTRA);
        fs::create_dir(&extra).unwrap();
        fs::write(extra.join("broken.yml"), GET).unwrap();
        assert!(load(tmp.path()).unwrap_err().contains("NAME.yaml"));
    }

    #[test]
    fn only_bounded_valid_compose_reads_are_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        for (contents, reason) in [
            ("x".repeat(256 * 1024 + 1), "256 KiB"),
            (GET.replace("version: 1", "version: 2"), "version"),
            (
                include_str!("../../../../examples/compose/chaosys.yaml").into(),
                "Compose plan",
            ),
            (
                include_str!("../../../../examples/orders/chaosys.yaml").into(),
                "--allow-writes",
            ),
        ] {
            fs::write(tmp.path().join(PRIMARY), contents).unwrap();
            assert!(load(tmp.path()).unwrap_err().contains(reason));
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_directory_and_file_links_and_non_regular_entries() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let primary = root.join(PRIMARY);
        symlink("missing", &primary).unwrap();
        assert!(load(root).is_err());
        fs::remove_file(primary).unwrap();
        let extra = root.join(EXTRA);
        symlink(root, &extra).unwrap();
        assert!(load(&extra).is_err());
        assert!(load(root).is_err());
        fs::remove_file(&extra).unwrap();
        fs::create_dir(&extra).unwrap();
        let plan = extra.join("api.yaml");
        symlink("missing", &plan).unwrap();
        assert!(load(root).is_err());
        fs::remove_file(&plan).unwrap();
        let _listener = UnixListener::bind(&plan).unwrap();
        assert!(load(root).is_err());
    }
}
