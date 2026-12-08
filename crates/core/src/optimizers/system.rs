use crate::optimizer::{ApplyCtx, Optimizer};
use crate::reg::{delete_value, read_dword, write_dword};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::process::Command;
use std::os::windows::process::CommandExt;
use windows::Win32::Foundation::{BOOL, WIN32_ERROR};
use windows::Win32::System::Power::{
    PowerEnumerate, PowerGetActiveScheme, PowerSetActiveScheme, ACCESS_SCHEME,
};
use windows::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::GUID;

/// ULTIMATE_PERFORMANCE GUID: e9a42b02-d5df-448d-aa00-03f14749eb61
const ULTIMATE_PERFORMANCE_GUID: GUID = GUID::from_u128(0xe9a42b02_d5df_448d_aa00_03f14749eb61);

fn guid_to_string(guid: &GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7]
    )
}

fn string_to_guid(s: &str) -> Result<GUID> {
    // Parse GUID from string format: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 {
        bail!("Invalid GUID format: {}", s);
    }
    let data1 = u32::from_str_radix(parts[0], 16).context("Invalid GUID data1")?;
    let data2 = u16::from_str_radix(parts[1], 16).context("Invalid GUID data2")?;
    let data3 = u16::from_str_radix(parts[2], 16).context("Invalid GUID data3")?;
    let data4_part1 = u8::from_str_radix(&parts[3][0..2], 16).context("Invalid GUID data4[0]")?;
    let data4_part2 = u8::from_str_radix(&parts[3][2..4], 16).context("Invalid GUID data4[1]")?;
    let data4_part3 = u8::from_str_radix(&parts[4][0..2], 16).context("Invalid GUID data4[2]")?;
    let data4_part4 = u8::from_str_radix(&parts[4][2..4], 16).context("Invalid GUID data4[3]")?;
    let data4_part5 = u8::from_str_radix(&parts[4][4..6], 16).context("Invalid GUID data4[4]")?;
    let data4_part6 = u8::from_str_radix(&parts[4][6..8], 16).context("Invalid GUID data4[5]")?;
    let data4_part7 = u8::from_str_radix(&parts[4][8..10], 16).context("Invalid GUID data4[6]")?;
    let data4_part8 = u8::from_str_radix(&parts[4][10..12], 16).context("Invalid GUID data4[7]")?;

    Ok(GUID {
        data1,
        data2,
        data3,
        data4: [
            data4_part1,
            data4_part2,
            data4_part3,
            data4_part4,
            data4_part5,
            data4_part6,
            data4_part7,
            data4_part8,
        ],
    })
}

/// Parse the GUID of a newly created power scheme from `powercfg -duplicatescheme` stdout.
/// Extracts the first GUID-shaped (36-char hex+hyphens) match, locale-agnostic.
pub fn parse_created_scheme_guid(stdout: &str) -> Option<String> {
    // GUID regex: 8-4-4-4-12 hex chars (36 chars total with hyphens)
    let guid_regex = regex::Regex::new(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}").ok()?;
    guid_regex.find(stdout).map(|m| m.as_str().to_lowercase())
}

/// Check if Ultimate Performance power scheme exists
pub fn ultimate_performance_exists() -> bool {
    // Enumerate all power schemes and check if Ultimate Performance GUID is present
    let mut index = 0u32;
    loop {
        let mut buffer_size = 0u32;
        let result: WIN32_ERROR = unsafe {
            PowerEnumerate(
                HKEY_LOCAL_MACHINE,
                None,
                None,
                ACCESS_SCHEME,
                index,
                None,
                &mut buffer_size,
            )
        };
        if result.0 != 0 {
            if result.0 == 259 {
                // ERROR_NO_MORE_ITEMS
                break;
            }
            return false;
        }

        let mut buffer = vec![0u8; buffer_size as usize];
        let result: WIN32_ERROR = unsafe {
            PowerEnumerate(
                HKEY_LOCAL_MACHINE,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some(buffer.as_mut_ptr()),
                &mut buffer_size,
            )
        };
        if result.0 != 0 {
            return false;
        }

        if buffer_size >= std::mem::size_of::<GUID>() as u32 {
            let guid = unsafe { *(buffer.as_ptr() as *const GUID) };
            if guid == ULTIMATE_PERFORMANCE_GUID {
                return true;
            }
        }

        index += 1;
    }
    false
}

