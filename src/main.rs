use aeon::cli::Cli;
use clap::Parser;

mod isolation;

fn main() {
    let cli = Cli::parse();
    // Re-exec before starting any threads, touching the home or recovering jobs.
    let result = if cli.isolate_signals() { isolation::enter() } else { run(cli) };
    if let Err(err) = result {
        eprintln!("aeon: {err:#}");
        std::process::exit(1);
    }
}

#[tokio::main]
async fn run(cli: Cli) -> anyhow::Result<()> {
    aeon::cli::run(cli).await
}
