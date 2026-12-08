use crate::optimizer::{ApplyCtx, Optimizer};
use crate::reg::{delete_value, read_dword, read_sz, write_dword, write_sz};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

/// Registry paths for GameDVR (production defaults)
const GAMEDVR_PATH_1: &str = r"System\GameConfigStore";
const GAMEDVR_VALUE_1: &str = "GameDVR_Enabled";
const GAMEDVR_PATH_2: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR";
const GAMEDVR_VALUE_2: &str = "AppCaptureEnabled";

/// Registry path for MMCSS Games Task Priority (production default)
const MMCSS_PATH: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";
const MMCSS_GPU_PRIORITY: &str = "GPU Priority";
const MMCSS_PRIORITY: &str = "Priority";
const MMCSS_SFIO_PRIORITY: &str = "SFIO Priority";

/// Registry path for Power Throttling (HKLM - elevation required)
const POWER_THROTTLING_PATH: &str = r"SYSTEM\CurrentControlSet\Control\Power";
const POWER_THROTTLING_VALUE: &str = "PowerThrottlingOff";

/// Registry path for Game Mode (HKCU - unelevated)
const GAMEMODE_PATH: &str = r"Software\Microsoft\GameBar";
const GAMEMODE_VALUE_ALLOW: &str = "AllowAutoGameMode";
const GAMEMODE_VALUE_AUTO: &str = "AutoGameModeEnabled";

/// Registry path for Notifications (HKCU - unelevated)
const NOTIFICATIONS_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings";
const NOTIFICATIONS_VALUE: &str = "NOC_GLOBAL_SETTING_TOASTS_ENABLED";

/// Optimizer for GameDVR (HKCU - unelevated)
///
/// Disables GameDVR by setting:
/// - HKCU\System\GameConfigStore\GameDVR_Enabled = 0
/// - HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR\AppCaptureEnabled = 0
///
/// Paths can be overridden for testing via `with_paths()`.
pub struct GameDVROptimizer {
    path1: &'static str,
    value1: &'static str,
    path2: &'static str,
    value2: &'static str,
}

impl GameDVROptimizer {
    /// Create with production default paths
    pub fn new() -> Self {
        Self {
            path1: GAMEDVR_PATH_1,
            value1: GAMEDVR_VALUE_1,
            path2: GAMEDVR_PATH_2,
            value2: GAMEDVR_VALUE_2,
        }
    }

    /// Create with custom paths (for testing)
    pub fn with_paths(path1: &'static str, value1: &'static str, path2: &'static str, value2: &'static str) -> Self {
        Self { path1, value1, path2, value2 }
    }
}

