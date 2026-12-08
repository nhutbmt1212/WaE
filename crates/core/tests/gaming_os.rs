use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::gaming_os::{GameDVROptimizer, MMCSSOptimizer, PowerThrottlingOptimizer, GameModeOptimizer, NotificationsOptimizer};
use gameboost_core::reg::{delete_value, read_dword, read_sz, write_dword};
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

/// Test-specific registry root for GameDVR tests (HKCU)
const GAMEDVR_TEST_ROOT: &str = r"Software\GameBoost\Tests\GameDVR";

/// Unique paths per test to avoid parallel interference
fn gamedvr_test_paths(test_name: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    // Leak the formatted strings to get 'static lifetime for the optimizer
    let path1 = Box::leak(format!(r"{}\{}\GameConfigStore", GAMEDVR_TEST_ROOT, test_name).into_boxed_str());
    let value1: &'static str = "GameDVR_Enabled";
    let path2 = Box::leak(format!(r"{}\{}\GameDVR", GAMEDVR_TEST_ROOT, test_name).into_boxed_str());
    let value2: &'static str = "AppCaptureEnabled";
    (path1, value1, path2, value2)
}

/// Test-specific registry root for MMCSS tests (HKLM)
const MMCSS_TEST_ROOT: &str = r"Software\GameBoost\Tests\MMCSS";

fn mmcss_test_path(test_name: &str) -> &'static str {
    Box::leak(format!(r"{}\{}\Games", MMCSS_TEST_ROOT, test_name).into_boxed_str())
}

/// Test-specific registry root for Power Throttling tests (HKLM)
const POWER_THROTTLING_TEST_ROOT: &str = r"Software\GameBoost\Tests\PowerThrottling";

fn power_throttling_test_path(test_name: &str) -> &'static str {
    Box::leak(format!(r"{}\{}\Power", POWER_THROTTLING_TEST_ROOT, test_name).into_boxed_str())
}

/// Test-specific registry root for Game Mode tests (HKCU)
const GAMEMODE_TEST_ROOT: &str = r"Software\GameBoost\Tests\GameMode";

fn gamemode_test_paths(test_name: &str) -> (&'static str, &'static str, &'static str) {
    let path = Box::leak(format!(r"{}\{}\GameBar", GAMEMODE_TEST_ROOT, test_name).into_boxed_str());
    let value_allow: &'static str = "AllowAutoGameMode";
    let value_auto: &'static str = "AutoGameModeEnabled";
    (path, value_allow, value_auto)
}

/// Test-specific registry root for Notifications tests (HKCU)
const NOTIFICATIONS_TEST_ROOT: &str = r"Software\GameBoost\Tests\Notifications";

fn notifications_test_path(test_name: &str) -> (&'static str, &'static str) {
    let path = Box::leak(format!(r"{}\{}\Settings", NOTIFICATIONS_TEST_ROOT, test_name).into_boxed_str());
    let value: &'static str = "NOC_GLOBAL_SETTING_TOASTS_ENABLED";
    (path, value)
}

/// Cleanup helper for GameDVR test paths
fn cleanup_gamedvr_paths(path1: &str, value1: &str, path2: &str, value2: &str) {
    let _ = delete_value(HKEY_CURRENT_USER, path1, value1);
    let _ = delete_value(HKEY_CURRENT_USER, path2, value2);
}

/// Cleanup helper for MMCSS test path
fn cleanup_mmcss_path(path: &str) {
    let _ = delete_value(HKEY_LOCAL_MACHINE, path, "GPU Priority");
    let _ = delete_value(HKEY_LOCAL_MACHINE, path, "Priority");
    let _ = delete_value(HKEY_LOCAL_MACHINE, path, "SFIO Priority");
}

/// Cleanup helper for Power Throttling test path
fn cleanup_power_throttling_path(path: &str) {
    let _ = delete_value(HKEY_LOCAL_MACHINE, path, "PowerThrottlingOff");
}

