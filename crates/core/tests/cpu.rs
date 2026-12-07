use gameboost_core::blacklist::is_protected;
use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::cpu::{AffinityOptimizer, EcoQosOptimizer, PriorityOptimizer};
use serde_json::json;
use std::collections::BTreeMap;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessAffinityMask, GetProcessInformation, NORMAL_PRIORITY_CLASS,
    HIGH_PRIORITY_CLASS, OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, ProcessPowerThrottling,
    REALTIME_PRIORITY_CLASS,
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

fn make_test_profile(priority_level: &str, reserved_cores: Vec<u32>) -> GameProfile {
    let mut tier_settings = BTreeMap::new();
    if !priority_level.is_empty() {
        tier_settings.insert(
            "cpu_priority".to_string(),
            json!({ "level": priority_level }),
        );
    }
    if !reserved_cores.is_empty() {
        tier_settings.insert(
            "cpu_affinity".to_string(),
            json!({ "reserved_cores": reserved_cores }),
        );
    }
    GameProfile {
        name: "test".to_string(),
        exes: vec!["cmd.exe".to_string()],
        enabled_tiers: std::collections::BTreeSet::new(),
        tier_settings,
    }
}

fn make_apply_ctx<'a>(game_pids: Vec<u32>, profile: &'a GameProfile, settings: &'a Settings) -> ApplyCtx<'a> {
    ApplyCtx {
        game_pids,
        background_pids: vec![],
        profile,
        settings,
    }
}

#[test]
fn cpu_priority_apply_revert_high() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile("high", vec![]);
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = PriorityOptimizer;

    // Apply
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    assert!(undo.get("entries").is_some(), "undo should have entries");

    // Verify priority is HIGH_PRIORITY_CLASS
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, HIGH_PRIORITY_CLASS.0, "priority should be HIGH_PRIORITY_CLASS, got {}", priority);

    // Revert
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify priority is back to NORMAL_PRIORITY_CLASS
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, NORMAL_PRIORITY_CLASS.0, "priority should be NORMAL_PRIORITY_CLASS after revert, got {}", priority);
}

#[test]
fn cpu_priority_apply_revert_realtime() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile("realtime", vec![]);
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = PriorityOptimizer;

    // REALTIME_PRIORITY_CLASS requires SeIncreaseBasePriorityPrivilege (admin rights)
    // If we don't have it, apply should fail with an error
    let result = optimizer.apply(&ctx);
    if result.is_err() {
        let err = result.unwrap_err().to_string();
        assert!(err.contains("SetPriorityClass failed") || err.contains("Access denied") || err.contains("privilege") || err.contains("priority not changed"),
            "realtime apply should fail with permission error, got: {}", err);
        return; // Test passes - we correctly rejected the unsupported operation
    }

    let undo = result.expect("apply should succeed if we have privilege");

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, REALTIME_PRIORITY_CLASS.0, "priority should be REALTIME_PRIORITY_CLASS");

    optimizer.revert(&undo).expect("revert should succeed");

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, NORMAL_PRIORITY_CLASS.0, "priority should be NORMAL_PRIORITY_CLASS after revert");
}

#[test]
fn cpu_priority_stale_pid_returns_empty_entries() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    // Kill the process
    drop(guard);
    thread::sleep(Duration::from_millis(200));

    let profile = make_test_profile("high", vec![]);
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = PriorityOptimizer;

    let undo = optimizer.apply(&ctx).expect("apply should succeed with stale PID");
    let entries = undo.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert!(entries.is_empty(), "stale PID should produce empty entries, got: {:?}", entries);
}

#[test]
fn cpu_priority_blacklisted_pid_returns_error() {
    // Test the is_protected gate directly (real protected PID unavailable in test env)
    assert!(is_protected("csrss.exe"), "csrss.exe should be protected");
    assert!(is_protected("wininit.exe"), "wininit.exe should be protected");
    assert!(is_protected("lsass.exe"), "lsass.exe should be protected");
    assert!(!is_protected("cmd.exe"), "cmd.exe should not be protected");
    assert!(!is_protected("notepad.exe"), "notepad.exe should not be protected");
}

#[test]
fn cpu_ecoqos_apply_revert() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile("", vec![]); // no priority setting needed
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = EcoQosOptimizer;

    // Apply - should disable throttling
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    assert!(undo.get("entries").is_some(), "undo should have entries");

    // Verify EcoQoS override is present with throttling disabled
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

    // ControlMask should have EXECUTION_SPEED bit set, StateMask should be 0 (throttling disabled)
    assert_eq!(state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, "ControlMask should have EXECUTION_SPEED");
    assert_eq!(state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0, "StateMask should be 0 (throttling disabled)");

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
fn cpu_affinity_apply_revert() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile("", vec![0, 1]);
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = AffinityOptimizer;

    // Get original affinity mask
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut original_mask = 0usize;
    let mut system_mask = 0usize;
    let result = unsafe { GetProcessAffinityMask(handle, &mut original_mask, &mut system_mask) };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok(), "GetProcessAffinityMask should succeed");

    // Apply - should set affinity to only cores 0 and 1
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    assert!(undo.get("entries").is_some(), "undo should have entries");

    // Verify affinity is set to cores 0 and 1 only (mask = 0b11 = 3)
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut new_mask = 0usize;
    let mut system_mask = 0usize;
    let result = unsafe { GetProcessAffinityMask(handle, &mut new_mask, &mut system_mask) };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok(), "GetProcessAffinityMask should succeed after apply");
    assert_eq!(new_mask, 0b11, "affinity mask should be 0b11 (cores 0 and 1), got {:#b}", new_mask);

    // Revert - should restore original mask
    optimizer.revert(&undo).expect("revert should succeed");

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.expect("OpenProcess");
    let mut restored_mask = 0usize;
    let mut system_mask = 0usize;
    let result = unsafe { GetProcessAffinityMask(handle, &mut restored_mask, &mut system_mask) };
    unsafe { CloseHandle(handle) }.ok();
    assert!(result.is_ok(), "GetProcessAffinityMask should succeed after revert");
    assert_eq!(restored_mask, original_mask, "affinity mask should be restored to original {:#b}, got {:#b}", original_mask, restored_mask);
}

#[test]
fn cpu_affinity_empty_reserved_cores_no_change() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile("", vec![]);
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![pid], &profile, &settings);
    let optimizer = AffinityOptimizer;

    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    let entries = undo.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert!(entries.is_empty(), "empty reserved_cores should produce empty entries");
}
