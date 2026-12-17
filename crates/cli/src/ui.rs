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
pub fn help() {
    let fancy = styled() && io::stdout().is_terminal();
    let (accent, muted, reset) = if fancy {
        ("\x1b[1;36m", "\x1b[33m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    println!(
        r#"
  {accent}╭─╮ ╭╮  ╭─╮    CHAOSYS{reset}  {muted}v{version}{reset}
  {accent}╯ ╰─╯╰──╯ ╰{reset}    Test a failure. Verify recovery.

  {muted}QUICK START{reset}    chaosys lab
                 Run four isolated HTTP controls in this directory.

  {accent}Your application{reset}
    setup         Choose a dependency, request and fault interactively
    prepare APP_IMAGE APP_PORT VARIABLE_URL DEP_IMAGE DEP_PORT
                 Create a separate two-service fixture in chaosys-lab/
    bootstrap     Verify and load the packaged Docker images
    regress --record  Pin a passing readiness run as a local baseline
    regress       Rerun and compare against that baseline

  {accent}Project{reset}
    discover      Inventory local Compose and OpenAPI files
    init --compose --guided  Choose a dependency and draft an isolated plan
    compose init [APP VARIABLE] [--path /route] [--assert POINTER JSON] [--trace] [--seed N]
                 [--extended] [--max-ms N] [--ai-preview | --ai]
    test          Run the reviewed readiness checks and save a report
    compose plan  Preview dependency routing without starting Docker
    compose doctor  Validate isolation, Docker and local images
    compose run   Run exploratory tests inside a disposable project
    compose check  Evaluate readiness and archive evidence on the host
    check         Evaluate application readiness and save evidence
    report [UUID] Read a saved readiness report
    compare UUID  Compare a previous check to the latest
    init          Discover Compose services and create chaosys.yaml
    faults        Browse simulator faults and Docker incidents
    plan          Review the target, expectations and request counts
    doctor        Check agent readiness and the first baseline
    run [ID]      Run the whole plan or one experiment
    inspect [ID]  Read the latest report

  {accent}Tools{reset}
    agent         Serve a local dependency using CHAOSYS_TOKEN
    suggest --preview  Inspect the AI request offline
    suggest       Rank planned experiments through optional AI
    demo replication  Disconnect a Redis replica and verify convergence
    demo shop [faulty|fixed]   Compare order, inventory and payment evidence
    demo dependencies  Exercise PostgreSQL contention and Redis stale reads
    demo payments Test the running payment fixtures
    verify invariants FILE  Check JSON facts from stdin against a YAML policy
    verify incidents   Evaluate lab measurements from stdin

  Append {muted}--json{reset} for structured output. Set NO_COLOR for plain text.
"#,
        version = env!("CARGO_PKG_VERSION")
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
