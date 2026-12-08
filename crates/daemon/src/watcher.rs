use crate::coordinator::Coordinator;
use std::time::Duration;
use sysinfo::{ProcessesToUpdate, System};

/// Run the polling loop with the given coordinator.
///
/// Reuses a single `sysinfo::System` instance across polls (refreshes processes each iteration).
/// Calls `shutdown()` each iteration; returns when it returns `true`.
/// Errors from `poll_once` are logged to stderr and the loop continues.
pub fn run_poll_loop<F>(
    coordinator: &mut Coordinator,
    interval: Duration,
    mut shutdown: F,
) -> anyhow::Result<()>
where
    F: FnMut() -> bool,
{
    let mut system = System::new_all();

    loop {
        if shutdown() {
            break;
        }

        // Refresh processes using the reused System instance
        system.refresh_processes(ProcessesToUpdate::All);

        match coordinator.poll_once(&system) {
            Ok(_) => {}
            Err(e) => {
                eprintln!("error during poll: {}", e);
            }
        }

        std::thread::sleep(interval);
    }

    Ok(())
}
