use gameboost_daemon::watchdog::run_watchdog;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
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

fn current_exe_path() -> PathBuf {
    // Cargo sets CARGO_BIN_EXE_<bin-name> for integration tests of the same package.
    // The bin name in Cargo.toml is "gameboost-daemon" (dashes preserved).
    let bin_path = std::env::var("CARGO_BIN_EXE_gameboost-daemon")
        .expect("CARGO_BIN_EXE_gameboost-daemon not set; are you running via cargo test?");
    let path = PathBuf::from(bin_path);
    assert!(path.exists(), "binary not found at CARGO_BIN_EXE path: {:?}", path);
    path
}

/// Test (a): run_watchdog with parent pid = the test's own pid, run in a thread with 1s timeout
/// -> thread should still be running (no early exit)
#[test]
fn run_watchdog_with_live_parent_stays_alive() {
    let session_path = tempdir().unwrap().path().join("session.json");
    let parent_pid = std::process::id();

    let running = Arc::new(AtomicBool::new(true));
    let running_clone = running.clone();

    let handle = thread::spawn(move || {
        let result = run_watchdog(&session_path, parent_pid);
        running_clone.store(false, Ordering::SeqCst);
        result
    });

    // Wait 1 second - the watchdog should still be waiting for parent
    thread::sleep(Duration::from_secs(1));

    // Thread should still be running (parent is alive)
    assert!(running.load(Ordering::SeqCst), "watchdog should still be running with live parent");

    // Clean up - we can't easily stop the watchdog without killing ourselves,
    // so we just detach the thread. The test process ending will clean it up.
    // Note: In practice, the test process exit will signal the watchdog.
    drop(handle); // detach
}

/// Test (b): integration test - spawn cmd keeping alive, write fake session file,
/// spawn binary watchdog via current_exe subcommand pointing at cmd pid ->
/// watchdog exits QUICKLY (cmd killed -> signaled) WITHOUT reverting anything real
/// (fake session references a nonexistent pid - revert_all on it must be harmless;
/// assert the watchdog process exited and the session file handling matches design: file deleted after attempted revert)
#[test]
fn watchdog_subcommand_exits_when_parent_dies_and_handles_fake_session() {
    let dir = tempdir().unwrap();
    let session_path = dir.path().join("session.json");

    // Spawn a long-running cmd process
    let guard = spawn_test_cmd();
    let parent_pid = guard.0.id();

    // Create a fake session file with a non-existent PID
    let fake_undo = serde_json::json!({
        "entries": [{ "pid": 999999, "old_priority": 8 }]
    });
    let session_json = serde_json::json!({
        "profile_name": "test_game",
        "timestamp": "1234567890",
        "applied": [{ "tier": "cpu_priority", "undo": fake_undo }]
    });
    std::fs::write(&session_path, serde_json::to_string_pretty(&session_json).unwrap()).unwrap();
    assert!(session_path.exists(), "session file should exist before test");

    // Spawn the watchdog binary as a child process
    let exe_path = current_exe_path();
    let mut watchdog = Command::new(&exe_path)
        .arg("watchdog")
        .arg("--session")
        .arg(&session_path)
        .arg("--parent")
        .arg(parent_pid.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn watchdog");

    // Kill the parent process (cmd)
    drop(guard);
    thread::sleep(Duration::from_millis(500)); // give time for process to exit

    // Watchdog should exit quickly (parent died)
    let status = watchdog
        .wait()
        .expect("failed to wait for watchdog");

    assert!(status.success(), "watchdog should exit successfully, got status: {:?}", status);

    // Session file handling: the watchdog should have attempted revert and deleted the file
    // (even though revert on non-existent PID is harmless/no-op)
    assert!(!session_path.exists(), "session file should be deleted after watchdog runs");
}

/// Test that run_watchdog returns Ok when session file doesn't exist and parent dies
#[test]
fn run_watchdog_no_session_file_exits_cleanly() {
    let dir = tempdir().unwrap();
    let session_path = dir.path().join("nonexistent.json");
    let _parent_pid = std::process::id();

    // We can't easily test this without the parent dying, but we can test the
    // OpenProcess failure path by using an invalid PID.
    // However, the brief says: if OpenProcess fails for parent pid (dead/access denied)
    // -> treat as daemon-dead -> do session-file check immediately.
    // Let's test with a PID that definitely doesn't exist (999999).
    let result = run_watchdog(&session_path, 999999);

    // Should return Ok (cleanly handled)
    assert!(result.is_ok(), "run_watchdog with invalid parent pid should return Ok, got: {:?}", result.err());

    // No session file should be created
    assert!(!session_path.exists(), "no session file should be created");
}
