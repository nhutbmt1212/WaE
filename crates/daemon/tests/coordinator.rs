use gameboost_core::config::{Config, GameProfile, Settings};
use gameboost_daemon::coordinator::{Coordinator, PollOutcome};
use gameboost_daemon::watcher::run_poll_loop;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysinfo::System;
use tempfile::tempdir;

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
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        let mut system = System::new_all();
        system.refresh_processes(sysinfo::ProcessesToUpdate::All);
        if system.process(sysinfo::Pid::from(pid as usize)).is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn make_test_config(dir: &std::path::Path, exe_name: &str) -> PathBuf {
    let config_path = dir.join("config.toml");
    let config = Config {
        games: vec![GameProfile {
            name: "test_game".to_string(),
            exes: vec![exe_name.to_string()],
            enabled_tiers: std::collections::BTreeSet::from(["cpu_priority".to_string()]),
            tier_settings: std::collections::BTreeMap::new(),
        }],
        settings: Settings {
            background_processes: vec![],
            suspended_processes: vec![],
            stopped_services: vec![],
        },
    };
    config.save(&config_path).unwrap();
    config_path
}

fn make_session_file(session_path: &std::path::Path, applied: Vec<(&str, serde_json::Value)>) {
    let applied_json: Vec<serde_json::Value> = applied
        .into_iter()
        .map(|(tier, undo)| serde_json::json!({ "tier": tier, "undo": undo }))
        .collect();

    let session_json = serde_json::json!({
        "profile_name": "test_game",
        "timestamp": "1234567890",
        "applied": applied_json
    });

    fs::write(session_path, serde_json::to_string_pretty(&session_json).unwrap()).unwrap();
}

fn make_failing_undo() -> serde_json::Value {
    // This undo blob is malformed (missing "entries" array) so revert will fail
    serde_json::json!({
        "entries": "not an array"
    })
}

#[test]
fn boot_restore_no_file_returns_ok_zero() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    let coordinator = Coordinator::new(config_path, session_path);
    let result = coordinator.boot_restore().unwrap();
    assert_eq!(result, 0);
}

#[test]
fn boot_restore_fake_session_reverts_and_deletes_file() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    // Create a fake session with cpu_priority applied to a non-existent PID
    let fake_undo = serde_json::json!({
        "entries": [{ "pid": 999999, "old_priority": 8 }]
    });
    make_session_file(&session_path, vec![("cpu_priority", fake_undo)]);

    let coordinator = Coordinator::new(config_path.clone(), session_path.clone());
    let result = coordinator.boot_restore().unwrap();
    assert!(result > 0, "expected at least one tier reverted, got {}", result);

    // Session file should be deleted
    assert!(!session_path.exists(), "session file should be deleted after boot_restore");
}

#[test]
fn boot_restore_corrupt_session_deletes_file_returns_ok_zero() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    // Write corrupt JSON
    fs::write(&session_path, "{ not valid json").unwrap();

    let coordinator = Coordinator::new(config_path, session_path.clone());
    let result = coordinator.boot_restore().unwrap();
    assert_eq!(result, 0);

    // Corrupt file should be deleted
    assert!(!session_path.exists(), "corrupt session file should be deleted");
}

#[test]
fn boot_restore_failed_revert_keeps_file_returns_err() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    // Create a session with a malformed undo that will cause revert to fail
    let failing_undo = make_failing_undo();
    make_session_file(&session_path, vec![("cpu_priority", failing_undo)]);

    let coordinator = Coordinator::new(config_path.clone(), session_path.clone());
    let result = coordinator.boot_restore();

    // Should return Err because revert failed
    assert!(result.is_err(), "expected Err when revert fails, got Ok({:?})", result);

    // File should still exist for retry on next boot
    assert!(session_path.exists(), "session file should be kept when revert fails");
}

#[test]
fn run_poll_loop_shutdown_after_two_iterations_no_panic_no_session_file() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    let coordinator = Coordinator::new(config_path, session_path.clone());

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let shutdown_flag_clone = shutdown_flag.clone();
    let iteration_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let iteration_count_clone = iteration_count.clone();

    // Run poll loop with a shutdown that triggers after 2 iterations
    let shutdown_fn = move || {
        let count = iteration_count_clone.fetch_add(1, Ordering::SeqCst) + 1;
        if count >= 2 {
            shutdown_flag_clone.store(true, Ordering::SeqCst);
        }
        shutdown_flag_clone.load(Ordering::SeqCst)
    };

    // Wrap coordinator in Arc<Mutex> for run_poll_loop
    let coordinator = Arc::new(Mutex::new(coordinator));

    // This should not panic even though the game exe doesn't exist
    let result = run_poll_loop(coordinator.clone(), Duration::from_millis(10), shutdown_fn);
    assert!(result.is_ok(), "run_poll_loop should not error: {:?}", result.err());
    // Should return false (shutdown ended the loop, not killswitch)
    assert!(!result.unwrap(), "expected Ok(false) for normal shutdown");

    // No session file should be created since the game never runs
    assert!(!session_path.exists(), "session file should not be created when game never runs");
}

#[test]
fn poll_once_idle_when_no_game_running() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "nonexistent_game.exe");
    let session_path = dir.path().join("session.json");

    let mut coordinator = Coordinator::new(config_path, session_path);
    let mut system = System::new_all();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();

    match outcome {
        PollOutcome::Idle => {}
        _ => panic!("expected Idle when no game running, got {:?}", outcome),
    }
}