/// Get the active power scheme GUID
fn get_active_scheme() -> Result<GUID> {
    let mut active_guid_ptr = std::ptr::null_mut();
    let result: WIN32_ERROR = unsafe { PowerGetActiveScheme(HKEY_LOCAL_MACHINE, &mut active_guid_ptr) };
    if result.0 != 0 {
        bail!("PowerGetActiveScheme failed with error code: {}", result.0);
    }
    let guid = unsafe { *active_guid_ptr };
    // Free the buffer allocated by PowerGetActiveScheme
    unsafe { CoTaskMemFree(Some(active_guid_ptr as *mut _)) };
    Ok(guid)
}

/// Set the active power scheme
fn set_active_scheme(guid: &GUID) -> Result<()> {
    let result: WIN32_ERROR = unsafe { PowerSetActiveScheme(HKEY_LOCAL_MACHINE, Some(guid as *const _)) };
    if result.0 != 0 {
        bail!("PowerSetActiveScheme failed with error code: {}", result.0);
    }
    Ok(())
}

/// Read a registry DWORD value, returning None if not found
fn read_reg_dword(hkey: HKEY, path: &str, value: &str) -> Result<Option<u32>> {
    read_dword(hkey, path, value)
}

/// Write a registry DWORD value
fn write_reg_dword(hkey: HKEY, path: &str, value: &str, data: u32) -> Result<()> {
    write_dword(hkey, path, value, data)
}

/// Delete a registry value
fn delete_reg_value(hkey: HKEY, path: &str, value: &str) -> Result<()> {
    delete_value(hkey, path, value)
}

/// Registry keys and values for registry_tweaks optimizer
const REG_TWEAKS: &[(&str, &str, u32)] = &[
    (
        r"SYSTEM\CurrentControlSet\Control\PriorityControl",
        "Win32PrioritySeparation",
        0x26,
    ),
    (
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
        "NetworkThrottlingIndex",
        0xFFFFFFFF,
    ),
    (
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
        "SystemResponsiveness",
        10,
    ),
];

/// Optimizer for power plan (power_plan)
pub struct PowerPlanOptimizer;

