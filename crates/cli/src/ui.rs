use std::io::{self, IsTerminal, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn styled() -> bool {
    io::stderr().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").map_or(true, |v| v != "dumb")
        && std::env::var_os("CI").is_none()
}
fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80usize)
        .clamp(20, 240)
}
fn clean(s: &str, max: usize) -> String {
    let filtered: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut chars = filtered.chars();
    let result: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() && max > 0 {
        format!("{}…", result.chars().take(max - 1).collect::<String>())
    } else {
        result
    }
}
fn line(prefix: &str, label: &str, detail: &str) -> String {
    let available = if styled() {
        width().saturating_sub(prefix.chars().count() + 1)
    } else {
        usize::MAX / 2
    };
    let label = clean(label, available);
    let remaining = available.saturating_sub(label.chars().count() + 3);
    if detail.is_empty() || remaining == 0 {
        format!("{prefix} {label}")
    } else {
        format!("{prefix} {label} · {}", clean(detail, remaining))
    }
}
// A pager can close its input as soon as it has enough help lines.
fn help_line(line: &str) {
    let _ = writeln!(io::stdout().lock(), "{line}");
}

fn heading(title: &str) {
    if styled() && io::stdout().is_terminal() {
        help_line(&format!("\n  \x1b[1;36m{title}\x1b[0m"));
    } else {
        help_line(&format!("\n  {title}"));
    }
}

fn wrap(text: &str, indent: usize, columns: usize) -> String {
    let mut output = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        if used > 0 && used + 1 + word.len() > columns {
            output.push('\n');
            output.push_str(&" ".repeat(indent));
            used = 0;
        }
        if used > 0 {
            output.push(' ');
            used += 1;
        } else {
            used = indent;
        }
        output.push_str(word);
        used += word.len();
    }
    output
}

// Stack the description below the command when two columns would crowd it.
fn row(label: &str, detail: &str, columns: usize) -> String {
    if columns < 60 || label.len() > 22 {
        let name = if label.len() + 2 > columns {
            wrap(label, 2, columns)
        } else {
            label.into()
        };
        format!("  {name}\n    {}", wrap(detail, 4, columns))
    } else {
        format!("  {label:22}  {}", wrap(detail, 26, columns))
    }
}

pub(crate) fn menu_item(label: &str, detail: &str) {
    eprintln!("{}", row(label, detail, width()));
}

fn group(title: &str, commands: &[(&str, &str)]) {
    heading(title);
    for (label, detail) in commands {
        help_line(&row(label, detail, width()));
    }
}

pub(crate) fn demos() {
    group(
        "Demos  /  chaosys demo NAME",
        &[
            (
                "demo postgres",
                "Check rollback after PostgreSQL errors and disconnects",
            ),
            (
                "demo outage",
                "Check replica safety after a Redis primary outage",
            ),
            (
                "demo dependencies",
                "Check PostgreSQL contention and stale Redis reads",
            ),
            (
                "demo replication",
                "Disconnect a Redis replica and verify convergence",
            ),
            (
                "demo shop [faulty|fixed]",
                "Compare orders, inventory and payment evidence",
            ),
            ("demo payments", "Test running payment fixtures"),
        ],
    );
}

