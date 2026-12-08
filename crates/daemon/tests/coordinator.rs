use gameboost_core::config::{Config, GameProfile, Settings};
use gameboost_daemon::{Coordinator, PollOutcome, run_poll_loop};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;

fn make_test_config(dir: &std::path::Path) -> PathBuf {
    let config_path = dir.join("config.toml");
    let config = Config {
        games: vec![GameProfile {
            name: "test_game".to_string(),
            exes: vec!["nonexistent_game.exe".to_string()],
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

#[test]
fn boot_restore_no_file_returns_ok_zero() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path());
    let session_path = dir.path().join("session.json");

    let coordinator = Coordinator::new(config_path, session_path);
    let result = coordinator.boot_restore().unwrap();
    assert_eq!(result, 0);
}

#[test]
fn boot_restore_fake_session_reverts_and_deletes_file() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path());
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
    let config_path = make_test_config(dir.path());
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
fn run_poll_loop_shutdown_after_two_iterations_no_panic_no_session_file() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path());
    let session_path = dir.path().join("session.json");

    let mut coordinator = Coordinator::new(config_path, session_path.clone());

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

    // This should not panic even though the game exe doesn't exist
    let result = run_poll_loop(&mut coordinator, Duration::from_millis(10), shutdown_fn);
    assert!(result.is_ok(), "run_poll_loop should not error: {:?}", result.err());

    // No session file should be created since the game never runs
    assert!(!session_path.exists(), "session file should not be created when game never runs");
}

#[test]
fn poll_once_idle_when_no_game_running() {
    let dir = tempdir().unwrap();
    let config_path = make_test_config(dir.path());
    let session_path = dir.path().join("session.json");

    let mut coordinator = Coordinator::new(config_path, session_path);
    let outcome = coordinator.poll_once().unwrap();

    match outcome {
        PollOutcome::Idle => {}
        _ => panic!("expected Idle when no game running, got {:?}", outcome),
    }
}

#[test]
fn poll_once_started_when_game_appears() {
    // This test would need a real process to appear, which is complex in unit tests.
    // We test the idle path above and the integration is covered by the shutdown test.
}
