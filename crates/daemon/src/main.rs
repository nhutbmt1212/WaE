use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

mod autostart;
mod coordinator;
mod ipc;
mod watchdog;
mod watcher;

use autostart::{install, uninstall};
use coordinator::Coordinator;
use ipc::spawn_server;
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
    /// Install scheduled task for autostart on logon
    InstallAutostart {
        /// Path to config file (absolute path will be embedded in the task)
        #[arg(long, default_value = "config.toml")]
        config: PathBuf,
    },
    /// Uninstall scheduled task for autostart
    UninstallAutostart,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    // Handle watchdog subcommand
    if let Some(Command::Watchdog { session, parent }) = args.command {
        return run_watchdog(&session, parent);
    }

    // Handle autostart subcommands
    if let Some(Command::InstallAutostart { config }) = args.command {
        return install(Some(&config));
    }
    if let Some(Command::UninstallAutostart) = args.command {
        return uninstall();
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

    let coordinator = Coordinator::new(config_path, session_path);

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

    // Wrap coordinator in Arc<Mutex> for sharing with IPC server
    let coordinator = Arc::new(Mutex::new(coordinator));

    // Spawn IPC server thread
    let shutdown_flag_ipc = shutdown_flag.clone();
    let ipc_coordinator = coordinator.clone();
    let ipc_handle = spawn_server(ipc_coordinator, move || {
        shutdown_flag_ipc.load(Ordering::SeqCst)
    });

    // Run poll loop (pass Arc<Mutex<Coordinator>>, lock per iteration)
    let shutdown_flag_for_poll = shutdown_flag.clone();
    let shutdown_fn = move || shutdown_flag_for_poll.load(Ordering::SeqCst);
    let killswitch_requested = run_poll_loop(coordinator.clone(), interval, shutdown_fn)?;

    // If killswitch was triggered, signal shutdown to IPC thread before joining
    if killswitch_requested {
        shutdown_flag.store(true, Ordering::SeqCst);
    }

    // Signal IPC server to shutdown and wait for it (with timeout)
    eprintln!("info: waiting for IPC server to shut down...");
    let _ = ipc_handle.join();

    eprintln!("info: daemon shutting down");
    Ok(())
}
