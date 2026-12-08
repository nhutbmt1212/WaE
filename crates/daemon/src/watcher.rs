use crate::coordinator::Coordinator;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysinfo::{ProcessesToUpdate, System};

/// Run the polling loop with the given coordinator.
///
/// Reuses a single `sysinfo::System` instance across polls (refreshes processes each iteration).
/// Calls `shutdown()` each iteration; returns when it returns `true`.
/// Errors from `poll_once` are logged to stderr and the loop continues.
///
/// Locks the coordinator mutex only for each poll_once call, not across the entire loop.
///
/// Returns `Ok(true)` if killswitch was triggered (daemon should shut down),
/// `Ok(false)` if shutdown() ended the loop normally (Ctrl-C or other signal).
pub fn run_poll_loop<F>(
    coordinator: Arc<Mutex<Coordinator>>,
    interval: Duration,
    mut shutdown: F,
) -> anyhow::Result<bool>
where
    F: FnMut() -> bool,
{
    let mut system = System::new_all();

    loop {
        if shutdown() {
            break;
        }

        // Refresh processes AND system info using the reused System instance
        system.refresh_processes(ProcessesToUpdate::All);
        system.refresh_memory();
        system.refresh_cpu_usage();

        // Compute CPU and RAM percentages
        let cpu_percent = system.global_cpu_usage();
        let total_mem = system.total_memory() as f32;
        let used_mem = system.used_memory() as f32;
        let ram_percent = if total_mem > 0.0 { (used_mem / total_mem) * 100.0 } else { 0.0 };

        // Lock coordinator only for the poll_once call and update_system_usage
        let mut coord_guard = coordinator.lock().unwrap();
        coord_guard.update_system_usage(cpu_percent, ram_percent);
        match coord_guard.poll_once(&system) {
            Ok(_) => {}
            Err(e) => {
                eprintln!("error during poll: {}", e);
            }
        }
        // Check if killswitch was triggered during poll_once
        if coord_guard.killswitch_triggered() {
            return Ok(true);
        }
        // Lock released here

        std::thread::sleep(interval);
    }

    Ok(false)
}
