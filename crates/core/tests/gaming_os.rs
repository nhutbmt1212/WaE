use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::gaming_os::{GameDVROptimizer, MMCSSOptimizer};
use gameboost_core::reg::{read_dword, read_sz};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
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

#[test]
fn sys_gamedvr_is_supported_returns_true() {
    let optimizer = GameDVROptimizer;
    assert!(optimizer.is_supported(), "GameDVR optimizer should always be supported (HKCU)");
}

#[test]
fn sys_gamedvr_unelevated_roundtrip_hkcu_real_values() {
    // Test sys_gamedvr on real HKCU values - snapshot, round-trip, revert to exact snapshot
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameDVROptimizer;

    // Snapshot original values from both registry paths
    let path1 = r"System\GameConfigStore";
    let value1 = "GameDVR_Enabled";
    let path2 = r"SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR";
    let value2 = "AppCaptureEnabled";

    let original_1 = read_dword(HKEY_CURRENT_USER, path1, value1).expect("read path1 should not error");
    let original_2 = read_dword(HKEY_CURRENT_USER, path2, value2).expect("read path2 should not error");

    // Apply - should set both to 0
    let undo = optimizer.apply(&ctx).expect("apply should succeed on HKCU");

    // Verify values were set to 0
    let new_1 = read_dword(HKEY_CURRENT_USER, path1, value1).expect("read after apply should not error");
    let new_2 = read_dword(HKEY_CURRENT_USER, path2, value2).expect("read after apply should not error");

    assert_eq!(new_1, Some(0), "GameDVR_Enabled should be 0");
    assert_eq!(new_2, Some(0), "AppCaptureEnabled should be 0");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 2, "undo should have exactly 2 entries");

    // Revert - should restore exactly to original snapshot
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_1 = read_dword(HKEY_CURRENT_USER, path1, value1).expect("read after revert should not error");
    let restored_2 = read_dword(HKEY_CURRENT_USER, path2, value2).expect("read after revert should not error");

    assert_eq!(restored_1, original_1, "GameDVR_Enabled should be restored to original");
    assert_eq!(restored_2, original_2, "AppCaptureEnabled should be restored to original");
}

#[test]
fn sys_gamedvr_revert_with_null_undo_deletes_missing_values() {
    // Test that revert with null in undo deletes values that were missing before
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameDVROptimizer;

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null for one value (simulating it was absent before)
    let path1 = r"System\GameConfigStore";
    let value1 = "GameDVR_Enabled";
    let path2 = r"SOFTWARE\Microsoft\Windows\CurrentVersion\GameDVR";
    let value2 = "AppCaptureEnabled";

    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path1, value1): 0u32,
            format!("{}::{}", path2, value2): Value::Null
        }
    });

    // Revert with null should delete the second value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value with null was deleted
    let deleted = read_dword(HKEY_CURRENT_USER, path2, value2).expect("read should not error");
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_is_supported_returns_true() {
    let optimizer = MMCSSOptimizer;
    // MMCSS optimizer should always report as supported (HKLM apply will fail if not elevated)
    assert!(optimizer.is_supported());
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_elevated_roundtrip_sfio_priority_reg_sz() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer;

    // Read original values
    let path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";
    let gpu_priority_val = "GPU Priority";
    let priority_val = "Priority";
    let sfio_priority_val = "SFIO Priority";

    let original_gpu = read_dword(HKEY_LOCAL_MACHINE, path, gpu_priority_val).unwrap();
    let original_priority = read_dword(HKEY_LOCAL_MACHINE, path, priority_val).unwrap();
    let original_sfio = read_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val).unwrap();

    // Apply - should set GPU Priority=8, Priority=6, SFIO Priority="High"
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify values were set
    let new_gpu = read_dword(HKEY_LOCAL_MACHINE, path, gpu_priority_val).unwrap();
    let new_priority = read_dword(HKEY_LOCAL_MACHINE, path, priority_val).unwrap();
    let new_sfio = read_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val).unwrap();

    assert_eq!(new_gpu, Some(8), "GPU Priority should be 8");
    assert_eq!(new_priority, Some(6), "Priority should be 6");
    assert_eq!(new_sfio, Some("High".to_string()), "SFIO Priority should be 'High'");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 3, "undo should have exactly 3 entries");

    // Revert - should restore exactly to original
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_gpu = read_dword(HKEY_LOCAL_MACHINE, path, gpu_priority_val).unwrap();
    let restored_priority = read_dword(HKEY_LOCAL_MACHINE, path, priority_val).unwrap();
    let restored_sfio = read_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val).unwrap();

    assert_eq!(restored_gpu, original_gpu, "GPU Priority should be restored");
    assert_eq!(restored_priority, original_priority, "Priority should be restored");
    assert_eq!(restored_sfio, original_sfio, "SFIO Priority should be restored");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_revert_with_null_undo_restores_deletion() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer;

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    let path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";
    let gpu_priority_val = "GPU Priority";
    let priority_val = "Priority";
    let sfio_priority_val = "SFIO Priority";

    // Craft undo blob with null for one value (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path, gpu_priority_val): 8u32,
            format!("{}::{}", path, priority_val): 6u32,
            format!("{}::{}", path, sfio_priority_val): Value::Null
        }
    });

    // Revert with null should delete the SFIO Priority value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value with null was deleted
    let deleted = read_sz(HKEY_LOCAL_MACHINE, path, sfio_priority_val).unwrap();
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
fn sys_mmcss_unelevated_apply_errors_with_elevat() {
    // Unelevated apply to HKLM should error with "elevat" in message, not panic
    if is_elevated() {
        // Skip this test if running elevated - we want to test unelevated behavior
        return;
    }

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer;

    let result = optimizer.apply(&ctx);
    assert!(result.is_err(), "Unelevated apply to HKLM should fail");
    let err = result.unwrap_err();
    // Use format!("{:#}") to get full error chain including causes
    let err_msg = format!("{:#}", err).to_lowercase();
    assert!(err_msg.contains("elevat"), "Error message should contain 'elevat', got: {}", err_msg);
}
