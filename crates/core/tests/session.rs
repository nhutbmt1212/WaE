use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::session::Session;
use serde_json::json;
use std::collections::BTreeSet;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, OpenProcess, HIGH_PRIORITY_CLASS,
    PROCESS_QUERY_LIMITED_INFORMATION,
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

/// Spawns a ping process directly (not via cmd) for test isolation.
/// Uses "ping.exe" as the exe name to avoid conflicting with other tests using "cmd.exe".
fn spawn_test_ping() -> ChildGuard {
    let child = Command::new("ping")
        .arg("-n")
        .arg("30")
        .arg("127.0.0.1")
        .spawn()
        .expect("failed to spawn ping");
    ChildGuard(child)
}

fn make_test_profile_ping(enabled_tiers: BTreeSet<String>) -> GameProfile {
    let mut tier_settings = std::collections::BTreeMap::new();
    tier_settings.insert(
        "cpu_priority".to_string(),
        json!({ "level": "high" }),
    );
    GameProfile {
        name: "test".to_string(),
        exes: vec!["ping.exe".to_string()],
        enabled_tiers,
        tier_settings,
    }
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

fn make_test_profile(enabled_tiers: BTreeSet<String>) -> GameProfile {
    let mut tier_settings = std::collections::BTreeMap::new();
    tier_settings.insert(
        "cpu_priority".to_string(),
        json!({ "level": "high" }),
    );
    GameProfile {
        name: "test".to_string(),
        exes: vec!["cmd.exe".to_string()],
        enabled_tiers,
        tier_settings,
    }
}

fn make_settings() -> Settings {
    Settings::default()
}

#[test]
fn session_start_applies_cpu_priority_and_dummy_has_high_priority() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile(enabled_tiers);
    let settings = make_settings();

    let session = Session::start(&profile, &settings).expect("Session::start should succeed");

    // Verify applied_tiers
    let applied = session.applied_tiers();
    assert_eq!(applied, &["cpu_priority"], "applied_tiers should be ['cpu_priority'], got {:?}", applied);

    // Verify dummy process has HIGH_PRIORITY_CLASS
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, HIGH_PRIORITY_CLASS.0, "priority should be HIGH_PRIORITY_CLASS, got {:#x}", priority);
}

#[test]
fn session_revert_all_handles_corrupt_undo_and_second_tier() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile(enabled_tiers.clone());
    let settings = make_settings();

    let session = Session::start(&profile, &settings).expect("Session::start should succeed");

    // Verify the process has HIGH_PRIORITY_CLASS before revert
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, HIGH_PRIORITY_CLASS.0, "priority should be HIGH_PRIORITY_CLASS before revert");

    // Get the JSON and corrupt one undo entry, add a second fake tier
    let mut json = session.to_json();
    if let Some(applied) = json.get_mut("applied").and_then(|a| a.as_array_mut()) {
        // Corrupt the cpu_priority undo entry
        if let Some(first) = applied.first_mut() {
            first["undo"] = json!("corrupted");
        }
        // Add a second fake tier entry
        applied.push(json!({
            "tier": "cpu_ecoqos",
            "undo": { "entries": [{ "pid": pid, "had_override": false }] }
        }));
    }

    // Reconstruct session from corrupted JSON
    let mut session = Session::from_json(&json).expect("from_json should succeed even with corrupt undo");

    // Revert all - should return failure for corrupt tier but still revert the good one
    let failures = session.revert_all();

    // Should have one failure for the corrupt cpu_priority entry
    assert_eq!(failures.len(), 1, "should have exactly one failure, got {:?}", failures);
    assert_eq!(failures[0].0, "cpu_priority", "failure should be for cpu_priority tier");

    // The cpu_priority should still be in applied (failed revert stays)
    assert!(session.applied_tiers().contains(&"cpu_priority".to_string()), "failed revert tier should remain in applied");

    // The fake tier should also be in applied (its revert would have succeeded but it wasn't actually applied)
    // Actually, the fake tier's revert would succeed (it's a no-op essentially), so it should be removed
    // Let's check: the cpu_ecoqos revert would succeed (no-op), so it should be cleared
    // But cpu_priority failed, so it stays
    let applied_after = session.applied_tiers();
    assert_eq!(applied_after, &["cpu_priority"], "only failed revert tier should remain, got {:?}", applied_after);

    // Verify the process priority is back to NORMAL (cpu_priority revert failed, but the fake tier's revert would be a no-op)
    // Actually, since cpu_priority revert failed, the priority should STILL be HIGH
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, HIGH_PRIORITY_CLASS.0, "priority should still be HIGH_PRIORITY_CLASS after failed cpu_priority revert");
}

