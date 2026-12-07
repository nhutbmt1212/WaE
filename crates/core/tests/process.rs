use gameboost_core::process::{descendant_pids, exe_basename, find_game_pids};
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
    // Use ping as a long-running command that works reliably on Windows
    // ping -n 30 127.0.0.1 runs for ~30 seconds
    let child = Command::new("cmd")
        .arg("/c")
        .arg("ping -n 30 127.0.0.1")
        .spawn()
        .expect("failed to spawn cmd");
    ChildGuard(child)
}

/// Poll `find_game_pids` until the given PID appears or timeout expires.
fn wait_for_pid(pid: u32, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        let pids = find_game_pids(&["cmd.exe".to_string()]);
        if pids.contains(&pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn find_game_pids_matches_basename() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found in process table");

    let pids = find_game_pids(&["cmd.exe".to_string()]);
    assert!(
        pids.contains(&pid),
        "find_game_pids should find cmd.exe by basename (pid={})",
        pid
    );

    let pids_upper = find_game_pids(&["CMD.EXE".to_string()]);
    assert!(
        pids_upper.contains(&pid),
        "find_game_pids should match case-insensitively (CMD.EXE)"
    );
}

#[test]
fn find_game_pids_exact_full_path_no_substring_match() {
    // Spawn test process and get its real full exe path via sysinfo
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found in process table");

    // Get the real full exe path of the spawned process
    let mut sys = System::new_all();
    sys.refresh_processes(ProcessesToUpdate::All);
    let process = sys.process(Pid::from_u32(pid)).expect("process should exist");
    let full_exe = process.exe().expect("process should have exe path");
    let full_path = full_exe.to_string_lossy().to_string();

    // Exact full path SHOULD match
    let pids_exact = find_game_pids(std::slice::from_ref(&full_path));
    assert!(
        pids_exact.contains(&pid),
        "find_game_pids should match exact full path: {}",
        full_path
    );

    // Extended path with suffix (substring of real path) should NOT match
    let extended_path = format!("{}.backup", full_path);
    let pids_substring = find_game_pids(std::slice::from_ref(&extended_path));
    assert!(
        !pids_substring.contains(&pid),
        "find_game_pids should NOT match substring/extended path: {}",
        extended_path
    );
}

#[test]
fn exe_basename_returns_correct_name() {
    let guard = spawn_test_cmd();
    let pid = guard.0.id();

    assert!(wait_for_pid(pid, Duration::from_secs(10)), "pid {pid} not found in process table");

    let basename = exe_basename(pid);
    assert_eq!(basename, Some("cmd.exe".to_string()));
}

#[test]
fn descendant_pids_returns_empty_for_childless_pid() {
    // Use a non-existent PID - should return empty.
    // (Current process has children from other tests in the suite;
    // a truly childless existing PID is hard to guarantee in a test suite
    // that spawns processes. Non-existent PID correctly exercises the
    // "no descendants found" code path.)
    let descendants = descendant_pids(&[999999]);
    assert!(descendants.is_empty(), "non-existent PID should have no descendants");
}
