use crate::blacklist::is_protected;
use crate::optimizer::{ApplyCtx, Optimizer};
use crate::process::exe_basename;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::{CloseHandle, GetLastError};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessAffinityMask, GetProcessInformation, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
    SetPriorityClass, SetProcessAffinityMask, SetProcessInformation,
    HIGH_PRIORITY_CLASS, PROCESS_CREATION_FLAGS, REALTIME_PRIORITY_CLASS,
};

const ERROR_INVALID_PARAMETER: u32 = 87;

/// Internal helper: check if a PID corresponds to a protected process.
/// Used by all three CPU game-side optimizers before attempting OpenProcess.
/// Returns an error if protected (game tiers error on protected).
pub(crate) fn ensure_not_protected(pid: u32) -> Result<()> {
    let exe_name = exe_basename(pid).unwrap_or_default();
    if is_protected(&exe_name) {
        bail!("process {} (pid {}) is protected", exe_name, pid);
    }
    Ok(())
}

/// Returns true if the given PID's executable basename is in the protected list.
/// Used by background CPU optimizers which skip protected processes silently.
pub(crate) fn is_protected_pid(pid: u32) -> bool {
    exe_basename(pid)
        .map(|name| is_protected(&name))
        .unwrap_or(false)
}

/// Returns true if the OpenProcess error indicates a genuinely stale PID (process gone).
/// Returns false for access denied or other errors that should be reported.
pub(crate) fn is_stale_pid_error() -> bool {
    let err = unsafe { GetLastError() };
    // ERROR_INVALID_PARAMETER (87) typically means the PID doesn't exist
    // Other "process gone" codes could be added here if needed
    err.0 == ERROR_INVALID_PARAMETER
}

/// Get the system processor count for affinity validation.
fn get_processor_count() -> usize {
    let mut sys_info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut sys_info) };
    sys_info.dwNumberOfProcessors as usize
}

/// Optimizer for CPU priority (cpu_priority)
pub struct PriorityOptimizer;

impl Optimizer for PriorityOptimizer {
    fn id(&self) -> &'static str {
        "cpu_priority"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let level = ctx
            .profile
            .tier_settings
            .get("cpu_priority")
            .and_then(|v| v.get("level"))
            .and_then(|v| v.as_str())
            .unwrap_or("high");

        let target_priority = match level {
            "high" => HIGH_PRIORITY_CLASS,
            "realtime" => REALTIME_PRIORITY_CLASS,
            _ => HIGH_PRIORITY_CLASS, // default to high
        };

        let mut entries = Vec::new();

        for &pid in &ctx.game_pids {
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

            // Set new priority
            let result = unsafe { SetPriorityClass(handle, target_priority) };

            if !result.is_ok() {
                unsafe { CloseHandle(handle) }.ok();
                bail!("SetPriorityClass failed for pid {}", pid);
            }

            // Verify the priority was actually changed using the SAME handle
            let new_priority = unsafe { GetPriorityClass(handle) };
            unsafe { CloseHandle(handle) }.ok();

            if new_priority != target_priority.0 {
                bail!("SetPriorityClass succeeded but priority not changed (got {:#x}, expected {:#x}) for pid {}", new_priority, target_priority.0, pid);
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

/// Optimizer for EcoQoS (cpu_ecoqos)
pub struct EcoQosOptimizer;

impl Optimizer for EcoQosOptimizer {
    fn id(&self) -> &'static str {
        "cpu_ecoqos"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut entries = Vec::new();

        for &pid in &ctx.game_pids {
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

            // Disable throttling: set ControlMask with EXECUTION_SPEED, StateMask = 0
            let new_state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                StateMask: 0,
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

/// Optimizer for CPU affinity (cpu_affinity)
pub struct AffinityOptimizer;

impl Optimizer for AffinityOptimizer {
    fn id(&self) -> &'static str {
        "cpu_affinity"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let reserved_cores = ctx
            .profile
            .tier_settings
            .get("cpu_affinity")
            .and_then(|v| v.get("reserved_cores"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64())
                    .map(|v| v as usize)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        if reserved_cores.is_empty() {
            return Ok(json!({ "entries": [] }));
        }

        // Validate reserved_cores against system processor count
        let processor_count = get_processor_count();
        for &core in &reserved_cores {
            if core >= processor_count {
                bail!("reserved_cores contains core index {} but system only has {} processors", core, processor_count);
            }
        }

        // Build mask from reserved cores
        let mut game_mask = 0usize;
        for core in &reserved_cores {
            game_mask |= 1 << core;
        }

        let mut entries = Vec::new();

        for &pid in &ctx.game_pids {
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

            // Get current affinity mask
            let mut old_mask = 0usize;
            let mut system_mask = 0usize;
            let result = unsafe { GetProcessAffinityMask(handle, &mut old_mask, &mut system_mask) };
            if !result.is_ok() {
                unsafe { CloseHandle(handle) }.ok();
                bail!("GetProcessAffinityMask failed for pid {}", pid);
            }

            // Set new affinity mask (game mask = ONLY reserved cores)
            let result = unsafe { SetProcessAffinityMask(handle, game_mask) };
            if !result.is_ok() {
                unsafe { CloseHandle(handle) }.ok();
                bail!("SetProcessAffinityMask failed for pid {}", pid);
            }

            // Verify the affinity mask actually stuck
            let mut verify_mask = 0usize;
            let mut verify_system_mask = 0usize;
            let verify_result = unsafe { GetProcessAffinityMask(handle, &mut verify_mask, &mut verify_system_mask) };
            unsafe { CloseHandle(handle) }.ok();

            if !verify_result.is_ok() || verify_mask != game_mask {
                bail!("SetProcessAffinityMask succeeded but mask not applied (got {:#x}, expected {:#x}) for pid {}", verify_mask, game_mask, pid);
            }

            entries.push(json!({ "pid": pid, "old_mask": old_mask }));
        }

        Ok(json!({ "entries": entries }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let entries = undo.get("entries").and_then(|e| e.as_array());
        if entries.is_none() {
            return Ok(());
        }

        for entry in entries.unwrap() {
            let pid = entry.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let old_mask = entry.get("old_mask").and_then(|v| v.as_u64()).unwrap_or(0) as usize;

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            if let Ok(handle) = handle {
                unsafe { SetProcessAffinityMask(handle, old_mask) }.ok();
                unsafe { CloseHandle(handle) }.ok();
            }
            // Stale PIDs are skipped silently
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// The gate runs before OpenProcess in every CPU optimizer. We can't open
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
