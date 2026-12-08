use clap::{Parser, Subcommand};
use anyhow::{Context, Result};
use gameboost_core::config::Config;
use gameboost_core::registry_map::all_optimizers;
use gameboost_core::session::Session;
use gameboost_daemon::send_command;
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
    /// Show current optimization status (queries daemon if running, falls back to local tier support)
    Status,
    /// Trigger daemon killswitch: revert all optimizations and stop watchdog
    Killswitch,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Apply { config, game } => cmd_apply(config, game),
        Commands::Revert => cmd_revert(),
        Commands::Status => cmd_status(),
        Commands::Killswitch => cmd_killswitch(),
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
    // Try to query daemon first
    match send_command("status") {
        Ok(response) => {
            // Check if daemon returned an error (ok: false)
            if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                let error_msg = response.get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown error");
                return Err(anyhow::anyhow!("daemon error: {}", error_msg));
            }
            println!("daemon: connected");
            if let Some(tiers) = response.get("applied_tiers").and_then(|v| v.as_array()) {
                for tier in tiers {
                    if let Some(tier_str) = tier.as_str() {
                        println!("{}", tier_str);
                    }
                }
            }
            Ok(())
        }
        Err(e) => {
            // Fall back to local tier support listing
            eprintln!("daemon: not running (showing local tier support): {}", e);
            for optimizer in all_optimizers() {
                let supported = if optimizer.is_supported() { "supported" } else { "unsupported" };
                println!("{}: {}", optimizer.id(), supported);
            }
            Ok(())
        }
    }
}

/// Trigger daemon killswitch: revert all optimizations and stop watchdog
fn cmd_killswitch() -> Result<()> {
    let response = send_command("killswitch")
        .context("daemon not running (named pipe not found) — start gameboost-daemon first")?;

    // Check if daemon returned an error (ok: false)
    if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let error_msg = response.get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error");
        return Err(anyhow::anyhow!("daemon error: {}", error_msg));
    }

    // Print response JSON pretty
    let json_str = serde_json::to_string_pretty(&response)?;
    println!("{}", json_str);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn killswitch_subcommand_parses() {
        let cli = Cli::parse_from(["gameboostctl", "killswitch"]);
        assert!(matches!(cli.command, Commands::Killswitch));
    }

    #[test]
    fn status_subcommand_parses() {
        let cli = Cli::parse_from(["gameboostctl", "status"]);
        assert!(matches!(cli.command, Commands::Status));
    }

    #[test]
    fn apply_subcommand_parses() {
        let cli = Cli::parse_from(["gameboostctl", "apply", "--config", "test.toml", "--game", "TestGame"]);
        assert!(matches!(cli.command, Commands::Apply { ref config, ref game } if config.as_os_str() == "test.toml" && game == "TestGame"));
    }

    #[test]
    fn revert_subcommand_parses() {
        let cli = Cli::parse_from(["gameboostctl", "revert"]);
        assert!(matches!(cli.command, Commands::Revert));
    }

    /// Helper to check if a response indicates success (ok: true)
    fn response_ok(response: &serde_json::Value) -> Result<(), String> {
        if response.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            Ok(())
        } else {
            let error_msg = response.get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown error");
            Err(error_msg.to_string())
        }
    }

    #[test]
    fn response_ok_returns_ok_for_success_payload() {
        let response = json!({ "ok": true, "applied_tiers": [] });
        assert!(response_ok(&response).is_ok());
    }

    #[test]
    fn response_ok_returns_err_for_failure_payload() {
        let response = json!({ "ok": false, "error": "verification failed" });
        let err = response_ok(&response).unwrap_err();
        assert_eq!(err, "verification failed");
    }

    #[test]
    fn response_ok_returns_err_for_missing_ok_field() {
        let response = json!({ "applied_tiers": [] });
        let err = response_ok(&response).unwrap_err();
        assert_eq!(err, "unknown error");
    }

    #[test]
    fn response_ok_returns_err_for_ok_false_without_error_field() {
        let response = json!({ "ok": false });
        let err = response_ok(&response).unwrap_err();
        assert_eq!(err, "unknown error");
    }
}
