//! Daemon control commands — pure logic functions testable without Tauri.

use gameboost_daemon::ipc::send_command;
use serde_json::Value;
use std::process::Command;
use std::os::windows::process::CommandExt;

/// Status DTO returned to the frontend.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StatusDto {
    pub connected: bool,
    pub applied_tiers: Vec<String>,
    pub profile: Option<String>,
    pub cpu_percent: f32,
    pub ram_percent: f32,
}

/// Parse status response from daemon IPC.
/// ok:true → StatusDto with connected=true
/// ok:false → Err with payload error
pub fn parse_status(json: &Value) -> Result<StatusDto, String> {
    let ok = json.get("ok").and_then(|v| v.as_bool()).ok_or("missing ok field")?;
    if !ok {
        let error = json.get("error").and_then(|v| v.as_str()).unwrap_or("unknown error");
        return Err(error.to_string());
    }

    let applied_tiers = json
        .get("applied_tiers")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();

    let profile = json.get("profile").and_then(|v| v.as_str()).map(|s| s.to_string());

    let cpu_percent = json
        .get("cpu_percent")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(0.0);

    let ram_percent = json
        .get("ram_percent")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(0.0);

    Ok(StatusDto {
        connected: true,
        applied_tiers,
        profile,
        cpu_percent,
        ram_percent,
    })
}

/// Parse killswitch response from daemon IPC.
/// ok:true → Ok(())
/// ok:false → Err with payload error
pub fn parse_killswitch_response(json: &Value) -> Result<(), String> {
    let ok = json.get("ok").and_then(|v| v.as_bool()).ok_or("missing ok field")?;
    if !ok {
        let error = json.get("error").and_then(|v| v.as_str()).unwrap_or("unknown error");
        return Err(error.to_string());
    }
    Ok(())
}

/// Parse autostart response from daemon IPC.
/// ok:true → Ok(installed: bool)
/// ok:false → Err with payload error
pub fn parse_autostart_response(json: &Value) -> Result<bool, String> {
    let ok = json.get("ok").and_then(|v| v.as_bool()).ok_or("missing ok field")?;
    if !ok {
        let error = json.get("error").and_then(|v| v.as_str()).unwrap_or("unknown error");
        return Err(error.to_string());
    }
    let installed = json.get("installed").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(installed)
}

/// Get autostart status via IPC.
/// Daemon not running (pipe error) → Err "start daemon first"
/// Daemon running, ok:true → Ok(installed: bool)
/// Daemon running, ok:false → Err with payload error
#[tauri::command]
pub fn autostart_status() -> Result<bool, String> {
    match send_command("autostart_status") {
        Ok(response) => parse_autostart_response(&response),
        Err(_e) => {
            // Pipe error → daemon not running
            Err("start daemon first".to_string())
        }
    }
}

/// Get daemon status via IPC.
/// Daemon not running (pipe error) → Ok(StatusDto { connected: false, ... })
/// Daemon running, ok:true → Ok(StatusDto { connected: true, ... })
/// Daemon running, ok:false → Err with payload error
#[tauri::command]
pub fn daemon_status() -> Result<StatusDto, String> {
    match send_command("status") {
        Ok(response) => parse_status(&response),
        Err(_e) => {
            // Pipe error (daemon not running) → return connected:false, not Err
            Ok(StatusDto {
                connected: false,
                applied_tiers: Vec::new(),
                profile: None,
                cpu_percent: 0.0,
                ram_percent: 0.0,
            })
        }
    }
}

/// Trigger killswitch via IPC.
/// Daemon not running → Err containing "daemon not running"
/// Daemon running, ok:false → Err with payload error
/// Daemon running, ok:true → Ok(())
#[tauri::command]
pub fn killswitch() -> Result<(), String> {
    match send_command("killswitch") {
        Ok(response) => parse_killswitch_response(&response),
        Err(e) => {
            // Pipe error (daemon not running) → Err with clear message
            Err(format!("daemon not running: {}", e))
        }
    }
}

/// Get default config path: <exe_dir>\gameboost.toml
#[tauri::command]
pub fn get_default_config_path() -> String {
    let exe_path = std::env::current_exe().expect("failed to get current exe path");
    let exe_dir = exe_path.parent().expect("exe has no parent directory");
    exe_dir.join("gameboost.toml").to_string_lossy().to_string()
}

