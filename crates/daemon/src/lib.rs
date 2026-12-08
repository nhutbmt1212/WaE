//! GameBoost daemon — poll-based watcher for game optimization sessions.

pub mod autostart;
pub mod coordinator;
pub mod ipc;
pub mod watchdog;
pub mod watcher;

pub use autostart::{build_install_args, build_uninstall_args, install, is_installed, uninstall};
pub use coordinator::{Coordinator, PollOutcome};
pub use ipc::{send_command, send_command_to_pipe, spawn_server, spawn_server_with_options, ServerOptions};
pub use watchdog::run_watchdog;
pub use watcher::run_poll_loop;
