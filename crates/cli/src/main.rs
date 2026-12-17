mod archive;
mod check;
mod compose;
#[cfg(unix)]
mod docker;
mod engine;
mod history;
mod html;
mod incidents;
mod invariants;
#[cfg(unix)]
mod lab;
mod onboarding;
mod payments;
mod run_report;
mod session;
mod suggest;
mod ui;
mod workflow;
mod workload;

use std::{env, process::ExitCode};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args: Vec<_> = env::args().skip(1).collect();
    let json = args.last().is_some_and(|s| s == "--json");
    if json {
        args.pop();
    }
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        [] | ["--help" | "-h"] | ["demo", "payments", "--help" | "-h"] => {
            ui::help();
            return ExitCode::SUCCESS;
        }
        #[cfg(unix)]
        ["demo", "dependencies"] => lab::dependencies(json).await,
        #[cfg(unix)]
        ["demo", "shop"] | ["demo", "shop", _] => {
            lab::shop::demo(words.get(2).copied(), json).await
        }
        ["verify", "invariants", path] => invariants::verify(path, json),
        ["verify", "incidents"] => return incidents::verify(json),
        ["demo", "payments"] => return payments::demo(json).await,
        ["compose", "init", rest @ ..] | ["init", "--compose", rest @ ..] => {
            onboarding::init(rest, json).await
        }
        ["discover"] => onboarding::discover(json),
        ["compose", action] => compose::dispatch(action, json).await,
        ["__compose-worker-v1", upstream] => compose::worker(upstream).await,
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
