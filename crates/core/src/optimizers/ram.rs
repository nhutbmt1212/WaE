use crate::blacklist::is_protected;
use crate::optimizer::{ApplyCtx, Optimizer};
use crate::process::exe_basename;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::{CloseHandle, GetLastError};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;

const ERROR_INVALID_PARAMETER: u32 = 87;

/// Optimizer for trimming background process working sets (ram_trim).
///
/// Calls `EmptyWorkingSet` on every `background_pids` PID that is not protected.
/// Trimming is best-effort and idempotent: calling it repeatedly is safe.
///
/// Undo blob shape: `{"trimmed_pids":[...]}` — list of PIDs that were successfully trimmed.
/// `revert` is a no-op returning `Ok(())` because working sets grow back naturally on demand.
pub struct WorkingSetTrimmer;

impl Optimizer for WorkingSetTrimmer {
    fn id(&self) -> &'static str {
        "ram_trim"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut trimmed_pids = Vec::new();

        for &pid in &ctx.background_pids {
            // Blacklist check BEFORE OpenProcess (same pattern as cpu.rs)
            let exe_name = exe_basename(pid).unwrap_or_default();
            if is_protected(&exe_name) {
                continue; // Skip protected processes silently
            }

            // Open process with required access for EmptyWorkingSet
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if is_stale_pid_error() {
                        continue; // Stale PID, skip silently (same as cpu.rs)
                    }
                    bail!("OpenProcess failed for pid {}: access denied or other error", pid);
                }
            };

            // Call EmptyWorkingSet to trim the working set
            let result = unsafe { EmptyWorkingSet(handle) };
            unsafe { CloseHandle(handle) }.ok();

            if !result.is_ok() {
                // EmptyWorkingSet failed (e.g., access denied) — error with pid
                bail!("EmptyWorkingSet failed for pid {}", pid);
            }

            trimmed_pids.push(pid);
        }

        Ok(json!({ "trimmed_pids": trimmed_pids }))
    }

    fn revert(&self, _undo: &Value) -> Result<()> {
        // No-op: working sets grow back naturally on demand.
        // The undo blob {"trimmed_pids":[...]} is kept for audit/debug purposes.
        Ok(())
    }
}

/// Returns true if the OpenProcess error indicates a genuinely stale PID (process gone).
/// Returns false for access denied or other errors that should be reported.
fn is_stale_pid_error() -> bool {
    let err = unsafe { GetLastError() };
    // ERROR_INVALID_PARAMETER (87) typically means the PID doesn't exist
    err.0 == ERROR_INVALID_PARAMETER
}

#[cfg(test)]
mod tests {
    #[test]
    fn gate_refuses_names_matching_protected_list() {
        assert!(crate::blacklist::is_protected("csrss.exe"));
        assert!(crate::blacklist::is_protected("LSASS.EXE"));
        assert!(crate::blacklist::is_protected("C:\\Windows\\System32\\lsass.exe"));
        assert!(!crate::blacklist::is_protected("cmd.exe"));
    }
}
