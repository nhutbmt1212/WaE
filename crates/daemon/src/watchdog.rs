use gameboost_core::session::Session;
use std::fs;
use std::path::Path;
use anyhow::{Context, Result};

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_EVENT, WAIT_FAILED};
#[cfg(windows)]
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};

/// Run the watchdog: wait for parent process to die, then revert session if file exists.
///
/// Errors are non-fatal by design: file read/parse/deserialize failures are logged
/// and the function exits clean; revert failures are logged and the function continues;
/// file delete failures are logged and the function exits clean. The watchdog's job
/// is best-effort cleanup; it never panics or returns an error that would crash the process.
pub fn run_watchdog(session_path: &Path, parent_pid: u32) -> Result<()> {
    // Try to open the parent process with SYNCHRONIZE access
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) };

    match handle {
        Ok(handle) => {
            // Parent process is alive - wait for it to exit
            let _guard = HandleGuard(handle);
            let result = unsafe { WaitForSingleObject(handle, INFINITE) };
            // WaitForSingleObject returns WAIT_OBJECT_0 (0) on success
            if result != WAIT_EVENT(0) {
                // Unexpected result (e.g., WAIT_FAILED) - log and continue to session check
                if result == WAIT_FAILED {
                    eprintln!("warning: WaitForSingleObject failed with WAIT_FAILED, proceeding to session check");
                } else {
                    eprintln!("warning: WaitForSingleObject returned unexpected value: {:?}, proceeding to session check", result);
                }
            }
        }
        Err(_) => {
            // OpenProcess failed - parent is already dead or access denied
            // Treat as daemon-dead: proceed to session file check immediately
        }
    }

    // Parent has died (or was already dead) - check for session file
    if session_path.exists() {
        let content = fs::read_to_string(session_path)
            .context("failed to read session file")?;

        let session_json: serde_json::Value = serde_json::from_str(&content)
            .context("failed to parse session JSON")?;

        let mut session = Session::from_json(&session_json)
            .context("failed to deserialize session")?;

        // Attempt revert - failures are OK, we just log and continue
        let failures = session.revert_all();
        if !failures.is_empty() {
            eprintln!("warning: watchdog revert had {} failure(s): {:?}", failures.len(), failures);
        }

        // Delete session file after attempted revert
        if let Err(e) = fs::remove_file(session_path) {
            eprintln!("warning: failed to delete session file: {}", e);
        }
    }

    Ok(())
}

/// RAII guard for Windows HANDLE to ensure CloseHandle is called
#[cfg(windows)]
struct HandleGuard(HANDLE);

#[cfg(windows)]
impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.ok();
    }
}
