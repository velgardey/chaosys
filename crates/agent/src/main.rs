#[tokio::main]
async fn main() {
    if let Err(error) = chaosys_agent::serve().await {
        eprintln!("chaosys-agent: {error}");
        std::process::exit(1);
    }
}