/// Cleanup helper for Game Mode test paths
fn cleanup_gamemode_paths(path: &str, value_allow: &str, value_auto: &str) {
    let _ = delete_value(HKEY_CURRENT_USER, path, value_allow);
    let _ = delete_value(HKEY_CURRENT_USER, path, value_auto);
}

/// Cleanup helper for Notifications test path
fn cleanup_notifications_path(path: &str, value: &str) {
    let _ = delete_value(HKEY_CURRENT_USER, path, value);
}

/// RAII guard for GameDVR test cleanup
struct GameDvrTestGuard {
    path1: String,
    value1: String,
    path2: String,
    value2: String,
}

impl GameDvrTestGuard {
    fn new(test_name: &str) -> Self {
        let (path1, value1, path2, value2) = gamedvr_test_paths(test_name);
        cleanup_gamedvr_paths(path1, value1, path2, value2);
        Self {
            path1: path1.to_string(),
            value1: value1.to_string(),
            path2: path2.to_string(),
            value2: value2.to_string(),
        }
    }
}

impl Drop for GameDvrTestGuard {
    fn drop(&mut self) {
        cleanup_gamedvr_paths(&self.path1, &self.value1, &self.path2, &self.value2);
    }
}

/// RAII guard for MMCSS test cleanup
struct MmcssTestGuard {
    path: String,
}

impl MmcssTestGuard {
    fn new(test_name: &str) -> Self {
        let path = mmcss_test_path(test_name);
        cleanup_mmcss_path(path);
        Self { path: path.to_string() }
    }
}

impl Drop for MmcssTestGuard {
    fn drop(&mut self) {
        cleanup_mmcss_path(&self.path);
    }
}

/// RAII guard for Power Throttling test cleanup
struct PowerThrottlingTestGuard {
    path: String,
}

impl PowerThrottlingTestGuard {
    fn new(test_name: &str) -> Self {
        let path = power_throttling_test_path(test_name);
        cleanup_power_throttling_path(path);
        Self { path: path.to_string() }
    }
}

impl Drop for PowerThrottlingTestGuard {
    fn drop(&mut self) {
        cleanup_power_throttling_path(&self.path);
    }
}

/// RAII guard for Game Mode test cleanup
struct GameModeTestGuard {
    path: String,
    value_allow: String,
    value_auto: String,
}

impl GameModeTestGuard {
    fn new(test_name: &str) -> Self {
        let (path, value_allow, value_auto) = gamemode_test_paths(test_name);
        cleanup_gamemode_paths(path, value_allow, value_auto);
        Self {
            path: path.to_string(),
            value_allow: value_allow.to_string(),
            value_auto: value_auto.to_string(),
        }
    }
}

impl Drop for GameModeTestGuard {
    fn drop(&mut self) {
        cleanup_gamemode_paths(&self.path, &self.value_allow, &self.value_auto);
    }
}

/// RAII guard for Notifications test cleanup
struct NotificationsTestGuard {
    path: String,
    value: String,
}

impl NotificationsTestGuard {
    fn new(test_name: &str) -> Self {
        let (path, value) = notifications_test_path(test_name);
        cleanup_notifications_path(path, value);
        Self {
            path: path.to_string(),
            value: value.to_string(),
        }
    }
}

impl Drop for NotificationsTestGuard {
    fn drop(&mut self) {
        cleanup_notifications_path(&self.path, &self.value);
    }
}

#[test]
fn sys_gamedvr_is_supported_returns_true() {
    let optimizer = GameDVROptimizer::new();
    assert!(optimizer.is_supported(), "GameDVR optimizer should always be supported (HKCU)");
}

