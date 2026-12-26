mod advisor;
mod ai_config;
mod analysis;
mod archive;
mod bootstrap;
mod check;
mod compose;
mod contract;
#[cfg(any(unix, windows))]
mod docker;
mod engine;
mod fixture;
mod history;
mod home;
mod html;
mod incidents;
mod invariants;
mod inventory;
#[cfg(any(unix, windows))]
mod lab;
mod onboarding;
mod payments;
mod recipe;
mod regression;
mod replication;
mod run_report;
mod session;
mod start;
mod suggest;
mod suite;
mod ui;
mod wizard;
mod workflow;
mod workload;

use std::{env, io::IsTerminal, process::ExitCode};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args: Vec<_> = env::args().skip(1).collect();
    let json = args.last().is_some_and(|s| s == "--json");
    if json {
        args.pop();
    }
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        [] if !json
            && std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && std::io::stderr().is_terminal()
            && env::var_os("CI").is_none() =>
        {
            start::run(false).await
        }
        ["start"] => start::run(json).await,
        [] | ["help" | "--help" | "-h"] | ["demo", "payments", "--help" | "-h"] => {
            ui::help();
            return ExitCode::SUCCESS;
        }
        #[cfg(any(unix, windows))]
        ["demo", "dependencies"] => lab::dependencies(json).await,
        #[cfg(any(unix, windows))]
        ["demo", "shop"] | ["demo", "shop", _] => {
            lab::shop::demo(words.get(2).copied(), json).await
        }
        ["--version" | "-V" | "version"] => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"version":env!("CARGO_PKG_VERSION")})
                );
            } else {
                println!("chaosys {}", env!("CARGO_PKG_VERSION"));
            }
            Ok(0)
        }
        ["bootstrap"] => bootstrap::bootstrap(json).await,
        ["home"] => home::run(json).await,
        ["suite", args @ ..] => suite::dispatch(args, json).await,
        ["faults", query] => home::faults(query, json),
        ["config", args @ ..] => ai_config::dispatch(args, json),
        ["setup", "--ai-preview"] => wizard::assisted(true, json).await,
        ["setup", "--ai"] => wizard::assisted(false, json).await,
        ["setup"] => wizard::setup(json).await,
        ["prepare", "--node", args @ ..] => recipe::prepare(args, json).await,
        ["prepare", args @ ..] => fixture::prepare(args, json),
        ["regress"]
        | ["regress", "--record"]
        | ["regress", "--allow-writes"]
        | ["regress", "--record", "--allow-writes"] => {
            regression::run(
                words.contains(&"--record"),
                json,
                words.contains(&"--allow-writes"),
            )
            .await
        }
        ["test" | "check", "--allow-writes"] => compose::approved(json).await,
        ["demo", "replication"] => replication::demo(json).await,
        ["demo", "outage"] => replication::outage(json).await,
        ["demo", "postgres"] => lab::transactions::demo(json).await,
        ["verify", "invariants", path] => invariants::verify(path, json),
        ["verify", "incidents"] => return incidents::verify(json),
        ["verify", lab @ ("quorum" | "pods")] => incidents::cluster(lab, json),
        ["demo", "payments"] => return payments::demo(json).await,
        ["compose", "init", rest @ ..] | ["init", "--compose", rest @ ..] => {
            onboarding::init(rest, json).await
        }
        ["discover"] => onboarding::discover(json),
        ["analyze", args @ ..] => analysis::run(args, json).await,
        ["compose", action] => compose::dispatch(action, json).await,
        ["__compose-worker-v1", upstream] => compose::worker(upstream, false).await,
        ["__compose-worker-v1", upstream, "--allow-writes"] => {
            compose::worker(upstream, true).await
        }
        // The parent holds the only writer. Even SIGKILL of the CLI closes
        // this pipe, so an orphan cannot keep the simulator ports occupied.
        ["__private-agent"] | ["__private-agent", _] => {
            std::thread::spawn(|| {
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                std::process::exit(0);
            });
            match words.get(1) {
                Some(upstream) => chaosys_agent::serve_with_upstream(upstream).await,
                None => chaosys_agent::serve().await,
            }
            .map(|_| 0)
        }
        ["agent"] => {
            if !json {
                ui::banner("Local agent");
                ui::step("Dependency", "http://127.0.0.1:47112/");
            }
            chaosys_agent::serve().await.map(|_| 0)
        }
        _ => workflow::dispatch(&words, json).await,
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if json {
                println!("{}", serde_json::json!({"verdict":"ERROR","error":error}));
            } else {
                ui::outcome(false, "Error", &error);
            }
            ExitCode::from(2)
        }
    }
}
