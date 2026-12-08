//! Autostart scheduled task tests

use gameboost_daemon::autostart::{build_install_args, build_uninstall_args, install, is_installed, uninstall};
use std::path::Path;

#[test]
fn is_installed_returns_bool_without_panic() {
    // Test that is_installed() returns a bool without panicking
    // Machine state varies, so we only assert it returns a bool
    let result = is_installed();
    // Just verify it's a bool - the actual value depends on machine state
    let _: bool = result;
}

#[test]
fn uninstall_when_not_installed_returns_ok() {
    // Uninstall on a non-installed task: schtasks errors with "does not exist"
    // Map that to Ok per the spec
    let result = uninstall();
    assert!(result.is_ok(), "uninstall should return Ok even when task doesn't exist, got: {:?}", result);
}

#[test]
fn build_install_args_constructs_correct_command_without_config() {
    // Test the command-line builder function with a synthetic spaced path, no config
    let exe_path = r#"C:\Program Files\GameBoost\gameboost-daemon.exe"#;
    let args = build_install_args(exe_path, None);

    // Verify the structure: schtasks /Create /TN "GameBoostDaemon" /TR "\"<exe>\"" /SC ONLOGON /RL HIGHEST /F
    assert_eq!(args[0], "/Create");
    assert_eq!(args[1], "/TN");
    assert_eq!(args[2], "GameBoostDaemon");
    assert_eq!(args[3], "/TR");
    // The /TR value should have the exe path double-quoted inside, no --config
    assert_eq!(args[4], format!("\"{}\"", exe_path));
    assert_eq!(args[5], "/SC");
    assert_eq!(args[6], "ONLOGON");
    assert_eq!(args[7], "/RL");
    assert_eq!(args[8], "HIGHEST");
    assert_eq!(args[9], "/F");
}

#[test]
fn build_install_args_constructs_correct_command_with_config() {
    // Test the command-line builder with explicit config path
    let exe_path = r#"C:\Program Files\GameBoost\gameboost-daemon.exe"#;
    let config_path = r#"C:\Configs\gameboost.toml"#;
    let args = build_install_args(exe_path, Some(config_path));

    // Verify the structure includes --config with absolute path
    assert_eq!(args[0], "/Create");
    assert_eq!(args[1], "/TN");
    assert_eq!(args[2], "GameBoostDaemon");
    assert_eq!(args[3], "/TR");
    // The /TR value should have exe path AND --config with absolute path
    let expected_tr = format!("\"{}\" --config \"{}\"", exe_path, config_path);
    assert_eq!(args[4], expected_tr);
    assert_eq!(args[5], "/SC");
    assert_eq!(args[6], "ONLOGON");
    assert_eq!(args[7], "/RL");
    assert_eq!(args[8], "HIGHEST");
    assert_eq!(args[9], "/F");
}

#[test]
fn build_uninstall_args_constructs_correct_command() {
    let args = build_uninstall_args();

    // Verify: schtasks /Delete /TN "GameBoostDaemon" /F
    assert_eq!(args[0], "/Delete");
    assert_eq!(args[1], "/TN");
    assert_eq!(args[2], "GameBoostDaemon");
    assert_eq!(args[3], "/F");
}

#[test]
#[ignore = "requires elevation (scheduled task creation)"]
fn elevation_gated_install_uninstall_cycle() {
    // This test creates and deletes the real "GameBoostDaemon" task
    // Requires elevation - run with: cargo test -- --ignored

    // Check if we're elevated
    assert!(is_elevated(), "Test requires elevation (run as Administrator)");

    // Install with default config (will resolve to absolute)
    let result = install(Some(Path::new("config.toml")));
    assert!(result.is_ok(), "install failed: {:?}", result);

    // Verify installed
    assert!(is_installed(), "is_installed should return true after install");

    // Uninstall
    let result = uninstall();
    assert!(result.is_ok(), "uninstall failed: {:?}", result);

    // Verify uninstalled
    assert!(!is_installed(), "is_installed should return false after uninstall");
}

// Helper to check if running with elevation
fn is_elevated() -> bool {
    use std::process::Command;
    // Try to run a command that requires elevation (net session)
    Command::new("net")
        .arg("session")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}