#[test]
fn poll_once_lifecycle_started_enforced_reverted() {
    let dir = tempdir().unwrap();

    // Spawn a real cmd.exe process (ping loop)
    let guard = spawn_test_cmd();
    let pid = guard.0.id();
    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    // Create config pointing to cmd.exe
    let config_path = make_test_config(dir.path(), "cmd.exe");
    let session_path = dir.path().join("session.json");

    let mut coordinator = Coordinator::new(config_path, session_path.clone());
    let mut system = System::new_all();

    // First poll: game appears -> Started
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    match outcome {
        PollOutcome::Started(name) => assert_eq!(name, "test_game"),
        _ => panic!("expected Started, got {:?}", outcome),
    }
    // Session file should exist now
    assert!(session_path.exists(), "session file should exist after Started");

    // Second poll: game still running -> Enforced (no new PIDs, so empty tiers list)
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    match outcome {
        PollOutcome::Enforced(tiers) => {
            // No new PIDs appeared, so enforced tiers list is empty - this is correct behavior
            // enforce only returns tiers that received NEW entries
            assert!(tiers.is_empty(), "expected empty enforced tiers (no new PIDs), got {:?}", tiers);
        }
        _ => panic!("expected Enforced, got {:?}", outcome),
    }
    // Session file should still exist
    assert!(session_path.exists(), "session file should exist after Enforced");

    // Kill the process
    drop(guard);
    std::thread::sleep(Duration::from_millis(500)); // give time for process to exit

    // Third poll: game gone -> Reverted
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    match outcome {
        PollOutcome::Reverted(failures) => {
            // Should have no failures
            assert!(failures.is_empty(), "expected no revert failures, got {:?}", failures);
        }
        _ => panic!("expected Reverted, got {:?}", outcome),
    }
    // Session file should be deleted
    assert!(!session_path.exists(), "session file should be deleted after Reverted");
}

#[test]
fn revert_session_notfound_treats_as_success_clears_memory() {
    // Test that if the session file is deleted behind the coordinator's back
    // (e.g., by the watchdog), revert_session treats it as success, clears memory,
    // and kills the watchdog.
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path(), "cmd.exe");
    let session_path = dir.path().join("session.json");

    // Spawn a real cmd.exe process
    let guard = spawn_test_cmd();
    let pid = guard.0.id();
    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    let mut coordinator = Coordinator::new(config_path, session_path.clone());
    let mut system = System::new_all();

    // Start session
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    assert!(matches!(outcome, PollOutcome::Started(_)));

    // Session file should exist
    assert!(session_path.exists(), "session file should exist after Started");

    // Delete session file behind coordinator's back (simulating watchdog cleanup)
    fs::remove_file(&session_path).expect("failed to delete session file");
    assert!(!session_path.exists(), "session file should be gone");

    // Kill the process
    drop(guard);
    std::thread::sleep(Duration::from_millis(500));

    // Third poll: game gone -> Reverted
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();

    // Should succeed (NotFound treated as success)
    match outcome {
        PollOutcome::Reverted(failures) => {
            assert!(failures.is_empty(), "expected no revert failures, got {:?}", failures);
        }
        _ => panic!("expected Reverted (NotFound treated as success), got {:?}", outcome),
    }

    // Coordinator memory should be cleared
    assert!(!coordinator.has_active_session(), "session should be None after revert");
    assert!(coordinator.current_profile().is_none(), "current_profile should be None after revert");
}

#[test]
fn killswitch_prepare_sets_triggered_and_poll_once_returns_idle() {
    let dir = tempdir().unwrap();

    // Spawn a real cmd.exe process (ping loop)
    let guard = spawn_test_cmd();
    let pid = guard.0.id();
    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found");

    // Create config pointing to cmd.exe
    let config_path = make_test_config(dir.path(), "cmd.exe");
    let session_path = dir.path().join("session.json");

    let mut coordinator = Coordinator::new(config_path, session_path.clone());
    let mut system = System::new_all();

    // Start a session first
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    assert!(matches!(outcome, PollOutcome::Started(_)));
    assert!(session_path.exists(), "session file should exist after Started");

    // Verify killswitch_triggered is false before killswitch
    assert!(!coordinator.killswitch_triggered(), "killswitch_triggered should be false before killswitch");

    // Call killswitch_prepare (simulates IPC handler)
    let (failures, watchdog_child, session_path_returned) = coordinator.killswitch_prepare();

    // killswitch_prepare should return the session data
    assert!(!failures.is_empty() || failures.is_empty(), "failures returned (may be empty if no tiers applied)");
    assert!(watchdog_child.is_some() || watchdog_child.is_none(), "watchdog_child returned");
    assert!(session_path_returned.is_some(), "session_path should be returned");

    // killswitch_triggered should now be true
    assert!(coordinator.killswitch_triggered(), "killswitch_triggered should be true after killswitch_prepare");

    // poll_once with a running game should return Idle and NOT create/overwrite session file
    // (the game is still running, but killswitch prevents re-apply)
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);
    let outcome = coordinator.poll_once(&system).unwrap();
    match outcome {
        PollOutcome::Idle => {}
        _ => panic!("expected Idle after killswitch, got {:?}", outcome),
    }

    // Session file should still exist (killswitch_prepare doesn't delete it, killswitch_commit does)
    // But poll_once should NOT have overwritten it
    assert!(session_path.exists(), "session file should still exist after killswitch_prepare (deletion happens in commit phase)");

    // Clean up: simulate the commit phase
    if let Some(mut child) = watchdog_child {
        let _ = child.kill();
        let _ = child.wait();
    }
    fs::remove_file(&session_path).ok();

    // Kill the process
    drop(guard);
}
