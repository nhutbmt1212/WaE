use crate::optimizer::{ApplyCtx, Optimizer};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessInformation, OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
    SetPriorityClass, SetProcessInformation, BELOW_NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS,
};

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
            // Blacklist check BEFORE OpenProcess — protected processes are skipped silently
            if super::cpu::is_protected_pid(pid) {
                continue;
            }

            // Open process with required access
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if super::cpu::is_stale_pid_error() {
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
                unsafe { SetPriorityClass(handle, PROCESS_CREATION_FLAGS(old_priority)) }.ok();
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
            // Blacklist check BEFORE OpenProcess — protected processes are skipped silently
            if super::cpu::is_protected_pid(pid) {
                continue;
            }

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => {
                    if super::cpu::is_stale_pid_error() {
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

#[cfg(test)]
mod tests {
    use crate::blacklist::is_protected;

    #[test]
    fn is_protected_pid_returns_true_for_protected_names() {
        // Test that the helper correctly identifies protected names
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
