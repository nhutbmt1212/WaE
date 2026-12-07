use crate::blacklist::is_protected;
use crate::optimizer::{ApplyCtx, Optimizer};
use crate::process::exe_basename;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::{CloseHandle, GetLastError};
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessInformation, OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
    SetPriorityClass, SetProcessInformation, BELOW_NORMAL_PRIORITY_CLASS,
};

const ERROR_INVALID_PARAMETER: u32 = 87;

/// Returns true if the OpenProcess error indicates a genuinely stale PID (process gone).
/// Returns false for access denied or other errors that should be reported.
fn is_stale_pid_error() -> bool {
    let err = unsafe { GetLastError() };
    // ERROR_INVALID_PARAMETER (87) typically means the PID doesn't exist
    err.0 == ERROR_INVALID_PARAMETER
}

/// Optimizer for background CPU priority (cpu_priority_bg)
/// Sets BELOW_NORMAL_PRIORITY_CLASS on each background PID.
pub struct CpuPriorityBgOptimizer;

impl Optimizer for CpuPriorityBgOptimizer {
    fn id(&self) -> &'static str {
        "cpu_priority_bg"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut entries = Vec::new();

        for &pid in &ctx.background_pids {
            // Blacklist check BEFORE OpenProcess
            ensure_not_protected(pid)?;

            // Open process with required access
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if is_stale_pid_error() {
                        continue; // stale PID, skip silently
                    }
                    bail!("OpenProcess failed for pid {}: access denied or other error", pid);
                }
            };

            // Get current priority
            let old_priority = unsafe { GetPriorityClass(handle) };

            // Set new priority to BELOW_NORMAL
            let result = unsafe { SetPriorityClass(handle, BELOW_NORMAL_PRIORITY_CLASS) };

            if !result.is_ok() {
                unsafe { CloseHandle(handle) }.ok();
                bail!("SetPriorityClass failed for pid {}", pid);
            }

            // Verify the priority was actually changed using the SAME handle
            let new_priority = unsafe { GetPriorityClass(handle) };
            unsafe { CloseHandle(handle) }.ok();

            if new_priority != BELOW_NORMAL_PRIORITY_CLASS.0 {
                bail!("SetPriorityClass succeeded but priority not changed (got {:#x}, expected {:#x}) for pid {}", new_priority, BELOW_NORMAL_PRIORITY_CLASS.0, pid);
            }

            entries.push(json!({ "pid": pid, "old_priority": old_priority }));
        }

        Ok(json!({ "entries": entries }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        // Validate undo structure: must be an object with "entries" array
        let entries = undo
            .as_object()
            .and_then(|o| o.get("entries"))
            .and_then(|e| e.as_array())
            .context("undo blob must be an object with 'entries' array")?;

        for entry in entries {
            let pid = entry.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let old_priority = entry.get("old_priority").and_then(|v| v.as_u64()).unwrap_or(0) as u32;

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            if let Ok(handle) = handle {
                unsafe { SetPriorityClass(handle, windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(old_priority)) }.ok();
                unsafe { CloseHandle(handle) }.ok();
            }
            // Stale PIDs are skipped silently
        }
        Ok(())
    }
}

/// Optimizer for background EcoQoS (cpu_ecoqos_bg)
/// Forces EcoQoS ON (throttling enabled) on each background PID.
pub struct CpuEcoqosBgOptimizer;

impl Optimizer for CpuEcoqosBgOptimizer {
    fn id(&self) -> &'static str {
        "cpu_ecoqos_bg"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut entries = Vec::new();

        for &pid in &ctx.background_pids {
            // Blacklist check BEFORE OpenProcess
            ensure_not_protected(pid)?;

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if is_stale_pid_error() {
                        continue; // stale PID, skip silently
                    }
                    bail!("OpenProcess failed for pid {}: access denied or other error", pid);
                }
            };

            // Get current power throttling state (MUST succeed to snapshot exact state for revert)
            let mut old_state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: 0,
                StateMask: 0,
            };
            let result = unsafe {
                GetProcessInformation(
                    handle,
                    ProcessPowerThrottling,
                    &mut old_state as *mut _ as *mut _,
                    std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                )
            };
            if !result.is_ok() {
                unsafe { CloseHandle(handle) }.ok();
                bail!("GetProcessInformation failed for pid {}: cannot snapshot power throttling state", pid);
            }

            let had_override = old_state.ControlMask != 0;

            // Force EcoQoS ON (throttling enabled): ControlMask = EXECUTION_SPEED, StateMask = EXECUTION_SPEED
            let new_state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            };
            let result = unsafe {
                SetProcessInformation(
                    handle,
                    ProcessPowerThrottling,
                    &new_state as *const _ as *const _,
                    std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                )
            };
            unsafe { CloseHandle(handle) }.ok();

            if !result.is_ok() {
                bail!("SetProcessInformation failed for pid {}", pid);
            }

            // Store full old state for exact revert
            entries.push(json!({
                "pid": pid,
                "had_override": had_override,
                "old_control_mask": old_state.ControlMask,
                "old_state_mask": old_state.StateMask,
            }));
        }

        Ok(json!({ "entries": entries }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        // Validate undo structure: must be an object with "entries" array
        let entries = undo
            .as_object()
            .and_then(|o| o.get("entries"))
            .and_then(|e| e.as_array())
            .context("undo blob must be an object with 'entries' array")?;

        for entry in entries {
            let pid = entry.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let had_override = entry.get("had_override").and_then(|v| v.as_bool()).unwrap_or(false);

            // Read old masks from undo blob (backward compatible: missing = 0)
            let old_control_mask = entry.get("old_control_mask").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let old_state_mask = entry.get("old_state_mask").and_then(|v| v.as_u64()).unwrap_or(0) as u32;

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            if let Ok(handle) = handle {
                if had_override {
                    // Restore exact prior state
                    let restore_state = PROCESS_POWER_THROTTLING_STATE {
                        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                        ControlMask: old_control_mask,
                        StateMask: old_state_mask,
                    };
                    unsafe { SetProcessInformation(handle, ProcessPowerThrottling, &restore_state as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) }.ok();
                } else {
                    // No prior override: clear it
                    let clear_state = PROCESS_POWER_THROTTLING_STATE {
                        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                        ControlMask: 0,
                        StateMask: 0,
                    };
                    unsafe { SetProcessInformation(handle, ProcessPowerThrottling, &clear_state as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) }.ok();
                }
                unsafe { CloseHandle(handle) }.ok();
            }
            // Stale PIDs are skipped silently
        }
        Ok(())
    }
}

/// Internal helper: check if a PID corresponds to a protected process.
/// Used by all background CPU optimizers before attempting OpenProcess.
/// Protected processes are skipped silently (continue).
fn ensure_not_protected(pid: u32) -> Result<()> {
    let exe_name = exe_basename(pid).unwrap_or_default();
    if is_protected(&exe_name) {
        bail!("process {} (pid {}) is protected", exe_name, pid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The gate runs before OpenProcess in every background CPU optimizer. We can't open
    /// a real csrss/lsass in tests, but the gate decides purely on the exe
    /// basename that exe_basename(pid) resolves — here we pin that decision
    /// through is_protected, which the gate delegates to.
    #[test]
    fn gate_refuses_names_matching_protected_list() {
        assert!(crate::blacklist::is_protected("csrss.exe"));
        assert!(crate::blacklist::is_protected("LSASS.EXE"));
        assert!(crate::blacklist::is_protected("C:\\Windows\\System32\\lsass.exe"));
        assert!(!crate::blacklist::is_protected("cmd.exe"));
    }
}