impl Default for GameDVROptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for GameDVROptimizer {
    fn id(&self) -> &'static str {
        "sys_gamedvr"
    }

    fn is_supported(&self) -> bool {
        true // HKCU operations don't require elevation
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        // Path 1
        let old_1 = read_dword(HKEY_CURRENT_USER, self.path1, self.value1)
            .with_context(|| format!("Failed to read {}\\{}", self.path1, self.value1))?;
        let key1 = format!("{}::{}", self.path1, self.value1);
        match old_1 {
            Some(v) => values.insert(key1, json!(v)),
            None => values.insert(key1, Value::Null),
        };

        write_dword(HKEY_CURRENT_USER, self.path1, self.value1, 0)
            .with_context(|| format!("Failed to write {}\\{}", self.path1, self.value1))?;

        // Path 2
        let old_2 = read_dword(HKEY_CURRENT_USER, self.path2, self.value2)
            .with_context(|| format!("Failed to read {}\\{}", self.path2, self.value2))?;
        let key2 = format!("{}::{}", self.path2, self.value2);
        match old_2 {
            Some(v) => values.insert(key2, json!(v)),
            None => values.insert(key2, Value::Null),
        };

        write_dword(HKEY_CURRENT_USER, self.path2, self.value2, 0)
            .with_context(|| format!("Failed to write {}\\{}", self.path2, self.value2))?;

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
///
/// Path can be overridden for testing via `with_path()`.
pub struct MMCSSOptimizer {
    path: &'static str,
}

impl MMCSSOptimizer {
    /// Create with production default path
    pub fn new() -> Self {
        Self { path: MMCSS_PATH }
    }

    /// Create with custom path (for testing)
    pub fn with_path(path: &'static str) -> Self {
        Self { path }
    }
}

impl Default for MMCSSOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for MMCSSOptimizer {
    fn id(&self) -> &'static str {
        "sys_mmcss"
    }

    fn is_supported(&self) -> bool {
        true // HKLM operations are supported in principle; apply will fail if not elevated
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        let path = self.path;

        // GPU Priority = 8 (DWORD)
        let old_gpu = read_dword(HKEY_LOCAL_MACHINE, path, MMCSS_GPU_PRIORITY)
            .with_context(|| format!("Failed to read {}\\{}", path, MMCSS_GPU_PRIORITY))?;
        let key_gpu = format!("{}::{}", path, MMCSS_GPU_PRIORITY);
        match old_gpu {
            Some(v) => values.insert(key_gpu, json!(v)),
            None => values.insert(key_gpu, Value::Null),
        };
        write_dword(HKEY_LOCAL_MACHINE, path, MMCSS_GPU_PRIORITY, 8)
            .with_context(|| format!("Failed to write {}\\{}", path, MMCSS_GPU_PRIORITY))?;

        // Priority = 6 (DWORD)
        let old_priority = read_dword(HKEY_LOCAL_MACHINE, path, MMCSS_PRIORITY)
            .with_context(|| format!("Failed to read {}\\{}", path, MMCSS_PRIORITY))?;
        let key_priority = format!("{}::{}", path, MMCSS_PRIORITY);
        match old_priority {
            Some(v) => values.insert(key_priority, json!(v)),
            None => values.insert(key_priority, Value::Null),
        };
        write_dword(HKEY_LOCAL_MACHINE, path, MMCSS_PRIORITY, 6)
            .with_context(|| format!("Failed to write {}\\{}", path, MMCSS_PRIORITY))?;

        // SFIO Priority = "High" (REG_SZ)
        let old_sfio = read_sz(HKEY_LOCAL_MACHINE, path, MMCSS_SFIO_PRIORITY)
            .with_context(|| format!("Failed to read {}\\{}", path, MMCSS_SFIO_PRIORITY))?;
        let key_sfio = format!("{}::{}", path, MMCSS_SFIO_PRIORITY);
        match old_sfio {
            Some(v) => values.insert(key_sfio, json!(v)),
            None => values.insert(key_sfio, Value::Null),
        };
        write_sz(HKEY_LOCAL_MACHINE, path, MMCSS_SFIO_PRIORITY, "High")
            .with_context(|| format!("Failed to write {}\\{}", path, MMCSS_SFIO_PRIORITY))?;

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
                // Value was absent before - delete it
                delete_value(HKEY_LOCAL_MACHINE, path, name)
                    .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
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

/// Optimizer for Power Throttling (HKLM - elevation required)
///
/// Disables power throttling by setting:
/// HKLM\SYSTEM\CurrentControlSet\Control\Power\PowerThrottlingOff = 1
///
/// Path can be overridden for testing via `with_path()`.
pub struct PowerThrottlingOptimizer {
    path: &'static str,
}

impl PowerThrottlingOptimizer {
    /// Create with production default path
    pub fn new() -> Self {
        Self { path: POWER_THROTTLING_PATH }
    }

    /// Create with custom path (for testing)
    pub fn with_path(path: &'static str) -> Self {
        Self { path }
    }
}

impl Default for PowerThrottlingOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for PowerThrottlingOptimizer {
    fn id(&self) -> &'static str {
        "sys_power_throttling"
    }

    fn is_supported(&self) -> bool {
        true // HKLM operations are supported in principle; apply will fail if not elevated
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        let path = self.path;

        // PowerThrottlingOff = 1 (DWORD)
        let old = read_dword(HKEY_LOCAL_MACHINE, path, POWER_THROTTLING_VALUE)
            .with_context(|| format!("Failed to read {}\\{}", path, POWER_THROTTLING_VALUE))?;
        let key = format!("{}::{}", path, POWER_THROTTLING_VALUE);
        match old {
            Some(v) => values.insert(key, json!(v)),
            None => values.insert(key, Value::Null),
        };
        write_dword(HKEY_LOCAL_MACHINE, path, POWER_THROTTLING_VALUE, 1)
            .with_context(|| format!("Failed to write {}\\{}", path, POWER_THROTTLING_VALUE))?;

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
                // Value was absent before - delete it
                delete_value(HKEY_LOCAL_MACHINE, path, name)
                    .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
            } else if let Some(v) = old_value.as_u64() {
                // DWORD value - restore
                write_dword(HKEY_LOCAL_MACHINE, path, name, v as u32)
                    .with_context(|| format!("Failed to restore {}\\{}", path, name))?;
            }
        }

        Ok(())
    }
}