pub fn help() {
    if width() >= 36 {
        heading(concat!(
            "╭─╮ ╭╮  ╭─╮    CHAOSYS  v",
            env!("CARGO_PKG_VERSION")
        ));
        help_line("  ╯ ╰─╯╰──╯ ╰    Verify recovery");
    } else {
        heading(concat!("CHAOSYS  v", env!("CARGO_PKG_VERSION")));
    }
    group(
        "Quick start",
        &[
            (
                "chaosys start",
                "Choose privacy and draft a recommended plan",
            ),
            ("chaosys home", "Choose a task from the menu"),
            (
                "chaosys lab",
                "Run four local HTTP controls without Docker or AI",
            ),
            (
                "chaosys faults [text]",
                "Browse faults or search by name and description",
            ),
        ],
    );
    group(
        "Your application",
        &[
            (
                "analyze [--ai-preview | --ai]",
                "Map repository and database hints, optionally request model advice",
            ),
            (
                "prepare --node APP PORT VAR_URL DEP PORT [--build]",
                "Create a two-file Node lab from trusted sources",
            ),
            ("discover", "Inventory Compose and OpenAPI files offline"),
            ("setup", "Choose a dependency, request and fault"),
            ("plan", "Review targets and expectations offline"),
            (
                "doctor",
                "Check the agent and baseline or Compose prerequisites",
            ),
            ("run [ID]", "Explore a plan or a single local experiment"),
            ("test / check", "Check readiness and archive evidence"),
            (
                "test --allow-writes",
                "Authorize a reviewed disposable write and readback",
            ),
            ("inspect [ID]", "Read the latest lab or exploratory result"),
            ("report [UUID]", "Read a readiness report"),
            ("compare UUID", "Compare a previous check with the latest"),
            (
                "regress [--record]",
                "Compare with a baseline or record a passing check",
            ),
        ],
    );
    group(
        "Optional AI",
        &[
            ("config show", "Review settings without exposing secrets"),
            ("config ai", "Configure AI interactively"),
            ("setup --ai-preview", "Preview the setup request offline"),
            ("setup --ai", "Request help with setup"),
            (
                "suggest [--preview]",
                "Rank experiments or preview the request offline",
            ),
        ],
    );
    group(
        "Dependency suites",
        &[
            (
                "suite",
                "Preview application plans, missing dependencies and separate lab controls",
            ),
            (
                "suite advise [--ai-preview | --ai] [--review]",
                "Draft checks for uncovered dependencies from local OpenAPI examples",
            ),
            (
                "suite add NAME APP VARIABLE --path /route [--assert POINTER JSON] [--fault ID]",
                "Save an additional traced Compose GET plan",
            ),
            (
                "suite run [--include-controls]",
                "Check reviewed dependencies in separate isolated projects",
            ),
            (
                "suite controls",
                "Run detected PostgreSQL and Redis controls on disposable fixtures only",
            ),
        ],
    );
    demos();
    group(
        "Tools",
        &[
            ("bootstrap", "Load packaged Docker images"),
            (
                "prepare APP_IMAGE APP_PORT VARIABLE_URL DEP_IMAGE DEP_PORT",
                "Create a two-service fixture in chaosys-lab/",
            ),
            ("init", "Create chaosys.yaml"),
            (
                "init --compose --guided",
                "Choose a dependency and draft an isolated plan",
            ),
            (
                "compose init [APP VARIABLE]",
                "[--path /route] [--assert POINTER JSON] [--trace] [--seed N] [--extended] [--max-ms N] [--ai-preview | --ai]",
            ),
            (
                "compose ACTION",
                "Use plan, doctor, run or check in an isolated project",
            ),
            ("agent", "Serve a local dependency with CHAOSYS_TOKEN"),
            (
                "verify invariants FILE",
                "Check JSON facts from stdin against a YAML policy",
            ),
            ("verify incidents", "Evaluate lab measurements from stdin"),
            (
                "verify quorum",
                "Check Redis Sentinel quorum measurements from stdin",
            ),
            (
                "verify pods",
                "Check Kubernetes service measurements from stdin",
            ),
        ],
    );
    group(
        "Output",
        &[
            ("--json", "Append for structured output in scripts"),
            ("NO_COLOR", "Set for plain output"),
        ],
    );
}
pub fn banner(title: &str) {
    let title = clean(title, width().saturating_sub(12));
    if styled() {
        eprintln!("\n\x1b[1;36m◆ CHAOSYS\x1b[0m  \x1b[2m/\x1b[0m  \x1b[1m{title}\x1b[0m");
    } else {
        eprintln!("CHAOSYS / {title}");
    }
}
pub fn step(label: &str, detail: &str) {
    let text = line("·", label, detail);
    if styled() {
        eprintln!("\x1b[36m{text}\x1b[0m");
    } else {
        eprintln!("{text}");
    }
}
pub fn outcome(ok: bool, label: &str, detail: &str) {
    let text = line(if ok { "✓" } else { "!" }, label, detail);
    if styled() {
        eprintln!("\x1b[{}m{text}\x1b[0m", if ok { "36" } else { "33" });
    } else {
        eprintln!("{text}");
    }
}
pub fn progress(index: usize, total: usize, id: &str, fault: &str) {
    let count = format!("{index}/{total}");
    let detail = if id == fault {
        String::new()
    } else {
        clean(
            fault,
            if styled() {
                width().saturating_sub(35)
            } else {
                usize::MAX / 2
            },
        )
    };
    if styled() {
        let filled = if total == 0 {
            0
        } else {
            index.min(total).saturating_mul(10) / total
        };
        let bar = format!("{}{}", "━".repeat(filled), "─".repeat(10 - filled));
        let prefix = format!("{count} {bar}");
        eprintln!("\x1b[33m{}\x1b[0m", line(&prefix, id, &detail));
    } else {
        eprintln!("{}", line(&count, id, &detail));
    }
}
pub struct Spinner {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Spinner {
    pub fn start(label: &str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = if styled() {
            let stop = Arc::clone(&stop);
            let label = clean(label, width().saturating_sub(4));
            Some(thread::spawn(move || {
                let frames = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
                let mut i = 0;
                while !stop.load(Ordering::Relaxed) {
                    eprint!("\r\x1b[36m{}\x1b[0m {label}", frames[i % frames.len()]);
                    let _ = io::stderr().flush();
                    i += 1;
                    thread::park_timeout(Duration::from_millis(80));
                }
                eprint!("\r\x1b[2K");
                let _ = io::stderr().flush();
            }))
        } else {
            step(label, "");
            None
        };
        Self { stop, thread }
    }
}
impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sanitizes_and_truncates() {
        assert_eq!(clean("a\x1b[31m\nb", 20), "a [31m b");
        assert_eq!(clean("abcdef", 4), "abc…");
    }
    #[test]
    fn formats_empty_detail() {
        assert_eq!(line("·", "Ready", ""), "· Ready");
    }
}
