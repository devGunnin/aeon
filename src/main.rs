use clap::Parser;

#[tokio::main]
async fn main() {
    let cli = aeon::cli::Cli::parse();
    if let Err(err) = aeon::cli::run(cli).await {
        eprintln!("aeon: {err:#}");
        std::process::exit(1);
    }
}