#[test]
fn sys_gamedvr_unelevated_roundtrip_hkcu_real_values() {
    // Test sys_gamedvr on real HKCU values - snapshot, round-trip, revert to exact snapshot
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameDVROptimizer::new();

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
    // Uses unique test paths to avoid parallel interference
    let _guard = GameDvrTestGuard::new("null_undo");

    let (path1, value1, path2, value2) = gamedvr_test_paths("null_undo");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameDVROptimizer::with_paths(path1, value1, path2, value2);

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null for one value (simulating it was absent before)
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
fn sys_gamedvr_revert_restores_existing_value() {
    // Test that revert restores a pre-existing value
    let _guard = GameDvrTestGuard::new("restore_existing");

    let (path1, value1, path2, value2) = gamedvr_test_paths("restore_existing");

    // Pre-populate with existing values
    write_dword(HKEY_CURRENT_USER, path1, value1, 1).expect("pre-write should succeed");
    write_dword(HKEY_CURRENT_USER, path2, value2, 1).expect("pre-write should succeed");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameDVROptimizer::with_paths(path1, value1, path2, value2);

    // Apply - should overwrite with 0
    let undo = optimizer.apply(&ctx).expect("apply should succeed");

    // Verify undo blob captured the old values (1)
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    let key1 = format!("{}::{}", path1, value1);
    let key2 = format!("{}::{}", path2, value2);
    assert_eq!(values.get(&key1).and_then(|v| v.as_u64()), Some(1));
    assert_eq!(values.get(&key2).and_then(|v| v.as_u64()), Some(1));

    // Revert - should restore to 1
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_1 = read_dword(HKEY_CURRENT_USER, path1, value1).expect("read should succeed");
    let restored_2 = read_dword(HKEY_CURRENT_USER, path2, value2).expect("read should succeed");
    assert_eq!(restored_1, Some(1));
    assert_eq!(restored_2, Some(1));
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_is_supported_returns_true() {
    let optimizer = MMCSSOptimizer::new();
    // MMCSS optimizer should always report as supported (HKLM apply will fail if not elevated)
    assert!(optimizer.is_supported());
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_elevated_roundtrip_sfio_priority_reg_sz() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let _guard = MmcssTestGuard::new("elevated_roundtrip");

    let path = mmcss_test_path("elevated_roundtrip");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer::with_path(path);

    // Read original values
    let original_gpu = read_dword(HKEY_LOCAL_MACHINE, path, "GPU Priority").unwrap();
    let original_priority = read_dword(HKEY_LOCAL_MACHINE, path, "Priority").unwrap();
    let original_sfio = read_sz(HKEY_LOCAL_MACHINE, path, "SFIO Priority").unwrap();

    // Apply - should set GPU Priority=8, Priority=6, SFIO Priority="High"
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify values were set
    let new_gpu = read_dword(HKEY_LOCAL_MACHINE, path, "GPU Priority").unwrap();
    let new_priority = read_dword(HKEY_LOCAL_MACHINE, path, "Priority").unwrap();
    let new_sfio = read_sz(HKEY_LOCAL_MACHINE, path, "SFIO Priority").unwrap();

    assert_eq!(new_gpu, Some(8), "GPU Priority should be 8");
    assert_eq!(new_priority, Some(6), "Priority should be 6");
    assert_eq!(new_sfio, Some("High".to_string()), "SFIO Priority should be 'High'");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 3, "undo should have exactly 3 entries");

    // Revert - should restore exactly to original
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_gpu = read_dword(HKEY_LOCAL_MACHINE, path, "GPU Priority").unwrap();
    let restored_priority = read_dword(HKEY_LOCAL_MACHINE, path, "Priority").unwrap();
    let restored_sfio = read_sz(HKEY_LOCAL_MACHINE, path, "SFIO Priority").unwrap();

    assert_eq!(restored_gpu, original_gpu, "GPU Priority should be restored");
    assert_eq!(restored_priority, original_priority, "Priority should be restored");
    assert_eq!(restored_sfio, original_sfio, "SFIO Priority should be restored");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_mmcss_revert_with_null_undo_restores_deletion() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let _guard = MmcssTestGuard::new("null_undo");

    let path = mmcss_test_path("null_undo");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer::with_path(path);

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null for one value (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path, "GPU Priority"): 8u32,
            format!("{}::{}", path, "Priority"): 6u32,
            format!("{}::{}", path, "SFIO Priority"): Value::Null
        }
    });

    // Revert with null should delete the SFIO Priority value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value with null was deleted
    let deleted = read_sz(HKEY_LOCAL_MACHINE, path, "SFIO Priority").unwrap();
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

    let _guard = MmcssTestGuard::new("unelevated_error");

    let path = mmcss_test_path("unelevated_error");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = MMCSSOptimizer::with_path(path);

    let result = optimizer.apply(&ctx);
    assert!(result.is_err(), "Unelevated apply to HKLM should fail");
    let err = result.unwrap_err();
    // Use format!("{:#}") to get full error chain including causes
    let err_msg = format!("{:#}", err).to_lowercase();
    assert!(err_msg.contains("elevat"), "Error message should contain 'elevat', got: {}", err_msg);
}

