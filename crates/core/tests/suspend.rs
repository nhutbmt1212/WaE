use gameboost_core::blacklist::is_protected;
use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::suspend::SuspendBgOptimizer;
use serde_json::json;
use std::collections::BTreeMap;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};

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
fn suspend_bg_apply_revert() {
    let guard1 = spawn_test_cmd();
    let pid1 = guard1.0.id();

    let guard2 = spawn_test_cmd();
    let pid2 = guard2.0.id();

    assert!(wait_for_pid(pid1, Duration::from_secs(10)), "pid {pid1} not found");
    assert!(wait_for_pid(pid2, Duration::from_secs(10)), "pid {pid2} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid1, pid2], &profile, &settings);
    let optimizer = SuspendBgOptimizer;

    // Apply - should suspend both background processes
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    let entries = undo.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert_eq!(entries.len(), 2, "both pids should be suspended, got: {:?}", entries);

    // Verify processes still exist in sysinfo (indirect check: suspended but alive)
    thread::sleep(Duration::from_millis(200));
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);
    let _p1 = system.process(Pid::from_u32(pid1)).expect("pid1 should exist after suspend");
    let _p2 = system.process(Pid::from_u32(pid2)).expect("pid2 should exist after suspend");
    // Revert - should resume both processes
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify processes are alive after revert (assert đủ: apply Ok + entries có pid + revert Ok + process alive)
    thread::sleep(Duration::from_millis(200));
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);
    let _p1 = system.process(Pid::from_u32(pid1)).expect("pid1 should exist after revert");
    let _p2 = system.process(Pid::from_u32(pid2)).expect("pid2 should exist after revert");
}

#[test]
fn suspend_bg_protected_pid_skipped_silently() {
    // Test the gate helper directly: is_protected_pid returns true for protected names
    assert!(is_protected("csrss.exe"), "csrss.exe should be protected");
    assert!(is_protected("wininit.exe"), "wininit.exe should be protected");
    assert!(is_protected("lsass.exe"), "lsass.exe should be protected");
    assert!(!is_protected("cmd.exe"), "cmd.exe should not be protected");
    assert!(!is_protected("notepad.exe"), "notepad.exe should not be protected");
}

#[test]
fn suspend_bg_access_denied_pid_4_errors_not_skipped() {
    // pid 4 is the Windows System process: OpenProcess can never open it.
    // The optimizer must report an error (access denied), NOT silently skip
    // it the way a stale (nonexistent) pid is skipped.
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![4], &profile, &settings);
    let optimizer = SuspendBgOptimizer;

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
fn suspend_bg_revert_with_dead_pid_skips_silently() {
    // Spawn a process, suspend it, then kill it before revert
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = SuspendBgOptimizer;

    // Apply - suspend the process
    let undo = optimizer.apply(&ctx).expect("apply should succeed");
    let entries = undo.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert_eq!(entries.len(), 1, "pid should be suspended");

    // Kill the process while it's suspended
    drop(guard);
    thread::sleep(Duration::from_millis(200));

    // Revert with dead pid in undo blob - should skip silently and return Ok
    optimizer.revert(&undo).expect("revert with dead pid should succeed silently");
}

#[test]
fn suspend_bg_revert_with_empty_undo_blob_is_ok() {
    let optimizer = SuspendBgOptimizer;
    // Empty entries array
    let undo = json!({ "entries": [] });
    optimizer.revert(&undo).expect("revert with empty entries should succeed");

    // Missing entries
    let undo = json!({});
    optimizer.revert(&undo).expect("revert with missing entries should succeed");
}

#[test]
fn suspend_bg_already_suspended_process_approximation() {
    // This test documents the approximation: we record every pid we successfully
    // call NtSuspendProcess on. We don't detect if a process was already suspended.
    // The daemon applies tiers once, so double-apply is prevented at that level.
    // This test just verifies the optimizer applies and reverts correctly.
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx_bg(vec![pid], &profile, &settings);
    let optimizer = SuspendBgOptimizer;

    // Apply twice in a row - second apply would double-suspend in reality,
    // but our optimizer records each successful NtSuspendProcess call.
    let undo1 = optimizer.apply(&ctx).expect("first apply should succeed");
    let undo2 = optimizer.apply(&ctx).expect("second apply should succeed");

    // Both should have entries (this is the documented approximation)
    let entries1 = undo1.get("entries").and_then(|e| e.as_array()).expect("entries array");
    let entries2 = undo2.get("entries").and_then(|e| e.as_array()).expect("entries array");
    assert_eq!(entries1.len(), 1, "first apply should record the pid");
    assert_eq!(entries2.len(), 1, "second apply records the pid again (approximation)");

    // Revert with the second undo blob - should resume once
    optimizer.revert(&undo2).expect("revert should succeed");

    // Process should be alive
    thread::sleep(Duration::from_millis(200));
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);
    let _p = system.process(Pid::from_u32(pid)).expect("pid should exist after revert");
}
