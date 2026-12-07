use clap::{Parser, Subcommand};
use anyhow::Result;

#[derive(Parser)]
#[command(name = "gameboostctl", version, about = "GameBoost CLI — Windows 11 game optimizer")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Apply optimization profile
    Apply,
    /// Revert applied optimizations
    Revert,
    /// Show current optimization status
    Status,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Apply => todo!("apply"),
        Commands::Revert => todo!("revert"),
        Commands::Status => todo!("status"),
    }
}