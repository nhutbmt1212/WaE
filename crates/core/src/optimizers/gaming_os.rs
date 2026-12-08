use crate::optimizer::{ApplyCtx, Optimizer};
use crate::reg::{delete_value, read_dword, read_sz, write_dword, write_sz};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

/// Optimizer for GameDVR (HKCU - unelevated)
///
/// Disables GameDVR by setting:
/// - HKCU\System\GameConfigStore\GameDVR_Enabled = 0
/// - HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR\AppCaptureEnabled = 0
pub struct GameDVROptimizer;

impl Optimizer for GameDVROptimizer {
    fn id(&self) -> &'static str {
        "sys_gamedvr"
    }

    fn is_supported(&self) -> bool {
        true // HKCU operations don't require elevation
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        // Path 1: HKCU\System\GameConfigStore\GameDVR_Enabled
        let path1 = r"System\GameConfigStore";
        let value1 = "GameDVR_Enabled";

        let old_1 = read_dword(HKEY_CURRENT_USER, path1, value1)
            .with_context(|| format!("Failed to read {}\\{}", path1, value1))?;
        let key1 = format!("{}::{}", path1, value1);
        match old_1 {
            Some(v) => values.insert(key1, json!(v)),
            None => values.insert(key1, Value::Null),
        };

        write_dword(HKEY_CURRENT_USER, path1, value1, 0)
            .with_context(|| format!("Failed to write {}\\{}", path1, value1))?;

        // Path 2: HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR\AppCaptureEnabled
        let path2 = r"SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR";
        let value2 = "AppCaptureEnabled";

        let old_2 = read_dword(HKEY_CURRENT_USER, path2, value2)
            .with_context(|| format!("Failed to read {}\\{}", path2, value2))?;
        let key2 = format!("{}::{}", path2, value2);
        match old_2 {
            Some(v) => values.insert(key2, json!(v)),
            None => values.insert(key2, Value::Null),
        };

        write_dword(HKEY_CURRENT_USER, path2, value2, 0)
            .with_context(|| format!("Failed to write {}\\{}", path2, value2))?;

        Ok(json!({ "values": values }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let values = undo
            .get("values")
            .and_then(|v| v.as_object())
            .context("undo blob missing values object")?;

        for (key, old_value) in values {
            // Parse "path::name" format
            let parts: Vec<&str> = key.splitn(2, "::").collect();
            if parts.len() != 2 {
                bail!("Invalid key format in undo blob: {}", key);
            }
            let path = parts[0];
            let name = parts[1];

            if old_value.is_null() {
                // Value was absent before, delete it
                delete_value(HKEY_CURRENT_USER, path, name)
                    .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
            } else if let Some(v) = old_value.as_u64() {
                // Restore old value
                write_dword(HKEY_CURRENT_USER, path, name, v as u32)
                    .with_context(|| format!("Failed to restore {}\\{}", path, name))?;
            }
        }

        Ok(())
    }
}

/// Optimizer for MMCSS Games Task Priority (HKLM - elevation required)
///
/// Sets the following values in:
/// HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games
/// - GPU Priority = 8 (DWORD)
/// - Priority = 6 (DWORD)
/// - SFIO Priority = "High" (REG_SZ)
pub struct MMCSSOptimizer;

impl Optimizer for MMCSSOptimizer {
    fn id(&self) -> &'static str {
        "sys_mmcss"
    }

    fn is_supported(&self) -> bool {
        true // HKLM operations are supported in principle; apply will fail if not elevated
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        let path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";

        // GPU Priority = 8 (DWORD)
        let gpu_priority_val = "GPU Priority";
        let old_gpu = read_dword(HKEY_LOCAL_MACHINE, path, gpu_priority_val)
            .with_context(|| format!("Failed to read {}\\{}", path, gpu_priority_val))?;
        let key_gpu = format!("{}::{}", path, gpu_priority_val);
        match old_gpu {
            Some(v) => values.insert(key_gpu, json!(v)),
            None => values.insert(key_gpu, Value::Null),
        };
        write_dword(HKEY_LOCAL_MACHINE, path, gpu_priority_val, 8)
            .with_context(|| format!("Failed to write {}\\{}", path, gpu_priority_val))?;

        // Priority = 6 (DWORD)
        let priority_val = "Priority";
        let old_priority = read_dword(HKEY_LOCAL_MACHINE, path, priority_val)
            .with_context(|| format!("Failed to read {}\\{}", path, priority_val))?;
        let key_priority = format!("{}::{}", path, priority_val);
        match old_priority {
            Some(v) => values.insert(key_priority, json!(v)),
            None => values.insert(key_priority, Value::Null),
        };
        write_dword(HKEY_LOCAL_MACHINE, path, priority_val, 6)
            .with_context(|| format!("Failed to write {}\\{}", path, priority_val))?;

        // SFIO Priority = "High" (REG_SZ)
        let sfio_priority_val = "SFIO Priority";
        let old_sfio = read_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val)
            .with_context(|| format!("Failed to read {}\\{}", path, sfio_priority_val))?;
        let key_sfio = format!("{}::{}", path, sfio_priority_val);
        match old_sfio {
            Some(v) => values.insert(key_sfio, json!(v)),
            None => values.insert(key_sfio, Value::Null),
        };
        write_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val, "High")
            .with_context(|| format!("Failed to write {}\\{}", path, sfio_priority_val))?;

        Ok(json!({ "values": values }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let values = undo
            .get("values")
            .and_then(|v| v.as_object())
            .context("undo blob missing values object")?;

        for (key, old_value) in values {
            // Parse "path::name" format
            let parts: Vec<&str> = key.splitn(2, "::").collect();
            if parts.len() != 2 {
                bail!("Invalid key format in undo blob: {}", key);
            }
            let path = parts[0];
            let name = parts[1];

            if old_value.is_null() {
                // Value was absent before - determine type from name and delete appropriately
                if name == "SFIO Priority" {
                    delete_value(HKEY_LOCAL_MACHINE, path, name)
                        .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
                } else {
                    delete_value(HKEY_LOCAL_MACHINE, path, name)
                        .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
                }
            } else if let Some(v) = old_value.as_u64() {
                // DWORD value - restore
                write_dword(HKEY_LOCAL_MACHINE, path, name, v as u32)
                    .with_context(|| format!("Failed to restore {}\\{}", path, name))?;
            } else if let Some(v) = old_value.as_str() {
                // String value (SFIO Priority) - restore
                write_sz(HKEY_LOCAL_MACHINE, path, name, v)
                    .with_context(|| format!("Failed to restore {}\\{}", path, name))?;
            }
        }

        Ok(())
    }
}
