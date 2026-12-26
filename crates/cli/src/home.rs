//! One explicit choice, using the same handlers and exit codes as the CLI.
use crate::{ai_config, onboarding, ui, wizard, workflow};
use chaosys_core::{faults::CATALOG, incidents::SUITE};

pub async fn run(json: bool) -> Result<u8, String> {
    if json {
        return Err("Home is interactive. Run a command such as chaosys faults --json.".into());
    }
    ui::banner("Home");
    for (label, detail) in [
        (" 1  lab", "Run local HTTP controls and save results"),
        (" 2  discover", "Scan Compose and OpenAPI files offline"),
        (" 3  setup", "Draft a plan without AI"),
        (" 4  plan", "Review your plan offline"),
        (
            " 5  doctor",
            "Probe a baseline or check Docker prerequisites",
        ),
        (" 6  inspect", "View the latest lab or exploratory result"),
        (" 7  report", "View the latest readiness report"),
        (" 8  faults", "Search HTTP faults and Docker incidents"),
        (" 9  demos", "List demo commands without running them"),
        ("10  config show", "Review settings"),
        ("11  config ai", "Configure optional AI"),
        (
            "12  setup --ai",
            "Review the AI request before deciding to send",
        ),
        ("13  analyze", "Map repository and schema hints offline"),
        ("14  start", "Choose privacy and get a recommended plan"),
        (
            "15  suite",
            "Review dependency coverage and isolated controls",
        ),
        (" 0  quit", "Exit without changes"),
    ] {
        ui::menu_item(label, detail);
    }
    while let Some(choice) = onboarding::read_answer("Choose [0]")? {
        let action = match choice.as_str() {
            "" | "0" | "q" => break,
            "1" => "lab",
            "2" => return onboarding::discover(false),
            "3" => return wizard::setup(false).await,
            "4" => "plan",
            "5" => "doctor",
            "6" => "inspect",
            "7" => "report",
            "8" => {
                let Some(query) = onboarding::read_answer("Search [all]")? else {
                    break;
                };
                return faults(&query, false);
            }
            "9" => {
                ui::demos();
                break;
            }
            "10" => return ai_config::dispatch(&["show"], false),
            "11" => return ai_config::dispatch(&["ai"], false),
            "12" => return wizard::assisted(false, false).await,
            "15" => return crate::suite::dispatch(&[], false).await,
            "14" => return crate::start::run(false).await,
            "13" => return crate::analysis::run(&[], false).await,
            _ => {
                ui::step("Try again", "Choose a number from 0 to 15");
                continue;
            }
        };
        return workflow::dispatch(&[action], false).await;
    }
    Ok(0)
}

pub fn faults(query: &str, json: bool) -> Result<u8, String> {
    let query = query.trim().to_ascii_lowercase();
    let matches = |text: &str| text.to_ascii_lowercase().contains(&query);
    let http: Vec<_> = CATALOG
        .iter()
        .filter(|f| matches(f.id) || matches(f.description))
        .collect();
    let docker: Vec<_> = SUITE
        .iter()
        .filter(|s| matches(s.id) || matches(s.metric))
        .collect();
    if json {
        println!(
            "{}",
            serde_json::json!({"faults":http,"docker_controls":docker})
        );
    } else {
        if !http.is_empty() {
            ui::banner("HTTP simulator");
            for fault in &http {
                ui::menu_item(fault.id, fault.description);
            }
        }
        if !docker.is_empty() {
            ui::banner("Docker incidents");
            for scenario in &docker {
                ui::menu_item(scenario.id, scenario.metric);
            }
        }
        if http.is_empty() && docker.is_empty() {
            ui::step("No matches", "Run chaosys faults to see all controls");
        }
    }
    Ok(0)
}
