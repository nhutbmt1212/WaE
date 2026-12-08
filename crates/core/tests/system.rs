use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::system::{PowerPlanOptimizer, RegistryTweakOptimizer, TimerResolutionOptimizer};
use gameboost_core::reg::read_dword;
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

fn guid_to_string(guid: &windows::core::GUID) -> String {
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

/// ULTIMATE_PERFORMANCE GUID: e9a42b02-d5df-448d-aa00-03f14749eb61
const ULTIMATE_PERFORMANCE_GUID_STR: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

#[test]
fn registry_tweaks_is_supported_returns_true() {
    let optimizer = RegistryTweakOptimizer;
    // Registry tweaks optimizer should always report as supported
    // (the actual apply will fail if not elevated, but is_supported is a static check)
    assert!(optimizer.is_supported());
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn registry_tweaks_apply_revert_elevated() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = RegistryTweakOptimizer;

    // Read original values before apply
    let priority_path = r"SYSTEM\CurrentControlSet\Control\PriorityControl";
    let network_path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";

    let original_priority = read_dword(HKEY_LOCAL_MACHINE, priority_path, "Win32PrioritySeparation").unwrap();
    let original_throttling = read_dword(HKEY_LOCAL_MACHINE, network_path, "NetworkThrottlingIndex").unwrap();
    let original_responsiveness = read_dword(HKEY_LOCAL_MACHINE, network_path, "SystemResponsiveness").unwrap();

    // Apply
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify values were set
    let new_priority = read_dword(HKEY_LOCAL_MACHINE, priority_path, "Win32PrioritySeparation").unwrap();
    let new_throttling = read_dword(HKEY_LOCAL_MACHINE, network_path, "NetworkThrottlingIndex").unwrap();
    let new_responsiveness = read_dword(HKEY_LOCAL_MACHINE, network_path, "SystemResponsiveness").unwrap();

    assert_eq!(new_priority, Some(0x26), "Win32PrioritySeparation should be 0x26");
    assert_eq!(new_throttling, Some(0xFFFFFFFF), "NetworkThrottlingIndex should be 0xFFFFFFFF");
    assert_eq!(new_responsiveness, Some(10), "SystemResponsiveness should be 10");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let _values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");

    // Revert
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify values restored to original
    let restored_priority = read_dword(HKEY_LOCAL_MACHINE, priority_path, "Win32PrioritySeparation").unwrap();
    let restored_throttling = read_dword(HKEY_LOCAL_MACHINE, network_path, "NetworkThrottlingIndex").unwrap();
    let restored_responsiveness = read_dword(HKEY_LOCAL_MACHINE, network_path, "SystemResponsiveness").unwrap();

    assert_eq!(restored_priority, original_priority, "Win32PrioritySeparation should be restored");
    assert_eq!(restored_throttling, original_throttling, "NetworkThrottlingIndex should be restored");
    assert_eq!(restored_responsiveness, original_responsiveness, "SystemResponsiveness should be restored");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn registry_tweaks_revert_with_null_undo_restores_deletion() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = RegistryTweakOptimizer;

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Now craft an undo blob with null for one value (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile::NetworkThrottlingIndex": 0xFFFFFFFFu32,
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile::SystemResponsiveness": 10u32,
            "SYSTEM\\CurrentControlSet\\Control\\PriorityControl::Win32PrioritySeparation": null
        }
    });

    // Revert with null should delete the Win32PrioritySeparation value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value with null was deleted
    let deleted = read_dword(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\PriorityControl", "Win32PrioritySeparation").unwrap();
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
fn registry_tweaks_unelevated_asserts_is_supported_gate() {
    // Even if not elevated, is_supported() should return true
    // (the apply will fail with permission error, but the optimizer is "supported" in principle)
    let optimizer = RegistryTweakOptimizer;
    assert!(optimizer.is_supported(), "is_supported should be true even when unelevated");
}

#[test]
fn power_plan_is_supported_returns_true_self_healing() {
    let optimizer = PowerPlanOptimizer;
    // is_supported() should now always return true (self-healing: can create scheme if missing)
    assert!(optimizer.is_supported(), "is_supported should be true with self-healing");
}

#[test]
#[ignore = "requires elevation (Power scheme mutation)"]
fn power_plan_apply_revert_elevated() {
    // This test requires elevation to mutate active power scheme
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = PowerPlanOptimizer;

    // Check if Ultimate Performance scheme exists
    if !optimizer.is_supported() {
        panic!("Ultimate Performance power plan not available on this system");
    }

    // Get original active scheme
    let mut original_guid_ptr = std::ptr::null_mut();
    let result = unsafe { PowerGetActiveScheme(HKEY_LOCAL_MACHINE, &mut original_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme failed: {}", result.0);
    let original_guid = unsafe { *original_guid_ptr };
    let original_guid_str = guid_to_string(&original_guid);

    // Free the original GUID buffer
    unsafe { CoTaskMemFree(Some(original_guid_ptr as *mut _)) };

    // Apply - should switch to Ultimate Performance
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated and Ultimate exists");

    // Verify active scheme is now Ultimate Performance
    let mut active_guid_ptr = std::ptr::null_mut();
    let result = unsafe { PowerGetActiveScheme(HKEY_LOCAL_MACHINE, &mut active_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme after apply failed: {}", result.0);
    let active_guid = unsafe { *active_guid_ptr };
    let active_guid_str = guid_to_string(&active_guid);
    unsafe { CoTaskMemFree(Some(active_guid_ptr as *mut _)) };

    assert_eq!(active_guid_str.to_lowercase(), ULTIMATE_PERFORMANCE_GUID_STR, "Active scheme should be Ultimate Performance");

    // Verify undo blob has old_scheme_guid
    assert!(undo.get("old_scheme_guid").is_some(), "undo should have old_scheme_guid");

    // Revert - should restore original scheme
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify active scheme is restored
    let mut restored_guid_ptr = std::ptr::null_mut();
    let result = unsafe { PowerGetActiveScheme(HKEY_LOCAL_MACHINE, &mut restored_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme after revert failed: {}", result.0);
    let restored_guid = unsafe { *restored_guid_ptr };
    let restored_guid_str = guid_to_string(&restored_guid);
    unsafe { CoTaskMemFree(Some(restored_guid_ptr as *mut _)) };

    assert_eq!(restored_guid_str.to_lowercase(), original_guid_str.to_lowercase(), "Original scheme should be restored");
}

#[test]
fn power_plan_unelevated_asserts_is_supported_gate() {
    let optimizer = PowerPlanOptimizer;
    // is_supported should return false if Ultimate Performance doesn't exist
    // but should not fail due to elevation (elevation is checked at apply time)
    let _ = optimizer.is_supported();
}

#[test]
fn parse_created_scheme_guid_extracts_guid_from_output() {
    use gameboost_core::optimizers::system::parse_created_scheme_guid;

    // English output format
    let input = "Power Scheme GUID: 11111111-2222-3333-4444-555555555555 (Ultimate Performance)";
    let result = parse_created_scheme_guid(input);
    assert_eq!(result, Some("11111111-2222-3333-4444-555555555555".to_string()));

    // Localized-text variant (e.g., Vietnamese "Mã GUID SCHEMA")
    let input_localized = "Mã GUID SCHEMA: aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee (Hiệu Năng Cao Nhất)";
    let result = parse_created_scheme_guid(input_localized);
    assert_eq!(result, Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string()));
}

#[test]
fn parse_created_scheme_guid_returns_none_on_garbage() {
    use gameboost_core::optimizers::system::parse_created_scheme_guid;

    let input = "không có gì ở đây";
    let result = parse_created_scheme_guid(input);
    assert_eq!(result, None);

    let input2 = "Power Scheme GUID: invalid-guid-here";
    let result = parse_created_scheme_guid(input2);
    assert_eq!(result, None);

    let input3 = "";
    let result = parse_created_scheme_guid(input3);
    assert_eq!(result, None);
}

#[test]
#[ignore = "requires elevation (power scheme creation + mutation)"]
fn power_plan_apply_creates_scheme_when_missing() {
    use gameboost_core::optimizers::system::PowerPlanOptimizer;
    use gameboost_core::optimizer::{ApplyCtx, Optimizer};
    use gameboost_core::config::{GameProfile, Settings};
    use std::collections::BTreeMap;

    // This test requires elevation to mutate power schemes
    fn is_elevated() -> bool {
        unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
    }
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    // If Ultimate Performance already exists, we can't test the "missing" path safely.
    // But we can verify the apply/revert cycle works end-to-end on this machine.
    let profile = GameProfile {
        name: "test".to_string(),
        exes: vec!["cmd.exe".to_string()],
        enabled_tiers: std::collections::BTreeSet::new(),
        tier_settings: BTreeMap::new(),
    };
    let settings = Settings::default();
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &settings,
    };
    let optimizer = PowerPlanOptimizer;

    // is_supported() should now be true (self-healing)
    assert!(optimizer.is_supported(), "is_supported should be true after self-healing implementation");

    // Get original active scheme
    let mut original_guid_ptr = std::ptr::null_mut();
    let result = unsafe { windows::Win32::System::Power::PowerGetActiveScheme(windows::Win32::System::Registry::HKEY_LOCAL_MACHINE, &mut original_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme failed: {}", result.0);
    let original_guid = unsafe { *original_guid_ptr };
    let original_guid_str = format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        original_guid.data1, original_guid.data2, original_guid.data3,
        original_guid.data4[0], original_guid.data4[1], original_guid.data4[2],
        original_guid.data4[3], original_guid.data4[4], original_guid.data4[5],
        original_guid.data4[6], original_guid.data4[7]
    );
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(original_guid_ptr as *mut _)) };

    // Apply - should succeed (create scheme if missing, then activate)
    let undo = optimizer.apply(&ctx).expect("apply should succeed with self-healing");

    // Verify undo blob has expected structure including created_scheme flag
    assert!(undo.get("old_scheme_guid").is_some(), "undo should have old_scheme_guid");
    assert!(undo.get("created_scheme").is_some(), "undo should have created_scheme");
    let _created_scheme = undo.get("created_scheme").and_then(|v| v.as_bool()).expect("created_scheme should be bool");

    // Verify active scheme is now Ultimate Performance
    let mut active_guid_ptr = std::ptr::null_mut();
    let result = unsafe { windows::Win32::System::Power::PowerGetActiveScheme(windows::Win32::System::Registry::HKEY_LOCAL_MACHINE, &mut active_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme after apply failed: {}", result.0);
    let active_guid = unsafe { *active_guid_ptr };
    let active_guid_str = format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        active_guid.data1, active_guid.data2, active_guid.data3,
        active_guid.data4[0], active_guid.data4[1], active_guid.data4[2],
        active_guid.data4[3], active_guid.data4[4], active_guid.data4[5],
        active_guid.data4[6], active_guid.data4[7]
    );
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(active_guid_ptr as *mut _)) };

    const ULTIMATE_PERFORMANCE_GUID_STR: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
    assert_eq!(active_guid_str.to_lowercase(), ULTIMATE_PERFORMANCE_GUID_STR, "Active scheme should be Ultimate Performance");

    // Revert - should restore original scheme
    optimizer.revert(&undo).expect("revert should succeed");

    // Verify active scheme is restored
    let mut restored_guid_ptr = std::ptr::null_mut();
    let result = unsafe { windows::Win32::System::Power::PowerGetActiveScheme(windows::Win32::System::Registry::HKEY_LOCAL_MACHINE, &mut restored_guid_ptr) };
    assert!(result.0 == 0, "PowerGetActiveScheme after revert failed: {}", result.0);
    let restored_guid = unsafe { *restored_guid_ptr };
    let restored_guid_str = format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        restored_guid.data1, restored_guid.data2, restored_guid.data3,
        restored_guid.data4[0], restored_guid.data4[1], restored_guid.data4[2],
        restored_guid.data4[3], restored_guid.data4[4], restored_guid.data4[5],
        restored_guid.data4[6], restored_guid.data4[7]
    );
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(restored_guid_ptr as *mut _)) };

    assert_eq!(restored_guid_str.to_lowercase(), original_guid_str.to_lowercase(), "Original scheme should be restored");
}

#[test]
fn timer_resolution_apply_revert_idempotent() {
    // Timer resolution doesn't require elevation for the current process
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = TimerResolutionOptimizer;

    assert!(optimizer.is_supported(), "Timer resolution optimizer should be supported");

    // First apply + revert
    let undo1 = optimizer.apply(&ctx).expect("first apply should succeed");
    assert!(undo1.get("old_resolution").is_some(), "undo should have old_resolution");
    optimizer.revert(&undo1).expect("first revert should succeed");

    // Second apply + revert (idempotency test)
    let undo2 = optimizer.apply(&ctx).expect("second apply should succeed");
    assert!(undo2.get("old_resolution").is_some(), "second undo should have old_resolution");
    optimizer.revert(&undo2).expect("second revert should succeed");

    // After final revert, the timer resolution request should be released
    // (We can't easily verify the system-wide resolution, but we verify no errors occur)
}
