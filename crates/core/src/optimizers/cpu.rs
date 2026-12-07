use crate::blacklist::is_protected;
use crate::optimizer::{ApplyCtx, Optimizer};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessAffinityMask, GetProcessInformation, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
    SetPriorityClass, SetProcessAffinityMask, SetProcessInformation,
    HIGH_PRIORITY_CLASS, PROCESS_CREATION_FLAGS, REALTIME_PRIORITY_CLASS,
};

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
            // Skip stale PIDs (process gone)
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => continue, // stale PID, skip silently
            };

            // Check if process is protected
            let exe_name = crate::process::exe_basename(pid).unwrap_or_default();
            if is_protected(&exe_name) {
                unsafe { CloseHandle(handle) }.ok();
                bail!("process {} (pid {}) is protected", exe_name, pid);
            }

            // Get current priority
            let old_priority = unsafe { GetPriorityClass(handle) };

            // Set new priority
            let result = unsafe { SetPriorityClass(handle, target_priority) };
            unsafe { CloseHandle(handle) }.ok();

            if !result.is_ok() {
                bail!("SetPriorityClass failed for pid {}", pid);
            }

            // Verify the priority was actually changed (Windows may silently ignore REALTIME_PRIORITY_CLASS without privilege)
            let verify_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
            if let Ok(verify_handle) = verify_handle {
                let new_priority = unsafe { GetPriorityClass(verify_handle) };
                unsafe { CloseHandle(verify_handle) }.ok();
                if new_priority != target_priority.0 {
                    bail!("SetPriorityClass succeeded but priority not changed (got {:#x}, expected {:#x}) for pid {}", new_priority, target_priority.0, pid);
                }
            }

            entries.push(json!({ "pid": pid, "old_priority": old_priority }));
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
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => continue, // stale PID, skip silently
            };

            // Check if process is protected
            let exe_name = crate::process::exe_basename(pid).unwrap_or_default();
            if is_protected(&exe_name) {
                unsafe { CloseHandle(handle) }.ok();
                bail!("process {} (pid {}) is protected", exe_name, pid);
            }

            // Get current power throttling state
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
            let had_override = result.is_ok() && old_state.ControlMask != 0;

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

            entries.push(json!({ "pid": pid, "had_override": had_override }));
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
            let _had_override = entry.get("had_override").and_then(|v| v.as_bool()).unwrap_or(false);

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            if let Ok(handle) = handle {
                // Clear the override by setting ControlMask = 0
                let clear_state = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: 0,
                    StateMask: 0,
                };
                unsafe { SetProcessInformation(handle, ProcessPowerThrottling, &clear_state as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) }.ok();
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

        // Build mask from reserved cores
        let mut game_mask = 0usize;
        for core in &reserved_cores {
            game_mask |= 1 << core;
        }

        let mut entries = Vec::new();

        for &pid in &ctx.game_pids {
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) };
            let handle = match handle {
                Ok(h) => h,
                Err(_) => continue, // stale PID, skip silently
            };

            // Check if process is protected
            let exe_name = crate::process::exe_basename(pid).unwrap_or_default();
            if is_protected(&exe_name) {
                unsafe { CloseHandle(handle) }.ok();
                bail!("process {} (pid {}) is protected", exe_name, pid);
            }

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
            unsafe { CloseHandle(handle) }.ok();

            if !result.is_ok() {
                bail!("SetProcessAffinityMask failed for pid {}", pid);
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
