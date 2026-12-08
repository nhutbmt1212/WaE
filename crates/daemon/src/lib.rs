//! GameBoost daemon — poll-based watcher for game optimization sessions.

pub mod coordinator;
pub mod ipc;
pub mod watchdog;
pub mod watcher;

pub use coordinator::{Coordinator, PollOutcome};
pub use ipc::{send_command, send_command_to_pipe, spawn_server, spawn_server_with_options, ServerOptions};
pub use watchdog::run_watchdog;
pub use watcher::run_poll_loop;
