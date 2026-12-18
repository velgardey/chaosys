//! Advisory repository hints. Only summary() and planning_signals() are model inputs.
//! Reading source contents requires the caller to select scan_for_planning().
mod routes;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    io::Read,
    path::Path,
};

const MAX_ENTRIES: usize = 8192;
const MAX_DEPTH: usize = 10;
const MAX_FILE: usize = 128 * 1024;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_TABLES: usize = 256;

#[derive(Default, Serialize)]
pub struct Inventory {
    frameworks: BTreeSet<&'static str>,
    datastores: BTreeSet<&'static str>,
    categories: BTreeSet<&'static str>,
    manifests: Vec<String>,
    deployments: Vec<String>,
    entrypoints: Vec<String>,
    migrations: Vec<String>,
    schemas: Vec<String>,
    tests: Vec<String>,
    tables: BTreeSet<String>,
    truncated: bool,
    #[serde(skip)]
    source_files: usize,
    #[serde(skip)]
    routes: BTreeSet<String>,
    #[serde(skip)]
    hints: BTreeSet<&'static str>,
}

impl Inventory {
    pub fn summary(&self) -> Value {
        json!({
            "frameworks": self.frameworks, "datastores": self.datastores,
            "categories": self.categories, "manifests": self.manifests.len(),
            "deployments": self.deployments.len(), "entrypoints": self.entrypoints.len(),
            "migrations": self.migrations.len(), "schemas": self.schemas.len(),
            "tests": self.tests.len(), "tables": self.tables.len(), "truncated": self.truncated,
        })
    }

    /// Lexical hints only. A header mention cannot establish trace propagation,
    /// and the absence of a hint cannot rule out a resilience mechanism.
    pub fn planning_signals(&self) -> Value {
        json!({
            "source_files": self.source_files,
            "hints": self.hints,
            "truncated": self.truncated,
        })
    }

    pub fn source_routes(&self) -> Vec<String> {
        self.routes.iter().cloned().collect()
    }

    pub fn priorities(&self) -> Vec<String> {
        let mut order = Vec::new();
        if self.hints.contains("timeout") || self.hints.contains("retry") {
            order.push("delay".into());
        }
        if self.hints.contains("fallback") || self.hints.contains("cache") {
            order.push("http-503".into());
        }
        if self.hints.contains("retry") {
            order.push("http-429".into());
        }
        order
    }

    fn inspect_source(&mut self, text: &str) {
        self.source_files += 1;
        for route in text.lines().filter_map(routes::literal_get) {
            if self.routes.len() == 64 {
                self.truncated = true;
                break;
            }
            self.routes.insert(route.to_owned());
        }
        let lower = text.to_ascii_lowercase();
        for (label, patterns) in [
            (
                "cache",
                &["cache.get", "cache.set", "redis.get", "redis.set", "cached"][..],
            ),
            ("fallback", &["fallback", "fall_back", "stale-if-error"]),
            ("idempotency", &["idempoten", "deduplicate", "dedup_key"]),
            ("retry", &["retry", "retries", "backoff"]),
            ("timeout", &["timeout", "deadline"]),
            ("trace_header", &["x-chaosys-trace"]),
            (
                "transaction",
                &["transaction", "begin immediate", "rollback"],
            ),
        ] {
            if patterns.iter().any(|p| lower.contains(p)) {
                self.hints.insert(label);
            }
        }
    }

    fn classify(&mut self, text: &str) {
        for (label, hints) in [
            ("payment", &["payment", "billing", "charge", "refund"][..]),
            ("order", &["order", "checkout", "cart"]),
            ("inventory", &["inventory", "stock"]),
            ("pricing", &["price", "pricing"]),
            ("identity", &["auth", "session", "user", "account"]),
            ("catalog", &["catalog", "product", "item"]),
        ] {
            if hints.iter().any(|hint| text.contains(hint)) {
                self.categories.insert(label);
            }
        }
    }

