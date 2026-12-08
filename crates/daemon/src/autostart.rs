//! Autostart scheduled task management for GameBoost daemon

use anyhow::{Context, Result};
use std::path::Path;
use std::process::Command;

const TASK_NAME: &str = "GameBoostDaemon";

/// Build the command-line arguments for installing the scheduled task
pub fn build_install_args(exe_path: &str, config_path: Option<&str>) -> Vec<String> {
    let mut tr_value = format!("\"{}\"", exe_path);
    if let Some(cfg) = config_path {
        tr_value.push_str(&format!(" --config \"{}\"", cfg));
    }

    vec![
        "/Create".to_string(),
        "/TN".to_string(),
        TASK_NAME.to_string(),
        "/TR".to_string(),
        tr_value,
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/RL".to_string(),
        "HIGHEST".to_string(),
        "/F".to_string(),
    ]
}

/// Build the command-line arguments for uninstalling the scheduled task
pub fn build_uninstall_args() -> Vec<String> {
    vec![
        "/Delete".to_string(),
        "/TN".to_string(),
        TASK_NAME.to_string(),
        "/F".to_string(),
    ]
}

/// Check if the scheduled task is installed
pub fn is_installed() -> bool {
    let output = Command::new("schtasks")
        .args(["/Query", "/TN", TASK_NAME])
        .output();

    match output {
        Ok(output) => output.status.success(),
        Err(_) => false,
    }
}

/// Install the scheduled task for autostart
pub fn install(config_path: Option<&Path>) -> Result<()> {
    let current_exe = std::env::current_exe()
        .context("failed to get current executable path")?;

    let exe_path = current_exe.to_string_lossy().to_string();

    // Resolve config path to absolute if provided
    let config_abs = config_path.map(|p| {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        abs.to_string_lossy().to_string()
    });

    let args = build_install_args(&exe_path, config_abs.as_deref());

    let output = Command::new("schtasks")
        .args(&args)
        .output()
        .context("failed to execute schtasks")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("schtasks install failed: {}", stderr);
    }

    Ok(())
}

/// Uninstall the scheduled task
pub fn uninstall() -> Result<()> {
    let args = build_uninstall_args();

    let output = Command::new("schtasks")
        .args(&args)
        .output()
        .context("failed to execute schtasks")?;

    if !output.status.success() {
        // Locale-independent: after failed delete, check if task is actually gone.
        // If is_installed() returns false, the task doesn't exist (deleted or never existed) -> Ok.
        if !is_installed() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("schtasks uninstall failed: {}", stderr);
    }

    Ok(())
}
