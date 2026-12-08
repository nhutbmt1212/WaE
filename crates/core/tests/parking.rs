use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::parking::CoreParkingOptimizer;
use serde_json::json;
use std::collections::BTreeMap;
use windows::Win32::System::Power::PowerGetActiveScheme;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::IsUserAnAdmin;

fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

fn make_test_profile() -> GameProfile {
    GameProfile {
        name: "test".to_string(),
        exes: vec!["cmd.exe".to_string()],
        enabled_tiers: std::collections::BTreeSet::new(),
        tier_settings: BTreeMap::new(),
    }
}

fn make_apply_ctx<'a>(profile: &'a GameProfile, settings: &'a Settings) -> ApplyCtx<'a> {
    ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile,
        settings,
    }
}

/// Read the current core parking min cores value using the same API as the optimizer
fn read_current_min_cores() -> Result<u32, Box<dyn std::error::Error>> {
    let mut active_guid_ptr = std::ptr::null_mut();
    let result = unsafe { PowerGetActiveScheme(HKEY_LOCAL_MACHINE, &mut active_guid_ptr) };
    if result.0 != 0 {
        return Err(format!("PowerGetActiveScheme failed: {}", result.0).into());
    }
    let active_guid = unsafe { *active_guid_ptr };
    unsafe { CoTaskMemFree(Some(active_guid_ptr as *mut _)) };

    // SUB_PROCESSOR: 54533251-82be-4824-96c1-47b60b740d00
    let sub_processor_guid = windows::core::GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    // ProcPerfCoreParkingMinCores: 0cc5b647-c1df-4637-891a-dec35c318583
    let min_cores_guid = windows::core::GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);

    let mut value: u32 = 0;
    let result = unsafe {
        windows::Win32::System::Power::PowerReadACValueIndex(
            HKEY_LOCAL_MACHINE,
            Some(&active_guid as *const _),
            Some(&sub_processor_guid as *const _),
            Some(&min_cores_guid as *const _),
            &mut value,
        )
    };
    if result.0 != 0 {
        return Err(format!("PowerReadACValueIndex failed: {}", result.0).into());
    }
    Ok(value)
}

#[test]
fn core_parking_is_supported_returns_true() {
    let optimizer = CoreParkingOptimizer;
    // is_supported() should return true if we can read the value (not elevation-gated)
    assert!(optimizer.is_supported(), "is_supported should be true when value is readable");
}

#[test]
#[ignore = "requires elevation (Power scheme mutation)"]
fn core_parking_apply_revert_elevated() {
    // This test requires elevation to mutate power scheme
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = CoreParkingOptimizer;

    // Read original value before apply
    let original_min_cores = read_current_min_cores().expect("Failed to read original min cores");
    eprintln!("Original min cores: {}", original_min_cores);

    // Apply - should set to 100
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify value is now 100
    let new_min_cores = read_current_min_cores().expect("Failed to read min cores after apply");
    assert_eq!(new_min_cores, 100, "Core parking min cores should be 100 after apply");

    // Verify undo blob structure
    assert!(undo.get("old_min_cores").is_some(), "undo should have old_min_cores");
    let undo_old = undo.get("old_min_cores").and_then(|v| v.as_u64()).expect("old_min_cores should be u64");
    assert_eq!(undo_old, original_min_cores as u64, "undo should contain original value");

    // Revert - should restore original value
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify value restored to original
    let restored_min_cores = read_current_min_cores().expect("Failed to read min cores after revert");
    assert_eq!(restored_min_cores, original_min_cores, "Core parking min cores should be restored to original value");
}

#[test]
#[ignore = "requires elevation (Power scheme mutation)"]
fn core_parking_revert_with_custom_undo_restores_exact_value() {
    // This test requires elevation to mutate power scheme
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = CoreParkingOptimizer;

    // First apply to ensure we have a known state
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Now craft an undo blob with a specific old_min_cores value (e.g., 50)
    let custom_undo = json!({ "old_min_cores": 50u32 });

    // Revert with custom undo should set to 50
    optimizer.revert(&custom_undo).expect("revert with custom undo should succeed");

    // Verify value is now 50
    let min_cores_after_custom = read_current_min_cores().expect("Failed to read min cores after custom revert");
    assert_eq!(min_cores_after_custom, 50, "Core parking min cores should be 50 after custom revert");

    // Clean up: restore to unparked state for other tests
    optimizer.apply(&ctx).expect("cleanup apply should succeed");
}

#[test]
fn core_parking_unelevated_asserts_is_supported_gate() {
    // Even if not elevated, is_supported() should return true (read-only check)
    // The apply may succeed or fail depending on system policy, but is_supported is not elevation-gated
    let optimizer = CoreParkingOptimizer;
    assert!(optimizer.is_supported(), "is_supported should be true even when unelevated");
}

#[test]
fn core_parking_unelevated_apply_error_contains_elevat_if_fails() {
    // When not elevated, apply may succeed or fail depending on system policy.
    // If it fails, the error message must contain "elevat" (our enrichment for ERROR_ACCESS_DENIED).
    if is_elevated() {
        // Skip if we happen to be elevated
        return;
    }

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = CoreParkingOptimizer;

    let result = optimizer.apply(&ctx);
    if let Err(e) = result {
        let err_msg = e.to_string().to_lowercase();
        assert!(err_msg.contains("elevat"), "Error should mention elevation: {}", err_msg);
    }
    // If apply succeeds (system allows it unelevated), that's also fine - no assertion needed
}
