use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

mod coordinator;
mod watchdog;
mod watcher;

use coordinator::Coordinator;
use watchdog::run_watchdog;
use watcher::run_poll_loop;

#[derive(Parser, Debug)]
#[command(name = "gameboost-daemon", version, about = "GameBoost daemon - watches for games and applies optimizations")]
struct Args {
    /// Path to config file
    #[arg(long, default_value = "config.toml")]
    config: PathBuf,

    /// Path to session file
    #[arg(long, default_value = "session.json")]
    session: PathBuf,

    /// Poll interval in seconds (minimum 1)
    #[arg(long, default_value = "1")]
    interval: u64,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Watchdog process: waits for parent daemon to die and reverts session
    Watchdog {
        /// Path to session file
        #[arg(long)]
        session: PathBuf,

        /// Parent process PID to watch
        #[arg(long)]
        parent: u32,
    },
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    // Handle watchdog subcommand
    if let Some(Command::Watchdog { session, parent }) = args.command {
        return run_watchdog(&session, parent);
    }

    // Main daemon mode
    let config_path = args.config;
    let session_path = args.session;
    // Clamp interval to minimum 1 second to avoid busy loop
    let interval_secs = args.interval.max(1);
    let interval = std::time::Duration::from_secs(interval_secs);

    // Set up Ctrl-C handler
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let shutdown_flag_clone = shutdown_flag.clone();

    ctrlc::set_handler(move || {
        shutdown_flag_clone.store(true, Ordering::SeqCst);
    })
    .expect("failed to set Ctrl-C handler");

    let mut coordinator = Coordinator::new(config_path, session_path);

    // Boot restore: revert any leftover session from previous run
    match coordinator.boot_restore() {
        Ok(count) if count > 0 => {
            eprintln!("info: boot restore reverted {} tiers", count);
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!("warning: boot restore failed: {}", e);
        }
    }

    // Run poll loop
    let shutdown_fn = move || shutdown_flag.load(Ordering::SeqCst);
    run_poll_loop(&mut coordinator, interval, shutdown_fn)?;

    eprintln!("info: daemon shutting down");
    Ok(())
}
