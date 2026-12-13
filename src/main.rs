use clap::Parser;

#[tokio::main]
async fn main() {
    let cli = agora::cli::Cli::parse();
    if let Err(err) = agora::cli::run(cli).await {
        eprintln!("agora: {err:#}");
        std::process::exit(1);
    }
}
