// Daemon command tests — TDD Step 1: Write failing tests
//
// Tests for pure parse helpers and pipe-touching behavior when daemon is NOT running.

use gameboost_ui::daemon_cmd::{
    parse_status, parse_killswitch_response, parse_autostart_response,
    daemon_status, killswitch, get_default_config_path, StatusDto,
};

#[test]
fn parse_status_ok_true_returns_status_dto() {
    let json = serde_json::json!({
        "ok": true,
        "applied_tiers": ["cpu_priority", "cpu_ecoqos"],
        "profile": "gaming",
        "cpu_percent": 12.5,
        "ram_percent": 45.2
    });

    let result = parse_status(&json).expect("parse_status should succeed on ok:true");

    assert_eq!(result.connected, true);
    assert_eq!(result.applied_tiers, vec!["cpu_priority", "cpu_ecoqos"]);
    assert_eq!(result.profile, Some("gaming".to_string()));
    assert!((result.cpu_percent - 12.5).abs() < f32::EPSILON);
    assert!((result.ram_percent - 45.2).abs() < f32::EPSILON);
}

#[test]
fn parse_status_ok_false_returns_err_with_error_payload() {
    let json = serde_json::json!({
        "ok": false,
        "error": "internal daemon error"
    });

    let result = parse_status(&json);
    assert!(result.is_err(), "Expected Err on ok:false");
    let err = result.unwrap_err();
    assert!(err.contains("internal daemon error"), "Error should contain payload error: {}", err);
}

#[test]
fn parse_status_missing_ok_field_returns_err() {
    let json = serde_json::json!({
        "applied_tiers": [],
        "profile": null,
        "cpu_percent": 0.0,
        "ram_percent": 0.0
    });

    let result = parse_status(&json);
    assert!(result.is_err(), "Expected Err when ok field is missing");
}

#[test]
fn parse_killswitch_ok_true_returns_ok() {
    let json = serde_json::json!({
        "ok": true,
        "action": "reverted",
        "failures": []
    });

    let result = parse_killswitch_response(&json);
    assert!(result.is_ok(), "Expected Ok on ok:true");
}

#[test]
fn parse_killswitch_ok_false_returns_err_with_error_payload() {
    let json = serde_json::json!({
        "ok": false,
        "error": "killswitch failed: session file not found"
    });

    let result = parse_killswitch_response(&json);
    assert!(result.is_err(), "Expected Err on ok:false");
    let err = result.unwrap_err();
    assert!(err.contains("killswitch failed"), "Error should contain payload error: {}", err);
}

#[test]
fn parse_autostart_ok_true_returns_installed() {
    let json = serde_json::json!({
        "ok": true,
        "installed": true
    });

    let result = parse_autostart_response(&json).expect("parse_autostart_response should succeed");
    assert_eq!(result, true);
}

#[test]
fn parse_autostart_ok_false_returns_err() {
    let json = serde_json::json!({
        "ok": false,
        "error": "requires elevation"
    });

    let result = parse_autostart_response(&json);
    assert!(result.is_err(), "Expected Err on ok:false");
    let err = result.unwrap_err();
    assert!(err.contains("requires elevation"), "Error should contain payload error: {}", err);
}

#[test]
fn daemon_status_when_daemon_not_running_returns_connected_false() {
    // This test runs on a machine where daemon is NOT running.
    // Pipe connection error → connected:false with message (NOT Err).
    let result = daemon_status();
    assert!(result.is_ok(), "daemon_status should return Ok even when daemon not running");
    let status = result.unwrap();
    assert_eq!(status.connected, false, "Expected connected:false when daemon not running");
    // applied_tiers should be empty, profile None, cpu/ram 0.0
    assert!(status.applied_tiers.is_empty());
    assert_eq!(status.profile, None);
    assert_eq!(status.cpu_percent, 0.0);
    assert_eq!(status.ram_percent, 0.0);
}

#[test]
fn killswitch_when_daemon_not_running_returns_err_containing_daemon_not_running() {
    // Daemon not running → pipe error → Err containing "daemon not running"
    let result = killswitch();
    assert!(result.is_err(), "Expected Err when daemon not running");
    let err = result.unwrap_err();
    assert!(
        err.to_lowercase().contains("daemon not running") || err.to_lowercase().contains("pipe") || err.to_lowercase().contains("connection"),
        "Error should mention daemon not running or pipe/connection issue: {}",
        err
    );
}

#[test]
fn get_default_config_path_returns_exe_dir_gameboost_toml() {
    let path = get_default_config_path();
    // Should end with \gameboost.toml
    assert!(path.ends_with(r"\gameboost.toml") || path.ends_with("/gameboost.toml"), "Path should end with gameboost.toml: {}", path);
    // Should be absolute
    assert!(std::path::Path::new(&path).is_absolute(), "Path should be absolute: {}", path);
}
