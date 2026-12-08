use crate::optimizer::{ApplyCtx, Optimizer};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerSetActiveScheme, PowerWriteACValueIndex,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::GUID;

/// SUB_PROCESSOR subgroup GUID: 54533251-82be-4824-96c1-47b60b740d00
const SUB_PROCESSOR_GUID: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);

/// Processor performance core parking min cores GUID: 0cc5b647-c1df-4637-891a-dec35c318583
const PROC_PERF_CORE_PARKING_MIN_CORES_GUID: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);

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

/// Set the active power scheme (refresh)
fn set_active_scheme(guid: &GUID) -> Result<()> {
    let result: WIN32_ERROR = unsafe { PowerSetActiveScheme(HKEY_LOCAL_MACHINE, Some(guid as *const _)) };
    if result.0 != 0 {
        bail!("PowerSetActiveScheme failed with error code: {}", result.0);
    }
    Ok(())
}

/// Read the current AC value index for a power setting
fn read_ac_value_index(scheme_guid: &GUID, sub_guid: &GUID, setting_guid: &GUID) -> Result<u32> {
    let mut value: u32 = 0;
    let result: WIN32_ERROR = unsafe {
        PowerReadACValueIndex(
            HKEY_LOCAL_MACHINE,
            Some(scheme_guid as *const _),
            Some(sub_guid as *const _),
            Some(setting_guid as *const _),
            &mut value,
        )
    };
    if result.0 != 0 {
        bail!("PowerReadACValueIndex failed with error code: {}", result.0);
    }
    Ok(value)
}

/// Write the AC value index for a power setting
fn write_ac_value_index(scheme_guid: &GUID, sub_guid: &GUID, setting_guid: &GUID, value: u32) -> Result<()> {
    let result: WIN32_ERROR = unsafe {
        PowerWriteACValueIndex(
            HKEY_LOCAL_MACHINE,
            scheme_guid as *const _,
            Some(sub_guid as *const _),
            Some(setting_guid as *const _),
            value,
        )
    };
    if result.0 != 0 {
        // ERROR_ACCESS_DENIED = 5
        if result.0 == 5 {
            bail!("PowerWriteACValueIndex failed: requires elevation (ERROR_ACCESS_DENIED)");
        }
        bail!("PowerWriteACValueIndex failed with error code: {}", result.0);
    }
    Ok(())
}

/// Optimizer for CPU core parking (cpu_core_parking)
pub struct CoreParkingOptimizer;

impl Optimizer for CoreParkingOptimizer {
    fn id(&self) -> &'static str {
        "cpu_core_parking"
    }

    fn is_supported(&self) -> bool {
        // Check if we can read the current value (doesn't require elevation)
        let Ok(active_scheme) = get_active_scheme() else {
            return false;
        };
        read_ac_value_index(&active_scheme, &SUB_PROCESSOR_GUID, &PROC_PERF_CORE_PARKING_MIN_CORES_GUID).is_ok()
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        let active_scheme = get_active_scheme().context("Failed to get active power scheme")?;

        // Read current min cores value for undo
        let old_min_cores = read_ac_value_index(
            &active_scheme,
            &SUB_PROCESSOR_GUID,
            &PROC_PERF_CORE_PARKING_MIN_CORES_GUID,
        )
        .context("Failed to read current core parking min cores value")?;

        // Write 100 (unpark all cores)
        write_ac_value_index(
            &active_scheme,
            &SUB_PROCESSOR_GUID,
            &PROC_PERF_CORE_PARKING_MIN_CORES_GUID,
            100,
        )
        .context("Failed to write core parking min cores value (100)")?;

        // Refresh the active scheme to apply changes
        set_active_scheme(&active_scheme).context("Failed to refresh active power scheme")?;

        Ok(json!({ "old_min_cores": old_min_cores }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let old_min_cores = undo
            .get("old_min_cores")
            .and_then(|v| v.as_u64())
            .context("undo blob missing old_min_cores")? as u32;

        let active_scheme = get_active_scheme().context("Failed to get active power scheme")?;

        // Write back exactly the old_min_cores value (never blanket 100)
        write_ac_value_index(
            &active_scheme,
            &SUB_PROCESSOR_GUID,
            &PROC_PERF_CORE_PARKING_MIN_CORES_GUID,
            old_min_cores,
        )
        .context("Failed to restore core parking min cores value")?;

        // Refresh the active scheme to apply changes
        set_active_scheme(&active_scheme).context("Failed to refresh active power scheme after revert")?;

        Ok(())
    }
}
