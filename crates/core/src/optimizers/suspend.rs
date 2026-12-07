use crate::optimizer::{ApplyCtx, Optimizer};
use crate::optimizers::cpu::{is_protected_pid, is_stale_pid_error};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};

/// NTSTATUS success code
const STATUS_SUCCESS: i32 = 0;

// NtSuspendProcess and NtResumeProcess are not in windows-rs, declare them ourselves
// Following the manual ntdll extern pattern from system.rs (NtSetTimerResolution)
#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(ProcessHandle: HANDLE) -> i32;
    fn NtResumeProcess(ProcessHandle: HANDLE) -> i32;
}

/// Optimizer for suspending background processes (sys_suspend_bg)
///
/// Suspends each background PID by calling NtSuspendProcess.
/// Undo blob format: {"entries":[{"pid":N}]} — one entry per pid we successfully suspended.
///
/// Approximation note: We record every pid we successfully call NtSuspendProcess on.
/// We do NOT detect if a process was already suspended before our call (NtSuspendProcess
/// increments the suspend count; detecting "already suspended" would require
/// NtQuerySystemInformation which adds complexity). The daemon applies tiers once,
/// so double-apply protection comes from the daemon level.
pub struct SuspendBgOptimizer;

impl Optimizer for SuspendBgOptimizer {
    fn id(&self) -> &'static str {
        "sys_suspend_bg"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut entries = Vec::new();

        for &pid in &ctx.background_pids {
            // Blacklist check BEFORE OpenProcess — protected processes are skipped silently
            if is_protected_pid(pid) {
                continue;
            }

            // Open process with PROCESS_SUSPEND_RESUME access
            let handle = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if is_stale_pid_error() {
                        continue; // stale PID, skip silently
                    }
                    bail!("OpenProcess failed for pid {}: access denied or other error", pid);
                }
            };

            // Suspend the process
            let status = unsafe { NtSuspendProcess(handle) };
            unsafe { CloseHandle(handle) }.ok();

            if status != STATUS_SUCCESS {
                bail!("NtSuspendProcess failed for pid {} with status 0x{:x}", pid, status);
            }

            // Record this pid as suspended (see approximation note above)
            entries.push(json!({ "pid": pid }));
        }

        Ok(json!({ "entries": entries }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        // Validate undo structure: must be an object with "entries" array
        // Missing or empty entries -> Ok (no-op)
        let entries = match undo
            .as_object()
            .and_then(|o| o.get("entries"))
            .and_then(|e| e.as_array())
        {
            Some(e) => e,
            None => return Ok(()),
        };

        if entries.is_empty() {
            return Ok(());
        }

        for entry in entries {
            let pid = entry.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if pid == 0 {
                continue; // Skip invalid entries
            }

            // Open process with PROCESS_SUSPEND_RESUME access
            let handle = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    // Review Focus #1: process exited while suspended
                    // ERROR_INVALID_PARAMETER (87) = stale PID, skip silently
                    if is_stale_pid_error() {
                        continue;
                    }
                    // Other OpenProcess failures (e.g., access denied) are errors
                    bail!("OpenProcess failed for pid {} during revert: access denied or other error", pid);
                }
            };

            // Resume the process
            let status = unsafe { NtResumeProcess(handle) };
            unsafe { CloseHandle(handle) }.ok();

            if status != STATUS_SUCCESS {
                bail!("NtResumeProcess failed for pid {} with status 0x{:x}", pid, status);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blacklist::is_protected;

    #[test]
    fn is_protected_pid_returns_true_for_protected_names() {
        assert!(is_protected("csrss.exe"));
        assert!(is_protected("LSASS.EXE"));
        assert!(is_protected("C:\\Windows\\System32\\lsass.exe"));
        assert!(is_protected("wininit.exe"));
        assert!(is_protected("services.exe"));
    }

    #[test]
    fn is_protected_pid_returns_false_for_normal_names() {
        assert!(!is_protected("cmd.exe"));
        assert!(!is_protected("notepad.exe"));
        assert!(!is_protected("game.exe"));
    }
}
