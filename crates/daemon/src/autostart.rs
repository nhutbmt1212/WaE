//! Autostart scheduled task management for GameBoost daemon

use anyhow::{Context, Result};
use std::process::Command;

const TASK_NAME: &str = "GameBoostDaemon";

/// Build the command-line arguments for installing the scheduled task
pub fn build_install_args(exe_path: &str) -> Vec<String> {
    vec![
        "/Create".to_string(),
        "/TN".to_string(),
        TASK_NAME.to_string(),
        "/TR".to_string(),
        format!("\"{}\"", exe_path),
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
#[allow(dead_code)]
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
pub fn install() -> Result<()> {
    let current_exe = std::env::current_exe()
        .context("failed to get current executable path")?;

    let exe_path = current_exe.to_string_lossy().to_string();
    let args = build_install_args(&exe_path);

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
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Map "does not exist" error to Ok per spec
        if stderr.contains("does not exist") || stderr.contains("cannot find") {
            return Ok(());
        }
        anyhow::bail!("schtasks uninstall failed: {}", stderr);
    }

    Ok(())
}