// ========================================================================
// sys_power_throttling tests (HKLM - elevation required)
// ========================================================================

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_power_throttling_is_supported_returns_true() {
    let optimizer = PowerThrottlingOptimizer::new();
    assert!(optimizer.is_supported(), "Power Throttling optimizer should always be supported (HKLM)");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_power_throttling_elevated_roundtrip() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let _guard = PowerThrottlingTestGuard::new("elevated_roundtrip");

    let path = power_throttling_test_path("elevated_roundtrip");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = PowerThrottlingOptimizer::with_path(path);

    // Read original value
    let original = read_dword(HKEY_LOCAL_MACHINE, path, "PowerThrottlingOff").unwrap();

    // Apply - should set PowerThrottlingOff = 1
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify value was set to 1
    let new = read_dword(HKEY_LOCAL_MACHINE, path, "PowerThrottlingOff").unwrap();
    assert_eq!(new, Some(1), "PowerThrottlingOff should be 1");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 1, "undo should have exactly 1 entry");

    // Revert - should restore exactly to original
    optimizer.revert(&undo).expect("revert should succeed");

    let restored = read_dword(HKEY_LOCAL_MACHINE, path, "PowerThrottlingOff").unwrap();
    assert_eq!(restored, original, "PowerThrottlingOff should be restored to original");
}

#[test]
#[ignore = "requires elevation (HKLM mutation)"]
fn sys_power_throttling_revert_with_null_undo_restores_deletion() {
    // This test requires elevation to mutate HKLM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let _guard = PowerThrottlingTestGuard::new("null_undo");

    let path = power_throttling_test_path("null_undo");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = PowerThrottlingOptimizer::with_path(path);

    // First apply to ensure value exists
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path, "PowerThrottlingOff"): Value::Null
        }
    });

    // Revert with null should delete the value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value was deleted
    let deleted = read_dword(HKEY_LOCAL_MACHINE, path, "PowerThrottlingOff").unwrap();
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
fn sys_power_throttling_unelevated_apply_errors_with_elevat() {
    // Unelevated apply to HKLM should error with "elevat" in message, not panic
    if is_elevated() {
        // Skip this test if running elevated - we want to test unelevated behavior
        return;
    }

    let _guard = PowerThrottlingTestGuard::new("unelevated_error");

    let path = power_throttling_test_path("unelevated_error");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = PowerThrottlingOptimizer::with_path(path);

    let result = optimizer.apply(&ctx);
    assert!(result.is_err(), "Unelevated apply to HKLM should fail");
    let err = result.unwrap_err();
    let err_msg = format!("{:#}", err).to_lowercase();
    assert!(err_msg.contains("elevat"), "Error message should contain 'elevat', got: {}", err_msg);
}

// ========================================================================
// sys_gamemode tests (HKCU - unelevated)
// ========================================================================

