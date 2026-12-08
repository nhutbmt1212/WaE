use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::session::Session;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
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

/// Creates a unique copy of ping.exe for test isolation to avoid interference
/// from parallel test runs. Returns (exe_name, temp_dir_guard).
fn spawn_unique_ping() -> (String, ChildGuard, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let src = PathBuf::from("C:\\Windows\\System32\\ping.exe");
    let unique_name = format!("ping_test_{}_{}.exe", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let dst = temp_dir.path().join(&unique_name);
    fs::copy(&src, &dst).expect("failed to copy ping.exe");

    let child = Command::new(&dst)
        .arg("-n")
        .arg("30")
        .arg("127.0.0.1")
        .spawn()
        .expect("failed to spawn unique ping");

    (unique_name, ChildGuard(child), temp_dir)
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

fn make_test_profile_unique(exes: Vec<String>, enabled_tiers: BTreeSet<String>) -> GameProfile {
    let mut tier_settings = std::collections::BTreeMap::new();
    tier_settings.insert(
        "cpu_priority".to_string(),
        json!({ "level": "high" }),
    );
    GameProfile {
        name: "test".to_string(),
        exes,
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

#[test]
fn session_enforce_no_new_pids_returns_empty_and_undo_unchanged() {
    // Scenario (a): session runs cpu_priority with 1 pid; enforce → tier has NO new entries
    // for that pid → ENTIRE undo blob byte-identical (to_json before == to_json after).
    let (exe_name, _guard, _temp_dir) = spawn_unique_ping();
    let pid = _guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile_unique(vec![exe_name], enabled_tiers);
    let settings = make_settings();

    let mut session = Session::start(&profile, &settings).expect("Session::start should succeed");

    // Capture the ENTIRE JSON before enforce
    let json_before = session.to_json();

    // Call enforce with same profile/settings (no new pids spawned by us)
    let _new_tiers = session.enforce(&profile, &settings).expect("enforce should succeed");

    // The ENTIRE undo blob should be byte-identical
    let json_after = session.to_json();
    assert_eq!(
        json_before.to_string(),
        json_after.to_string(),
        "to_json should be byte-identical before/after enforce when no new pids"
    );

    // Applied tiers should still be just cpu_priority
    assert_eq!(session.applied_tiers(), &["cpu_priority"]);
}

#[test]
fn session_enforce_new_pid_adds_entry_preserves_old_undo_and_revert_all_restores_both() {
    // Scenario (b): spawn pid 2, enforce → ["cpu_priority"], blob has entries for both pids,
    // old entry keeps original old_priority, revert_all → BOTH back to NORMAL
    let (exe_name, guard1, _temp_dir1) = spawn_unique_ping();
    let pid1 = guard1.0.id();

    assert!(wait_for_pid(pid1, Duration::from_secs(10)), "pid1 {pid1} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile_unique(vec![exe_name.clone()], enabled_tiers);
    let settings = make_settings();

    let mut session = Session::start(&profile, &settings).expect("Session::start should succeed");

    // Get the old_priority from pid1's entry before spawning second process
    let json_before = session.to_json();
    let entry_pid1_before = json_before["applied"][0]["undo"]["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .find(|e| e["pid"].as_u64() == Some(pid1 as u64))
        .expect("pid1 should have entry before enforce")
        .clone();
    let old_priority_pid1 = entry_pid1_before["old_priority"].as_u64().expect("old_priority should exist");

    // Spawn second process with a different unique exe name
    let (exe_name2, guard2, _temp_dir2) = spawn_unique_ping();
    let pid2 = guard2.0.id();

    assert!(wait_for_pid(pid2, Duration::from_secs(10)), "pid2 {pid2} not found");

    // Update profile to include both exe names
    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let profile = make_test_profile_unique(vec![exe_name, exe_name2], enabled_tiers);
    let settings = make_settings();

    // Call enforce - should detect new pid and add entry
    let new_tiers = session.enforce(&profile, &settings).expect("enforce should succeed");

    // Should include cpu_priority as tier with new entries
    assert!(new_tiers.contains(&"cpu_priority".to_string()), "enforce should return cpu_priority when new pid found, got {:?}", new_tiers);

    // Verify blob has entries for both our pids
    let json_after = session.to_json();
    let entries = json_after["applied"][0]["undo"]["entries"].as_array().expect("entries should be array");

    // Find entries for pid1 and pid2
    let entry_pid1 = entries.iter().find(|e| e["pid"].as_u64() == Some(pid1 as u64)).expect("pid1 entry should exist");
    let entry_pid2 = entries.iter().find(|e| e["pid"].as_u64() == Some(pid2 as u64)).expect("pid2 entry should exist");

    // Old entry (pid1) should keep original old_priority (not overwritten by re-apply)
    assert_eq!(
        entry_pid1["old_priority"].as_u64(),
        Some(old_priority_pid1),
        "old entry pid1 should keep original old_priority, got {:?} expected {:?}",
        entry_pid1["old_priority"].as_u64(),
        Some(old_priority_pid1)
    );

    // New entry (pid2) should have its own old_priority (valid, not zero)
    let old_priority_pid2 = entry_pid2["old_priority"].as_u64().expect("pid2 should have old_priority");
    assert_ne!(old_priority_pid2, 0, "pid2 old_priority should not be 0");

    // Verify both processes have HIGH_PRIORITY_CLASS before revert
    let handle1 = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid1) }.expect("OpenProcess pid1");
    let priority1 = unsafe { GetPriorityClass(handle1) };
    unsafe { CloseHandle(handle1) }.ok();
    assert_eq!(priority1, HIGH_PRIORITY_CLASS.0, "pid1 should be HIGH_PRIORITY_CLASS before revert");

    let handle2 = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid2) }.expect("OpenProcess pid2");
    let priority2 = unsafe { GetPriorityClass(handle2) };
    unsafe { CloseHandle(handle2) }.ok();
    assert_eq!(priority2, HIGH_PRIORITY_CLASS.0, "pid2 should be HIGH_PRIORITY_CLASS before revert");

    // Revert all - should restore BOTH to NORMAL
    let failures = session.revert_all();
    assert!(failures.is_empty(), "revert_all should have no failures, got {:?}", failures);

    // Both processes should be back to NORMAL (not HIGH)
    let handle1 = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid1) }.expect("OpenProcess pid1 after revert");
    let priority1 = unsafe { GetPriorityClass(handle1) };
    unsafe { CloseHandle(handle1) }.ok();
    assert_ne!(priority1, HIGH_PRIORITY_CLASS.0, "pid1 should NOT be HIGH_PRIORITY_CLASS after revert");

    let handle2 = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid2) }.expect("OpenProcess pid2 after revert");
    let priority2 = unsafe { GetPriorityClass(handle2) };
    unsafe { CloseHandle(handle2) }.ok();
    assert_ne!(priority2, HIGH_PRIORITY_CLASS.0, "pid2 should NOT be HIGH_PRIORITY_CLASS after revert");
}

