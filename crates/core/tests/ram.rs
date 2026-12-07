use gameboost_core::blacklist::is_protected;
use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::ram::WorkingSetTrimmer;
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

fn make_apply_ctx<'a>(game_pids: Vec<u32>, background_pids: Vec<u32>, profile: &'a GameProfile, settings: &'a Settings) -> ApplyCtx<'a> {
    ApplyCtx {
        game_pids,
        background_pids,
        profile,
        settings,
    }
}

#[test]
fn ram_trim_applies_and_returns_trimmed_pids() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![], vec![pid], &profile, &settings);
    let optimizer = WorkingSetTrimmer;

    // Apply - should trim working set
    let undo = optimizer.apply(&ctx).expect("apply should succeed");

    // Verify undo blob has trimmed_pids with our pid
    let trimmed = undo.get("trimmed_pids").and_then(|v| v.as_array()).expect("trimmed_pids array");
    assert!(!trimmed.is_empty(), "trimmed_pids should not be empty");
    let found = trimmed.iter().any(|v| v.as_u64().unwrap_or(0) == pid as u64);
    assert!(found, "trimmed_pids should contain the background pid {pid}, got: {trimmed:?}");

    // Revert is a no-op (documented) but should succeed
    optimizer.revert(&undo).expect("revert should succeed");
}

#[test]
fn ram_trim_protected_names_recognized_by_is_protected() {
    // Gate check: is_protected must recognize the protected list (regression guard)
    assert!(is_protected("csrss.exe"), "csrss.exe should be protected");
    assert!(is_protected("wininit.exe"), "wininit.exe should be protected");
    assert!(is_protected("lsass.exe"), "lsass.exe should be protected");
    assert!(is_protected("services.exe"), "services.exe should be protected");
    assert!(is_protected("smss.exe"), "smss.exe should be protected");
    assert!(is_protected("svchost.exe"), "svchost.exe should be protected");
    assert!(is_protected("dwm.exe"), "dwm.exe should be protected");
    assert!(is_protected("audiodg.exe"), "audiodg.exe should be protected");
    assert!(is_protected("explorer.exe"), "explorer.exe should be protected");
    assert!(is_protected("system"), "system should be protected");
    assert!(is_protected("registry"), "registry should be protected");
    assert!(is_protected("memory compression"), "memory compression should be protected");
    assert!(is_protected("memory"), "memory should be protected");
    assert!(is_protected("idle"), "idle should be protected");
    assert!(!is_protected("cmd.exe"), "cmd.exe should not be protected");
    assert!(!is_protected("notepad.exe"), "notepad.exe should not be protected");
    // Case-insensitive
    assert!(is_protected("CSRSS.EXE"), "CSRSS.EXE should be protected (case-insensitive)");
    assert!(is_protected("LsAss.ExE"), "LsAss.ExE should be protected (case-insensitive)");
}

#[test]
fn ram_trim_stale_pid_skipped_silently() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    // Kill the process
    drop(guard);
    thread::sleep(Duration::from_millis(200));

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![], vec![pid], &profile, &settings);
    let optimizer = WorkingSetTrimmer;

    // Apply - stale PID should be skipped silently (not error, not in result)
    let undo = optimizer.apply(&ctx).expect("apply should succeed with stale PID");
    let trimmed = undo.get("trimmed_pids").and_then(|v| v.as_array()).expect("trimmed_pids array");
    assert!(trimmed.is_empty(), "stale PID should produce empty trimmed_pids, got: {trimmed:?}");

    optimizer.revert(&undo).expect("revert should succeed");
}

#[test]
fn ram_trim_access_denied_non_protected_pid_errors() {
    // pid 4 is the Windows System process: OpenProcess can open it with limited rights
    // but EmptyWorkingSet may fail with access denied. However, pid 4 is NOT in the
    // protected list (exe_basename for pid 4 may not return "system" via sysinfo).
    // The optimizer should error with the pid in the message, matching cpu.rs behavior.
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![], vec![4], &profile, &settings);
    let optimizer = WorkingSetTrimmer;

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
fn ram_trim_idempotent_apply_twice() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![], vec![pid], &profile, &settings);
    let optimizer = WorkingSetTrimmer;

    // First apply
    let undo1 = optimizer.apply(&ctx).expect("first apply should succeed");
    let trimmed1 = undo1.get("trimmed_pids").and_then(|v| v.as_array()).expect("trimmed_pids array");
    assert!(!trimmed1.is_empty(), "first apply should have trimmed pids");

    // Second apply - should be idempotent (no error)
    let undo2 = optimizer.apply(&ctx).expect("second apply should succeed (idempotent)");
    let trimmed2 = undo2.get("trimmed_pids").and_then(|v| v.as_array()).expect("trimmed_pids array");
    assert!(!trimmed2.is_empty(), "second apply should also have trimmed pids");

    // Revert with either undo blob should succeed
    optimizer.revert(&undo1).expect("revert with first undo should succeed");
    optimizer.revert(&undo2).expect("revert with second undo should succeed");
}

#[test]
fn ram_trim_empty_background_pids_returns_empty() {
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(vec![], vec![], &profile, &settings);
    let optimizer = WorkingSetTrimmer;

    let undo = optimizer.apply(&ctx).expect("apply with empty background_pids should succeed");
    let trimmed = undo.get("trimmed_pids").and_then(|v| v.as_array()).expect("trimmed_pids array");
    assert!(trimmed.is_empty(), "empty background_pids should produce empty trimmed_pids");

    optimizer.revert(&undo).expect("revert should succeed");
}