#[test]
fn sys_gamemode_is_supported_returns_true() {
    let optimizer = GameModeOptimizer::new();
    assert!(optimizer.is_supported(), "Game Mode optimizer should always be supported (HKCU)");
}

#[test]
fn sys_gamemode_unelevated_roundtrip_hkcu_real_values() {
    // Test sys_gamemode on real HKCU values - snapshot, round-trip, revert to exact snapshot
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameModeOptimizer::new();

    // Snapshot original values from both registry paths
    let path = r"Software\Microsoft\GameBar";
    let value_allow = "AllowAutoGameMode";
    let value_auto = "AutoGameModeEnabled";

    let original_allow = read_dword(HKEY_CURRENT_USER, path, value_allow).expect("read allow should not error");
    let original_auto = read_dword(HKEY_CURRENT_USER, path, value_auto).expect("read auto should not error");

    // Apply - should set both to 1
    let undo = optimizer.apply(&ctx).expect("apply should succeed on HKCU");

    // Verify values were set to 1
    let new_allow = read_dword(HKEY_CURRENT_USER, path, value_allow).expect("read after apply should not error");
    let new_auto = read_dword(HKEY_CURRENT_USER, path, value_auto).expect("read after apply should not error");

    assert_eq!(new_allow, Some(1), "AllowAutoGameMode should be 1");
    assert_eq!(new_auto, Some(1), "AutoGameModeEnabled should be 1");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 2, "undo should have exactly 2 entries");

    // Revert - should restore exactly to original snapshot
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_allow = read_dword(HKEY_CURRENT_USER, path, value_allow).expect("read after revert should not error");
    let restored_auto = read_dword(HKEY_CURRENT_USER, path, value_auto).expect("read after revert should not error");

    assert_eq!(restored_allow, original_allow, "AllowAutoGameMode should be restored to original");
    assert_eq!(restored_auto, original_auto, "AutoGameModeEnabled should be restored to original");
}

#[test]
fn sys_gamemode_revert_with_null_undo_deletes_missing_values() {
    // Test that revert with null in undo deletes values that were missing before
    // Uses unique test paths to avoid parallel interference
    let _guard = GameModeTestGuard::new("null_undo");

    let (path, value_allow, value_auto) = gamemode_test_paths("null_undo");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameModeOptimizer::with_paths(path, value_allow, value_auto);

    // First apply to ensure values exist
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null for one value (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path, value_allow): 1u32,
            format!("{}::{}", path, value_auto): Value::Null
        }
    });

    // Revert with null should delete the second value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value with null was deleted
    let deleted = read_dword(HKEY_CURRENT_USER, path, value_auto).expect("read should not error");
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
fn sys_gamemode_revert_restores_existing_value() {
    // Test that revert restores a pre-existing value
    let _guard = GameModeTestGuard::new("restore_existing");

    let (path, value_allow, value_auto) = gamemode_test_paths("restore_existing");

    // Pre-populate with existing values
    write_dword(HKEY_CURRENT_USER, path, value_allow, 0).expect("pre-write allow should succeed");
    write_dword(HKEY_CURRENT_USER, path, value_auto, 0).expect("pre-write auto should succeed");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = GameModeOptimizer::with_paths(path, value_allow, value_auto);

    // Apply - should overwrite with 1
    let undo = optimizer.apply(&ctx).expect("apply should succeed");

    // Verify undo blob captured the old values (0)
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    let key_allow = format!("{}::{}", path, value_allow);
    let key_auto = format!("{}::{}", path, value_auto);
    assert_eq!(values.get(&key_allow).and_then(|v| v.as_u64()), Some(0));
    assert_eq!(values.get(&key_auto).and_then(|v| v.as_u64()), Some(0));

    // Revert - should restore to 0
    optimizer.revert(&undo).expect("revert should succeed");

    let restored_allow = read_dword(HKEY_CURRENT_USER, path, value_allow).expect("read should succeed");
    let restored_auto = read_dword(HKEY_CURRENT_USER, path, value_auto).expect("read should succeed");
    assert_eq!(restored_allow, Some(0));
    assert_eq!(restored_auto, Some(0));
}