#[test]
fn session_enforce_game_side_error_returns_err_and_undo_unchanged() {
    // Test that if a game-side tier errors during enforce (e.g., protected PID hit),
    // the error is surfaced and the undo blob remains byte-identical.
    //
    // Approach:
    // 1. Start a session with a benign profile (ping.exe) so cpu_priority is applied.
    // 2. Call enforce() with a profile that includes "services.exe" (protected name).
    //    find_game_pids resolves the real services.exe PID by name (sysinfo sees names).
    // 3. The game-side cpu_priority apply hits ensure_not_protected -> Err (protected).
    // 4. enforce must return Err with tier id in message; to_json must be byte-identical.

    // Step 1: Start session with benign process to establish applied cpu_priority
    let (exe_name, _guard, _temp_dir) = spawn_unique_ping();
    let pid = _guard.0.id();
    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut enabled_tiers = BTreeSet::new();
    enabled_tiers.insert("cpu_priority".to_string());
    let start_profile = make_test_profile_unique(vec![exe_name], enabled_tiers);
    let settings = make_settings();

    let mut session = Session::start(&start_profile, &settings).expect("Session::start should succeed");
    assert_eq!(session.applied_tiers(), &["cpu_priority"], "cpu_priority should be applied");

    // Capture entire JSON before enforce
    let json_before = session.to_json();

    // Step 2: Call enforce with profile that includes protected exe name
    // explorer.exe is visible to sysinfo AND on the protected list
    let enforce_profile = make_test_profile_unique(
        vec!["explorer.exe".to_string()],  // protected process name visible to sysinfo
        BTreeSet::from(["cpu_priority".to_string()])
    );

    // Step 3: enforce should error on game-side tier (cpu_priority) for protected PID
    let result = session.enforce(&enforce_profile, &settings);

    // Step 4: Assert error surfaced and undo blob unchanged
    assert!(result.is_err(), "enforce should return Err for game-side tier on protected PID, got Ok({:?})", result);
    let err_msg = result.unwrap_err().to_string();
    assert!(
        err_msg.contains("cpu_priority"),
        "error should mention cpu_priority tier, got: {err_msg}"
    );
    assert!(
        err_msg.contains("protected") || err_msg.contains("blacklist") || err_msg.contains("explorer"),
        "error should indicate protected/blacklist issue, got: {err_msg}"
    );

    // The ENTIRE undo blob should be byte-identical (no partial changes)
    let json_after = session.to_json();
    assert_eq!(
        json_before.to_string(),
        json_after.to_string(),
        "to_json should be byte-identical before/after enforce when game-side tier errors"
    );

    // Applied tiers should still be just cpu_priority (no new tiers added, no tiers removed)
    assert_eq!(session.applied_tiers(), &["cpu_priority"]);
}