    fn dependencies(&mut self, text: &str) {
        for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            for label in [
                "express", "fastify", "nestjs", "next", "django", "flask", "fastapi", "spring",
                "rails", "laravel", "gin", "axum", "actix", "prisma",
            ] {
                if token == label {
                    self.frameworks.insert(label);
                }
            }
            let store = match token {
                "postgres" | "postgresql" | "pg" | "pgx" | "psycopg" | "psycopg2" => "postgresql",
                "mysql" | "mysql2" | "mariadb" => "mysql",
                "sqlite" | "sqlite3" | "rusqlite" => "sqlite",
                "mongo" | "mongodb" | "mongoose" => "mongodb",
                "redis" | "ioredis" => "redis",
                "kafka" | "kafkajs" => "kafka",
                "rabbitmq" | "amqplib" => "rabbitmq",
                _ => continue,
            };
            self.datastores.insert(store);
        }
    }

    fn table(&mut self, raw: &str) {
        let name = raw
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .trim_matches(['"', '`', '[', ']']);
        if name.is_empty()
            || name.len() > 64
            || sensitive(name)
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return;
        }
        self.classify(&name.to_ascii_lowercase());
        if self.tables.len() < MAX_TABLES {
            self.tables.insert(name.to_owned());
        } else {
            self.truncated = true;
        }
    }

    // Recognize common declarations only. Never retain statements or column values.
    fn schema(&mut self, text: &str, prisma: bool) {
        if prisma {
            self.frameworks.insert("prisma");
            for line in text.split(['\n', '{', '}']) {
                let mut words = line
                    .split(|c: char| c.is_whitespace() || c == '=')
                    .filter(|s| !s.is_empty());
                match words.next() {
                    Some("model") => self.table(words.next().unwrap_or_default()),
                    Some("provider") => self.dependencies(words.next().unwrap_or_default()),
                    _ => {}
                }
            }
            return;
        }
        for statement in text.split(';') {
            let mut words = statement
                .lines()
                .map(|line| line.split("--").next().unwrap_or_default())
                .flat_map(|line| line.split(|c: char| c.is_whitespace() || c == '('))
                .filter(|word| !word.is_empty());
            let verb = words.next().unwrap_or_default();
            if !(verb.eq_ignore_ascii_case("create") || verb.eq_ignore_ascii_case("alter"))
                || !words
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("table"))
            {
                continue;
            }
            if let Some(name) = words.find(|word| {
                !["if", "not", "exists", "only"]
                    .iter()
                    .any(|w| word.eq_ignore_ascii_case(w))
            }) {
                self.table(name);
            }
        }
    }

    fn inspect(
        &mut self,
        root: &Path,
        path: String,
        remaining: &mut usize,
        sources: Option<&mut Vec<String>>,
    ) {
        let lower = path.to_ascii_lowercase();
        let name = lower.rsplit('/').next().unwrap();
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        let source = matches!(
            ext,
            "js" | "mjs"
                | "cjs"
                | "ts"
                | "tsx"
                | "py"
                | "go"
                | "rb"
                | "rs"
                | "java"
                | "php"
                | "cs"
                | "kt"
        );
        let manifest = matches!(
            name,
            "package.json"
                | "cargo.toml"
                | "pyproject.toml"
                | "requirements.txt"
                | "go.mod"
                | "pom.xml"
                | "build.gradle"
                | "build.gradle.kts"
                | "gemfile"
                | "composer.json"
        );
        let deployment = name == "dockerfile"
            || name.starts_with("dockerfile.")
            || (matches!(ext, "yaml" | "yml")
                && (matches!(stem, "compose" | "docker-compose" | "deployment" | "chart")
                    || stem.starts_with("compose.")
                    || stem.starts_with("docker-compose.")));
        let migration = (source || ext == "sql")
            && (lower
                .split('/')
                .any(|s| matches!(s, "migration" | "migrations" | "migrate"))
                || name == "migration.sql"
                || name.ends_with(".up.sql")
                || name.ends_with(".down.sql"));
        let prisma = ext == "prisma";
        let sql = ext == "sql";
        if !source && !manifest && !deployment && !prisma && !sql {
            return;
        }
        self.classify(&lower);
        if source {
            if matches!(
                stem,
                "index"
                    | "main"
                    | "app"
                    | "server"
                    | "manage"
                    | "application"
                    | "program"
                    | "wsgi"
                    | "asgi"
            ) {
                self.entrypoints.push(path.clone());
            }
            if lower
                .split('/')
                .any(|s| matches!(s, "test" | "tests" | "spec" | "__tests__"))
                || stem.starts_with("test_")
                || stem.ends_with("_test")
                || stem.ends_with(".test")
                || stem == "test"
                || (matches!(ext, "java" | "kt" | "cs" | "php") && stem.ends_with("test"))
                || stem.ends_with(".spec")
                || stem.ends_with("_spec")
            {
                self.tests.push(path.clone());
            } else if !migration && let Some(sources) = sources {
                sources.push(path.clone());
            }
        }
        if migration {
            self.migrations.push(path.clone());
        } else if prisma || sql {
            self.schemas.push(path.clone());
        }
        if manifest {
            self.manifests.push(path.clone());
        }
        if deployment {
            self.deployments.push(path.clone());
        }
        if !manifest && !deployment && !prisma && !sql {
            return;
        }
        let Some(text) = self.read_bounded(&root.join(path), remaining) else {
            return;
        };
        if prisma || sql {
            self.schema(&text, prisma);
        } else {
            self.dependencies(&text.to_ascii_lowercase());
        }
    }

    fn read_bounded(&mut self, path: &Path, remaining: &mut usize) -> Option<String> {
        let limit = MAX_FILE.min(*remaining);
        let mut bytes = Vec::new();
        let failed = limit == 0
            || open_regular(path)
                .and_then(|file| file.take(limit as u64).read_to_end(&mut bytes))
                .is_err();
        *remaining -= bytes.len();
        if failed {
            self.truncated = true;
            return None;
        }
        self.truncated |= bytes.len() == limit;
        String::from_utf8(bytes)
            .map_err(|_| self.truncated = true)
            .ok()
    }
}