impl Optimizer for PowerPlanOptimizer {
    fn id(&self) -> &'static str {
        "power_plan"
    }

    fn is_supported(&self) -> bool {
        // Self-healing: we can create the scheme if missing, so always supported on Windows
        true
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        // Get current active scheme for undo
        let old_guid = get_active_scheme()?;
        let old_guid_str = guid_to_string(&old_guid);

        let mut created_scheme = false;
        let mut created_guid: Option<String> = None;

        // Check if Ultimate Performance exists; if not, create it
        if !ultimate_performance_exists() {
            // Run powercfg -duplicatescheme with CREATE_NO_WINDOW
            let output = Command::new("powercfg")
                .args(["-duplicatescheme", "e9a42b02-d5df-448d-aa00-03f14749eb61"])
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .output()
                .context("Failed to spawn powercfg -duplicatescheme")?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("powercfg -duplicatescheme failed: {}", stderr.trim());
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(guid) = parse_created_scheme_guid(&stdout) {
                created_guid = Some(guid);
                created_scheme = true;
            } else {
                bail!("powercfg -duplicatescheme succeeded but no GUID found in output: {}", stdout.trim());
            }
        }

        // Set Ultimate Performance scheme as active
        set_active_scheme(&ULTIMATE_PERFORMANCE_GUID)?;

        Ok(json!({
            "old_scheme_guid": old_guid_str,
            "created_scheme": created_scheme,
            "created_guid": created_guid,
        }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let old_guid_str = undo
            .get("old_scheme_guid")
            .and_then(|v| v.as_str())
            .context("undo blob missing old_scheme_guid")?;

        let created_scheme = undo
            .get("created_scheme")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let created_guid = undo
            .get("created_guid")
            .and_then(|v| v.as_str());

        // Restore old scheme FIRST
        let old_guid = string_to_guid(old_guid_str)?;
        set_active_scheme(&old_guid)?;

        // If we created a scheme, delete it AFTER restoring (best-effort)
        if created_scheme {
            if let Some(guid) = created_guid {
                let output = Command::new("powercfg")
                    .args(["-delete", guid])
                    .creation_flags(0x08000000) // CREATE_NO_WINDOW
                    .output();

                // Best-effort: log failure but don't fail the revert
                if let Err(e) = output {
                    eprintln!("Warning: failed to spawn powercfg -delete for {}: {}", guid, e);
                } else if let Ok(out) = output {
                    if !out.status.success() {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        eprintln!("Warning: powercfg -delete {} failed (non-fatal): {}", guid, stderr.trim());
                    }
                }
            }
        }

        Ok(())
    }
}

/// Optimizer for timer resolution (timer_resolution)
pub struct TimerResolutionOptimizer;

// NtSetTimerResolution is not in windows-rs 0.58, declare it ourselves
#[link(name = "ntdll")]
extern "system" {
    fn NtSetTimerResolution(
        RequestedResolution: u32,
        SetResolution: BOOL,
        CurrentResolution: *mut u32,
    ) -> i32;
}

impl Optimizer for TimerResolutionOptimizer {
    fn id(&self) -> &'static str {
        "timer_resolution"
    }

    fn is_supported(&self) -> bool {
        true // Always supported on Windows
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        // 0.5ms = 5000 (in 100ns units)
        const REQUESTED_RESOLUTION: u32 = 5000;
        let mut current_resolution: u32 = 0;

        let status = unsafe {
            NtSetTimerResolution(REQUESTED_RESOLUTION, BOOL(1), &mut current_resolution)
        };

        if status < 0 {
            bail!("NtSetTimerResolution failed with status: 0x{:x}", status);
        }

        Ok(json!({ "old_resolution": current_resolution }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let old_resolution = undo
            .get("old_resolution")
            .and_then(|v| v.as_u64())
            .context("undo blob missing old_resolution")? as u32;

        // Release the timer resolution request by calling with SetResolution=FALSE
        // We pass the old resolution as the requested resolution, but with SetResolution=FALSE
        // this tells the system to decrement the reference count for that resolution
        let mut dummy: u32 = 0;
        let status = unsafe { NtSetTimerResolution(old_resolution, BOOL(0), &mut dummy) };

        if status < 0 {
            bail!("NtSetTimerResolution (revert) failed with status: 0x{:x}", status);
        }

        Ok(())
    }
}

/// Optimizer for registry tweaks (registry_tweaks)
pub struct RegistryTweakOptimizer;

impl Optimizer for RegistryTweakOptimizer {
    fn id(&self) -> &'static str {
        "registry_tweaks"
    }

    fn is_supported(&self) -> bool {
        true // Always supported in principle; apply will fail if not elevated
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        for (path, name, target_value) in REG_TWEAKS {
            // Read current value for undo
            let old_value = read_reg_dword(HKEY_LOCAL_MACHINE, path, name)?;
            let key = format!("{}::{}", path, name);

            match old_value {
                Some(v) => {
                    values.insert(key, json!(v));
                }
                None => {
                    values.insert(key, Value::Null);
                }
            }

            // Write new value
            write_reg_dword(HKEY_LOCAL_MACHINE, path, name, *target_value)
                .with_context(|| format!("Failed to write {}\\{}", path, name))?;
        }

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
                delete_reg_value(HKEY_LOCAL_MACHINE, path, name)
                    .with_context(|| format!("Failed to delete {}\\{}", path, name))?;
            } else if let Some(v) = old_value.as_u64() {
                // Restore old value
                write_reg_dword(HKEY_LOCAL_MACHINE, path, name, v as u32)
                    .with_context(|| format!("Failed to restore {}\\{}", path, name))?;
            }
        }

        Ok(())
    }
}
