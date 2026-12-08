//! GameBoost daemon — poll-based watcher for game optimization sessions.

pub mod coordinator;
pub mod watchdog;
pub mod watcher;

pub use coordinator::{Coordinator, PollOutcome};
pub use watchdog::run_watchdog;
pub use watcher::run_poll_loop;