// Reject links even if a regular file was replaced between enumeration and open.
fn open_regular(path: &Path) -> std::io::Result<fs::File> {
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
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("Expected a regular file."));
    }
    Ok(file)
}

fn sensitive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "secret",
        "password",
        "credential",
        "token",
        "private_key",
        "api_key",
        "apikey",
        ".env",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
}

pub fn scan(root: &Path) -> Result<Inventory, String> {
    collect(root, false)
}

pub fn scan_for_planning(root: &Path) -> Result<Inventory, String> {
    collect(root, true)
}

fn collect(root: &Path, include_source: bool) -> Result<Inventory, String> {
    let mut sources = include_source.then(Vec::new);
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("Expected a local project directory.".into());
    }
    let mut report = Inventory::default();
    let mut entries = MAX_ENTRIES;
    let mut bytes = MAX_BYTES;
    let mut queue = VecDeque::from([(String::new(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(children) = fs::read_dir(root.join(&dir)) else {
            if depth == 0 {
                return Err("Cannot read project directory.".into());
            }
            report.truncated = true;
            continue;
        };
        // Skip a directory that cannot be sorted within the remaining budget.
        let mut children: Vec<_> = children.take(entries + 1).collect();
        if children.len() > entries {
            report.truncated = true;
            break;
        }
        entries -= children.len();
        children.sort_by_cached_key(|e| e.as_ref().ok().map(|e| e.file_name()));
        for child in children {
            let Ok(child) = child else {
                report.truncated = true;
                continue;
            };
            let Ok(name) = child.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || name.contains('\\')
                || name.chars().any(char::is_control)
                || sensitive(&name)
            {
                continue;
            }
            let path = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            match child.file_type() {
                Ok(kind) if kind.is_file() => {
                    report.inspect(root, path, &mut bytes, sources.as_mut())
                }
                Ok(kind) if kind.is_dir() => {
                    if matches!(
                        name.to_ascii_lowercase().as_str(),
                        "vendor"
                            | "node_modules"
                            | "target"
                            | "dist"
                            | "build"
                            | "coverage"
                            | "generated"
                            | "venv"
                            | "__pycache__"
                            | "out"
                            | "bin"
                            | "obj"
                    ) {
                        continue;
                    }
                    if depth == MAX_DEPTH {
                        report.truncated = true;
                    } else {
                        queue.push_back((path, depth + 1));
                    }
                }
                Err(_) => report.truncated = true,
                _ => {}
            }
        }
    }
    // Preserve the manifest and schema budget first. Only the remaining
    // bytes may be spent on optional source hints, in stable discovery order.
    for path in sources.unwrap_or_default() {
        if bytes == 0 {
            report.truncated = true;
            break;
        }
        if let Some(text) = report.read_bounded(&root.join(path), &mut bytes) {
            report.inspect_source(&text);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_evidence_stays_local() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("internal-name");
        fs::create_dir_all(app.join("prisma/migrations/v1")).unwrap();
        fs::write(
            app.join("package.json"),
            r#"{"dependencies":{"express":"1","private-lib":"1"}}"#,
        )
        .unwrap();
        fs::write(
            app.join("prisma/schema.prisma"),
            "datasource db {\n provider = \"postgresql\"\n}\nmodel PrivateOrder {\n}",
        )
        .unwrap();
        fs::write(app.join("prisma/migrations/v1/migration.sql"),
            "-- generated\nCREATE TABLE IF NOT EXISTS public.\"PrivatePayments\"(id INT); ALTER TABLE PrivatePayments ADD COLUMN hidden_value TEXT;").unwrap();
        for name in ["Dockerfile", "app.ts", "app.test.ts"] {
            fs::write(app.join(name), "hidden_value").unwrap();
        }
        let result = scan(tmp.path()).unwrap();
        assert_eq!(
            result.migrations,
            ["internal-name/prisma/migrations/v1/migration.sql"]
        );
        assert!(result.tables.contains("PrivateOrder"));
        assert!(result.tables.contains("PrivatePayments"));
        assert!(!json!(result).to_string().contains("hidden_value"));
        assert_eq!(
            result.summary(),
            json!({
                "frameworks":["express","prisma"], "datastores":["postgresql"], "categories":["order","payment"],
                "manifests":1,"deployments":1,"entrypoints":1,"migrations":1,"schemas":1,"tests":1,"tables":2,"truncated":false
            })
        );
    }

    #[test]
    fn excludes_private_and_generated_files_and_bounds_reads() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in [
            ".git",
            "node_modules",
            "vendor",
            "target",
            "secrets",
            "generated",
        ] {
            fs::create_dir(tmp.path().join(dir)).unwrap();
            fs::write(tmp.path().join(dir).join("package.json"), "redis").unwrap();
        }
        fs::write(tmp.path().join("credentials.sql"), "CREATE TABLE Bad();").unwrap();
        fs::write(
            tmp.path().join("schema.sql"),
            format!("{}CREATE TABLE Bad();", " ".repeat(MAX_FILE)),
        )
        .unwrap();
        let result = scan(tmp.path()).unwrap();
        assert!(result.truncated);
        assert!(result.tables.is_empty());
        assert!(result.manifests.is_empty());
        assert_eq!(result.schemas, ["schema.sql"]);
    }

    #[test]
    fn optional_source_hints_are_fixed_labels_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("customer_internal.ts"),
            "retryWithBackoff(); useFallback(); cache.get('hidden_value'); AbortSignal.timeout(10); headers['X-Chaosys-Trace'];").unwrap();
        fs::write(
            root.join("internal.py"),
            "with transaction(): set_idempotency_key()",
        )
        .unwrap();
        for name in ["secret.ts", ".hidden.py", "main.test.ts", "test_order.py"] {
            fs::write(root.join(name), "hidden_value").unwrap();
        }
        let local = scan(root).unwrap();
        assert_eq!(local.planning_signals()["source_files"], 0);
        let report = scan_for_planning(root).unwrap();
        assert_eq!(report.summary(), local.summary());
        assert_eq!(
            report.planning_signals(),
            json!({
                "hints": ["cache","fallback","idempotency","retry","timeout","trace_header","transaction"],
                "source_files": 2, "truncated": false
            })
        );
        assert_eq!(json!(report), json!(local));
    }

    #[test]
    fn source_hints_respect_both_byte_limits_and_prioritize_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let oversized = format!("{}retry", " ".repeat(MAX_FILE));
        for i in 0..MAX_BYTES / MAX_FILE {
            fs::write(root.join(format!("app{i:02}.ts")), &oversized).unwrap();
        }
        fs::write(root.join("package.json"), "redis").unwrap();
        fs::write(root.join("zzz.ts"), "fallback").unwrap();
        let report = scan_for_planning(root).unwrap();
        assert!(report.datastores.contains("redis"));
        assert!(report.truncated);
        assert!(report.hints.is_empty());
        assert_eq!(report.source_files, MAX_BYTES / MAX_FILE);
    }

    #[cfg(unix)]
    #[test]
    fn ignores_file_and_directory_symlinks() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        fs::create_dir(&project).unwrap();
        let manifest = tmp.path().join("package.json");
        fs::write(&manifest, "redis").unwrap();
        symlink(&manifest, project.join("package.json")).unwrap();
        symlink(tmp.path(), project.join("linked")).unwrap();
        symlink(&manifest, project.join("app.ts")).unwrap();
        assert_eq!(scan_for_planning(&project).unwrap().source_files, 0);
        assert!(scan(&project).unwrap().manifests.is_empty());
        assert!(scan(&project.join("linked")).is_err());
    }
}