#[test]
fn session_revert_all_unknown_tier_id_fails_but_others_succeed() {
    let guard = spawn_test_ping();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile_ping(enabled_tiers.clone());
    let settings = make_settings();

    let session = Session::start(&profile, &settings).expect("Session::start should succeed");

    // Verify the process has HIGH_PRIORITY_CLASS before revert
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_eq!(priority, HIGH_PRIORITY_CLASS.0, "priority should be HIGH_PRIORITY_CLASS before revert");

    // Get the JSON and inject an unknown tier entry
    let mut json = session.to_json();
    if let Some(applied) = json.get_mut("applied").and_then(|a| a.as_array_mut()) {
        // Add an unknown tier with empty undo
        applied.push(json!({
            "tier": "no_such_tier",
            "undo": {}
        }));
    }

    // Reconstruct session from JSON with unknown tier
    let mut session = Session::from_json(&json).expect("from_json should succeed with unknown tier in applied");

    // Revert all - should fail for unknown tier but succeed for cpu_priority
    let failures = session.revert_all();

    // Should have exactly one failure for the unknown tier
    assert_eq!(failures.len(), 1, "should have exactly one failure for unknown tier, got {:?}", failures);
    assert_eq!(failures[0].0, "no_such_tier", "failure should be for no_such_tier");

    // The unknown tier should remain in applied (failed revert stays)
    assert!(session.applied_tiers().contains(&"no_such_tier".to_string()), "failed revert tier should remain in applied");

    // The real cpu_priority tier should have been reverted and removed from applied
    assert!(!session.applied_tiers().contains(&"cpu_priority".to_string()), "successful revert tier should be removed from applied");

    // Verify the process priority is back to NORMAL (cpu_priority revert succeeded)
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.expect("OpenProcess");
    let priority = unsafe { GetPriorityClass(handle) };
    unsafe { CloseHandle(handle) }.ok();
    assert_ne!(priority, HIGH_PRIORITY_CLASS.0, "priority should NOT be HIGH_PRIORITY_CLASS after successful cpu_priority revert");
}

#[test]
fn session_to_json_from_json_roundtrip_preserves_applied_tiers() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile(enabled_tiers);
    let settings = make_settings();

    let session = Session::start(&profile, &settings).expect("Session::start should succeed");
    let applied_before = session.applied_tiers().to_vec();

    let json = session.to_json();
    let session2 = Session::from_json(&json).expect("from_json should succeed");
    let applied_after = session2.applied_tiers().to_vec();

    assert_eq!(applied_before, applied_after, "round-trip should preserve applied_tiers, got before={:?} after={:?}", applied_before, applied_after);

    // Also verify the JSON structure
    assert!(json.get("profile_name").is_some(), "JSON should have profile_name");
    assert!(json.get("timestamp").is_some(), "JSON should have timestamp");
    assert!(json.get("applied").is_some(), "JSON should have applied");
    let applied_array = json.get("applied").and_then(|a| a.as_array()).expect("applied should be array");
    assert!(!applied_array.is_empty(), "applied should not be empty");
    for entry in applied_array {
        assert!(entry.get("tier").is_some(), "each applied entry should have tier");
        assert!(entry.get("undo").is_some(), "each applied entry should have undo");
    }
}