/// Optimizer for Game Mode (HKCU - unelevated)
///
/// Enables Game Mode by setting:
/// - HKCU\Software\Microsoft\GameBar\AllowAutoGameMode = 1
/// - HKCU\Software\Microsoft\GameBar\AutoGameModeEnabled = 1
///
/// Paths can be overridden for testing via `with_paths()`.
pub struct GameModeOptimizer {
    path: &'static str,
    value_allow: &'static str,
    value_auto: &'static str,
}

impl GameModeOptimizer {
    /// Create with production default paths
    pub fn new() -> Self {
        Self {
            path: GAMEMODE_PATH,
            value_allow: GAMEMODE_VALUE_ALLOW,
            value_auto: GAMEMODE_VALUE_AUTO,
        }
    }

    /// Create with custom paths (for testing)
    pub fn with_paths(path: &'static str, value_allow: &'static str, value_auto: &'static str) -> Self {
        Self { path, value_allow, value_auto }
    }
}

impl Default for GameModeOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for GameModeOptimizer {
    fn id(&self) -> &'static str {
        "sys_gamemode"
    }

    fn is_supported(&self) -> bool {
        true // HKCU operations don't require elevation
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        // AllowAutoGameMode = 1 (DWORD)
        let old_allow = read_dword(HKEY_CURRENT_USER, self.path, self.value_allow)
            .with_context(|| format!("Failed to read {}\\{}", self.path, self.value_allow))?;
        let key_allow = format!("{}::{}", self.path, self.value_allow);
        match old_allow {
            Some(v) => values.insert(key_allow, json!(v)),
            None => values.insert(key_allow, Value::Null),
        };
        write_dword(HKEY_CURRENT_USER, self.path, self.value_allow, 1)
            .with_context(|| format!("Failed to write {}\\{}", self.path, self.value_allow))?;

        // AutoGameModeEnabled = 1 (DWORD)
        let old_auto = read_dword(HKEY_CURRENT_USER, self.path, self.value_auto)
            .with_context(|| format!("Failed to read {}\\{}", self.path, self.value_auto))?;
        let key_auto = format!("{}::{}", self.path, self.value_auto);
        match old_auto {
            Some(v) => values.insert(key_auto, json!(v)),
            None => values.insert(key_auto, Value::Null),
        };
        write_dword(HKEY_CURRENT_USER, self.path, self.value_auto, 1)
            .with_context(|| format!("Failed to write {}\\{}", self.path, self.value_auto))?;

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

/// Optimizer for Notifications (HKCU - unelevated)
///
/// Disables toast notifications by setting:
/// HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings\NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0
///
/// Path can be overridden for testing via `with_path()`.
pub struct NotificationsOptimizer {
    path: &'static str,
    value: &'static str,
}

impl NotificationsOptimizer {
    /// Create with production default path
    pub fn new() -> Self {
        Self {
            path: NOTIFICATIONS_PATH,
            value: NOTIFICATIONS_VALUE,
        }
    }

    /// Create with custom path (for testing)
    pub fn with_path(path: &'static str, value: &'static str) -> Self {
        Self { path, value }
    }
}

impl Default for NotificationsOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for NotificationsOptimizer {
    fn id(&self) -> &'static str {
        "sys_notifications"
    }

    fn is_supported(&self) -> bool {
        true // HKCU operations don't require elevation
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        let path = self.path;
        let value = self.value;

        // NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0 (DWORD)
        let old = read_dword(HKEY_CURRENT_USER, path, value)
            .with_context(|| format!("Failed to read {}\\{}", path, value))?;
        let key = format!("{}::{}", path, value);
        match old {
            Some(v) => values.insert(key, json!(v)),
            None => values.insert(key, Value::Null),
        };
        write_dword(HKEY_CURRENT_USER, path, value, 0)
            .with_context(|| format!("Failed to write {}\\{}", path, value))?;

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
