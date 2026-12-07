use gameboost_core::blacklist::is_protected;
use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::cpu_bg::{CpuEcoqosBgOptimizer, CpuPriorityBgOptimizer};
use serde_json::json;
use std::collections::BTreeMap;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessInformation, NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS,
    OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
};

/// Drop guard to ensure child process is killed on scope exit (including panics).
struct ChildGuard(std::process::Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_test_cmd() -> ChildGuard {
    let child = Command::new("cmd")
        .arg("/c")
        .arg("ping -n 30 127.0.0.1")
        .spawn()
        .expect("failed to spawn cmd");
    ChildGuard(child)
}

fn wait_for_pid(pid: u32, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        let mut system = System::new_all();
        system.refresh_processes(ProcessesToUpdate::All);
        if system.process(Pid::from_u32(pid)).is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

fn make_test_profile() -> GameProfile {
    GameProfile {
        name: "test".to_string(),
        exes: vec!["cmd.exe".to_string()],
        enabled_tiers: std::collections::BTreeSet::new(),
        tier_settings: BTreeMap::new(),
    }
}

fn make_apply_ctx_bg<'a>(background_pids: Vec<u32>, profile: &'a GameProfile, settings: &'a Settings) -> ApplyCtx<'a> {
    ApplyCtx {
        game_pids: vec![],
        background_pids,
        profile,
        settings,
    }
}

#[test]
fn cpu_priority_bg_apply_revert() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = CpuPriorityBgOptimizer;

    // Apply - should set priority to BELOW_NORMAL
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    assert!(undo.get("entries").is_some(), "undo should have entries");

    // Verify priority is BELOW_NORMAL_PRIORITY_CLASS
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, BELOW_NORMAL_PRIORITY_CLASS.0, "priority should be BELOW_NORMAL_PRIORITY_CLASS, got {}", priority);

    // Revert - should restore to NORMAL
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify priority is back to NORMAL_PRIORITY_CLASS
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, NORMAL_PRIORITY_CLASS.0, "priority should be NORMAL_PRIORITY_CLASS after revert, got {}", priority);
}

#[test]
fn cpu_priority_bg_stale_pid_skipped_silently() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    // Kill the process
    drop(guard);
    thread::sleep(Duration::from_millis(200));

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = CpuPriorityBgOptimizer;

    let undo = optimizer.apply(&ctx).expect("apply should succeed with stale PID");
    let entries = undo.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert!(entries.is_empty(), "stale PID should produce empty entries, got: {:?}", entries);
}

#[test]
fn cpu_priority_bg_protected_pid_skipped_silently() {
    // Test the gate helper directly: is_protected_pid returns true for protected names
    // Since we can't spawn real protected processes (csrss, lsass, etc.),
    // we test the predicate that the optimizers use.
    // The predicate delegates to exe_basename + is_protected, so we test is_protected.
    assert!(is_protected("csrss.exe"), "csrss.exe should be protected");
    assert!(is_protected("wininit.exe"), "wininit.exe should be protected");
    assert!(is_protected("lsass.exe"), "lsass.exe should be protected");
    assert!(!is_protected("cmd.exe"), "cmd.exe should not be protected");
    assert!(!is_protected("notepad.exe"), "notepad.exe should not be protected");
}

#[test]
fn cpu_priority_bg_access_denied_pid_4_errors_not_skipped() {
    // pid 4 is the Windows System process: OpenProcess can never open it.
    // The optimizer must report an error (access denied), NOT silently skip
    // it the way a stale (nonexistent) pid is skipped.
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![4], &profile, &settings);
    let optimizer = CpuPriorityBgOptimizer;

    let result = optimizer.apply(&ctx);
    let err = result.expect_err("apply on unopenable pid 4 must error, not skip");
    let msg = err.to_string();
    assert!(
        msg.contains("4"),
        "error should mention the failing pid, got: {msg}"
    );
    assert!(
        !msg.contains("protected"),
        "System (pid 4) is not blacklist-protected; wrong gate fired: {msg}"
    );
}

#[test]
fn cpu_ecoqos_bg_apply_revert() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = CpuEcoqosBgOptimizer;

    // Apply - should force EcoQoS ON (throttling enabled)
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    assert!(undo.get("entries").is_some(), "undo should have entries");

    // Verify EcoQoS override is present with throttling ENABLED
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let result = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &mut state as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok(), "GetProcessInformation should succeed");

    // ControlMask should have EXECUTION_SPEED bit set, StateMask should ALSO have EXECUTION_SPEED (throttling enabled)
    assert_eq!(state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, "ControlMask should have EXECUTION_SPEED");
    assert_eq!(state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, "StateMask should have EXECUTION_SPEED (throttling enabled)");

    // Revert - should clear the override
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify override is cleared
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let result = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &mut state as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok(), "GetProcessInformation should succeed after revert");

    // After revert, ControlMask should be 0 (no override)
    assert_eq!(state.ControlMask, 0, "ControlMask should be 0 after revert");
}

#[test]
fn cpu_ecoqos_bg_revert_clears_override_with_old_style_blob() {
    // Test that revert clears the override when given an old-style undo blob (only had_override: false)
    // This matches the backward-compatible behavior in cpu.rs EcoQosOptimizer::revert
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = CpuEcoqosBgOptimizer;

    // Apply once to set up a known state
    let undo1 = optimizer.apply(&ctx).expect("first apply should succeed");
    optimizer.revert(&undo1).expect("first revert should succeed");

    // Apply again
    let _ = optimizer.apply(&ctx).expect("second apply should succeed");

    // Manually craft an old-style undo blob (missing old_control_mask/old_state_mask)
    let old_style_undo = json!({
        "entries": [{
            "pid": pid,
            "had_override": false
        }]
    });

    // Revert with old-style blob should clear the override (backward compatible)
    optimizer.revert(&old_style_undo).expect("revert with old-style undo should succeed");

    // Verify override is cleared
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let result = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &mut state as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok());
    assert_eq!(state.ControlMask, 0, "ControlMask should be 0 after revert with old-style blob");
}

#[test]
fn cpu_ecoqos_bg_protected_pid_skipped_silently() {
    // Test the gate helper directly: is_protected_pid returns true for protected names
    // Since we can't spawn real protected processes (csrss, lsass, etc.),
    // we test the predicate that the optimizers use.
    assert!(is_protected("csrss.exe"), "csrss.exe should be protected");
    assert!(is_protected("wininit.exe"), "wininit.exe should be protected");
    assert!(is_protected("lsass.exe"), "lsass.exe should be protected");
    assert!(!is_protected("cmd.exe"), "cmd.exe should not be protected");
    assert!(!is_protected("notepad.exe"), "notepad.exe should not be protected");
}

#[test]
fn cpu_ecoqos_bg_access_denied_pid_4_errors_not_skipped() {
    // pid 4 is the Windows System process: OpenProcess can never open it.
    // The optimizer must report an error (access denied), NOT silently skip.
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![4], &profile, &settings);
    let optimizer = CpuEcoqosBgOptimizer;

    let result = optimizer.apply(&ctx);
    let err = result.expect_err("apply on unopenable pid 4 must error, not skip");
    let msg = err.to_string();
    assert!(
        msg.contains("4"),
        "error should mention the failing pid, got: {msg}"
    );
    assert!(
        !msg.contains("protected"),
        "System (pid 4) is not blacklist-protected; wrong gate fired: {msg}"
    );
}
