//! Advisory repository hints. Only summary() may cross the model boundary.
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

    fn inspect(&mut self, root: &Path, path: String, remaining: &mut usize) {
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
        let limit = MAX_FILE.min(*remaining);
        let mut bytes = Vec::new();
        let failed = limit == 0
            || fs::File::open(root.join(path))
                .and_then(|file| file.take(limit as u64).read_to_end(&mut bytes))
                .is_err();
        *remaining -= bytes.len();
        if failed {
            self.truncated = true;
            return;
        }
        self.truncated |= bytes.len() == limit;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            self.truncated = true;
            return;
        };
        if prisma || sql {
            self.schema(text, prisma);
        } else {
            self.dependencies(&text.to_ascii_lowercase());
        }
    }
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
                Ok(kind) if kind.is_file() => report.inspect(root, path, &mut bytes),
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
        assert!(scan(&project).unwrap().manifests.is_empty());
        assert!(scan(&project.join("linked")).is_err());
    }
}
