mod archive;
mod check;
mod engine;
mod history;
mod html;
mod incidents;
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
        ["verify", "incidents"] => return incidents::verify(json),
        ["demo", "payments"] => return payments::demo(json).await,
        // The parent holds the only writer. Even SIGKILL of the CLI closes
        // this pipe, so an orphan cannot keep the simulator ports occupied.
        ["__private-agent"] => {
            std::thread::spawn(|| {
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                std::process::exit(0);
            });
            chaosys_agent::serve().await.map(|_| 0)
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
