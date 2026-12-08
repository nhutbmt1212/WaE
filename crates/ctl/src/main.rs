use clap::{Parser, Subcommand};
use anyhow::{Context, Result};
use gameboost_core::config::Config;
use gameboost_core::registry_map::all_optimizers;
use gameboost_core::session::Session;
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "gameboostctl", version, about = "GameBoost CLI — Windows 11 game optimizer")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Apply optimization profile
    Apply {
        /// Path to config TOML file
        #[arg(long, value_name = "PATH")]
        config: PathBuf,
        /// Game profile name (exact match)
        #[arg(long, value_name = "NAME")]
        game: String,
    },
    /// Revert applied optimizations
    Revert,
    /// Show current optimization status
    Status,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Apply { config, game } => cmd_apply(config, game),
        Commands::Revert => cmd_revert(),
        Commands::Status => cmd_status(),
    }
}

fn cmd_apply(config_path: PathBuf, game_name: String) -> Result<()> {
    // Load config
    let config = Config::load(&config_path)
        .with_context(|| format!("failed to load config from {}", config_path.display()))?;

    // Find profile by exact name
    let profile = config.games.iter()
        .find(|p| p.name == game_name)
        .with_context(|| format!("game profile '{}' not found in config", game_name))?;

    // Start session
    let session = Session::start(profile, &config.settings)
        .with_context(|| format!("failed to start session for game '{}'", game_name))?;

    // Print applied tier IDs (one per line)
    for tier in session.applied_tiers() {
        println!("{}", tier);
    }

    // Log any warnings from session start
    for warning in session.warnings() {
        eprintln!("warning: {}", warning);
    }

    // Write session JSON to gameboost-session.json in cwd
    let session_json = session.to_json();
    let json_str = serde_json::to_string_pretty(&session_json)?;
    fs::write("gameboost-session.json", json_str)
        .context("failed to write gameboost-session.json")?;

    Ok(())
}

fn cmd_revert() -> Result<()> {
    // Read session JSON from cwd
    let session_path = PathBuf::from("gameboost-session.json");
    let json_str = fs::read_to_string(&session_path)
        .with_context(|| format!("failed to read {} (run 'apply' first)", session_path.display()))?;

    let session_json: serde_json::Value = serde_json::from_str(&json_str)
        .context("failed to parse gameboost-session.json")?;

    // Reconstruct session
    let mut session = Session::from_json(&session_json)
        .context("failed to reconstruct session from JSON")?;

    // Count original applied tiers from JSON
    let original_count = session_json.get("applied")
        .and_then(|a| a.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    // Revert all
    let failures = session.revert_all();

    // Print failures
    for (tier, error) in &failures {
        eprintln!("{}: {}", tier, error);
    }

    // Print summary
    let reverted_count = original_count - failures.len();
    println!("reverted {} tiers", reverted_count);

    Ok(())
}

fn cmd_status() -> Result<()> {
    for optimizer in all_optimizers() {
        let supported = if optimizer.is_supported() { "supported" } else { "unsupported" };
        println!("{}: {}", optimizer.id(), supported);
    }
    Ok(())
}