// ========================================================================
// sys_notifications tests (HKCU - unelevated)
// ========================================================================

#[test]
fn sys_notifications_is_supported_returns_true() {
    let optimizer = NotificationsOptimizer::new();
    assert!(optimizer.is_supported(), "Notifications optimizer should always be supported (HKCU)");
}

#[test]
fn sys_notifications_unelevated_roundtrip_hkcu_real_values() {
    // Test sys_notifications on real HKCU values - snapshot, round-trip, revert to exact snapshot
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = NotificationsOptimizer::new();

    // Snapshot original value
    let path = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings";
    let value = "NOC_GLOBAL_SETTING_TOASTS_ENABLED";

    let original = read_dword(HKEY_CURRENT_USER, path, value).expect("read should not error");

    // Apply - should set to 0
    let undo = optimizer.apply(&ctx).expect("apply should succeed on HKCU");

    // Verify value was set to 0
    let new = read_dword(HKEY_CURRENT_USER, path, value).expect("read after apply should not error");
    assert_eq!(new, Some(0), "NOC_GLOBAL_SETTING_TOASTS_ENABLED should be 0");

    // Verify undo blob structure
    assert!(undo.get("values").is_some(), "undo should have values map");
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    assert_eq!(values.len(), 1, "undo should have exactly 1 entry");

    // Revert - should restore exactly to original snapshot
    optimizer.revert(&undo).expect("revert should succeed");

    let restored = read_dword(HKEY_CURRENT_USER, path, value).expect("read after revert should not error");
    assert_eq!(restored, original, "NOC_GLOBAL_SETTING_TOASTS_ENABLED should be restored to original");
}

#[test]
fn sys_notifications_revert_with_null_undo_deletes_missing_value() {
    // Test that revert with null in undo deletes value that was missing before
    let _guard = NotificationsTestGuard::new("null_undo");

    let (path, value) = notifications_test_path("null_undo");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = NotificationsOptimizer::with_path(path, value);

    // First apply to ensure value exists
    let _ = optimizer.apply(&ctx).expect("first apply should succeed");

    // Craft undo blob with null (simulating it was absent before)
    let undo_with_null = json!({
        "values": {
            format!("{}::{}", path, value): Value::Null
        }
    });

    // Revert with null should delete the value
    optimizer.revert(&undo_with_null).expect("revert with null should succeed");

    // Verify the value was deleted
    let deleted = read_dword(HKEY_CURRENT_USER, path, value).expect("read should not error");
    assert_eq!(deleted, None, "Value with null in undo should be deleted");

    // Re-apply to restore for other tests
    optimizer.apply(&ctx).expect("re-apply should succeed");
}

#[test]
fn sys_notifications_revert_restores_existing_value() {
    // Test that revert restores a pre-existing value
    let _guard = NotificationsTestGuard::new("restore_existing");

    let (path, value) = notifications_test_path("restore_existing");

    // Pre-populate with existing value (1 = toasts enabled)
    write_dword(HKEY_CURRENT_USER, path, value, 1).expect("pre-write should succeed");

    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);
    let optimizer = NotificationsOptimizer::with_path(path, value);

    // Apply - should overwrite with 0
    let undo = optimizer.apply(&ctx).expect("apply should succeed");

    // Verify undo blob captured the old value (1)
    let values = undo.get("values").and_then(|v| v.as_object()).expect("values should be object");
    let key = format!("{}::{}", path, value);
    assert_eq!(values.get(&key).and_then(|v| v.as_u64()), Some(1));

    // Revert - should restore to 1
    optimizer.revert(&undo).expect("revert should succeed");

    let restored = read_dword(HKEY_CURRENT_USER, path, value).expect("read should succeed");
    assert_eq!(restored, Some(1));
}