/// Start daemon elevated if not already running.
/// Probe with status first; if daemon responds → Ok(()) already running.
/// Else spawn `gameboost-daemon.exe --config <path>` from same dir as current_exe,
/// elevated via PowerShell `Start-Process -Verb RunAs` with CREATE_NO_WINDOW.
/// Spawn failure → Err with clear message.
#[tauri::command]
pub fn start_daemon(config_path: String) -> Result<(), String> {
    // Probe: try to get status
    match daemon_status() {
        Ok(status) if status.connected => {
            // Daemon already running
            return Ok(());
        }
        Ok(_) => {
            // Daemon not running (connected: false) - fall through to spawn
        }
        Err(e) => {
            // parse_status returned Err (ok:false from daemon) - treat as not running
            eprintln!("daemon status probe returned error: {}", e);
        }
    }

    // Get current exe directory
    let exe_path = std::env::current_exe().map_err(|e| format!("failed to get current exe: {}", e))?;
    let exe_dir = exe_path.parent().ok_or("exe has no parent directory")?;
    let daemon_exe = exe_dir.join("gameboost-daemon.exe");

    // Spawn elevated via PowerShell Start-Process -Verb RunAs
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-Command",
        &format!(
            "Start-Process -FilePath '{}' -ArgumentList '--config', '{}' -Verb RunAs -WindowStyle Hidden",
            daemon_exe.to_string_lossy(),
            config_path
        ),
    ])
    .creation_flags(0x08000000); // CREATE_NO_WINDOW

    let result = cmd.status().map_err(|e| format!("failed to spawn elevated daemon: {}", e))?;

    if !result.success() {
        return Err(format!("elevated daemon spawn failed with exit code: {:?}", result.code()));
    }

    Ok(())
}

/// Set autostart via IPC (daemon must be running elevated).
/// on=true → autostart_on, on=false → autostart_off
/// Daemon not running (pipe error) → Err "start daemon first"
/// ok:false → Err with payload error
#[tauri::command]
pub fn autostart_set(on: bool) -> Result<(), String> {
    let cmd = if on { "autostart_on" } else { "autostart_off" };

    match send_command(cmd) {
        Ok(response) => {
            parse_autostart_response(&response)?;
            Ok(())
        }
        Err(_e) => {
            // Pipe error → daemon not running
            Err("start daemon first".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_status_ok_true() {
        let json = serde_json::json!({
            "ok": true,
            "applied_tiers": ["cpu_priority", "cpu_ecoqos"],
            "profile": "gaming",
            "cpu_percent": 12.5,
            "ram_percent": 45.2
        });
        let result = parse_status(&json).unwrap();
        assert!(result.connected);
        assert_eq!(result.applied_tiers, vec!["cpu_priority", "cpu_ecoqos"]);
        assert_eq!(result.profile, Some("gaming".to_string()));
        assert!((result.cpu_percent - 12.5).abs() < f32::EPSILON);
        assert!((result.ram_percent - 45.2).abs() < f32::EPSILON);
    }

    #[test]
    fn test_parse_status_ok_false() {
        let json = serde_json::json!({
            "ok": false,
            "error": "internal daemon error"
        });
        let result = parse_status(&json);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("internal daemon error"));
    }

    #[test]
    fn test_parse_status_missing_ok() {
        let json = serde_json::json!({
            "applied_tiers": [],
            "profile": null,
            "cpu_percent": 0.0,
            "ram_percent": 0.0
        });
        let result = parse_status(&json);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_killswitch_ok_true() {
        let json = serde_json::json!({
            "ok": true,
            "action": "reverted",
            "failures": []
        });
        let result = parse_killswitch_response(&json);
        assert!(result.is_ok());
    }

    #[test]
    fn test_parse_killswitch_ok_false() {
        let json = serde_json::json!({
            "ok": false,
            "error": "killswitch failed: session file not found"
        });
        let result = parse_killswitch_response(&json);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("killswitch failed"));
    }

    #[test]
    fn test_parse_autostart_ok_true() {
        let json = serde_json::json!({
            "ok": true,
            "installed": true
        });
        let result = parse_autostart_response(&json).unwrap();
        assert!(result);
    }

    #[test]
    fn test_parse_autostart_ok_false() {
        let json = serde_json::json!({
            "ok": false,
            "error": "requires elevation"
        });
        let result = parse_autostart_response(&json);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("requires elevation"));
    }

    #[test]
    fn test_get_default_config_path() {
        let path = get_default_config_path();
        assert!(path.ends_with(r"\gameboost.toml") || path.ends_with("/gameboost.toml"));
        assert!(std::path::Path::new(&path).is_absolute());
    }
}
