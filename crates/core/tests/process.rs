use gameboost_core::process::{descendant_pids, exe_basename, find_game_pids};
use std::process::Command;
use std::thread;
use std::time::Duration;

fn spawn_test_cmd() -> std::process::Child {
    // Use ping as a long-running command that works reliably on Windows
    // ping -n 30 127.0.0.1 runs for ~30 seconds
    Command::new("cmd")
        .arg("/c")
        .arg("ping -n 30 127.0.0.1")
        .spawn()
        .expect("failed to spawn cmd")
}

#[test]
fn find_game_pids_matches_basename() {
    let mut child = spawn_test_cmd();
    let pid = child.id();

    thread::sleep(Duration::from_millis(500));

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

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn exe_basename_returns_correct_name() {
    let mut child = spawn_test_cmd();
    let pid = child.id();
    thread::sleep(Duration::from_millis(500));

    let basename = exe_basename(pid);
    assert_eq!(basename, Some("cmd.exe".to_string()));

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn descendant_pids_returns_empty_for_childless_pid() {
    // Use a non-existent PID - should return empty
    let descendants = descendant_pids(&[999999]);
    assert!(descendants.is_empty(), "non-existent PID should have no descendants");
}
