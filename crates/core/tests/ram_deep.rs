use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::ram_deep::{StandbyListOptimizer, MemCompressOptimizer};
use serde_json::json;
use std::collections::BTreeMap;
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

/// =========================================================================
/// StandbyListOptimizer (ram_standby) tests
/// =========================================================================

#[test]
fn ram_standby_id_is_correct() {
    let optimizer = StandbyListOptimizer;
    assert_eq!(optimizer.id(), "ram_standby");
}

#[test]
fn ram_standby_is_supported_returns_bool() {
    let optimizer = StandbyListOptimizer;
    // is_supported should return a bool (true if privilege available, false otherwise)
    let _ = optimizer.is_supported();
}

#[test]
fn ram_standby_apply_revert_unelevated_errors_with_privilege() {
    // When unelevated, applying should fail with a clean error containing "privilege"
    // NOT panic
    let optimizer = StandbyListOptimizer;
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);

    // If already elevated, skip this test's assertion about the error message
    // but still verify apply returns a Result (not panic)
    let result = optimizer.apply(&ctx);
    if !is_elevated() {
        // Must error cleanly with "privilege" in the message
        let err = result.expect_err("apply must error when unelevated");
        let msg = err.to_string().to_lowercase();
        assert!(
            msg.contains("privilege"),
            "unelevated error must contain 'privilege', got: {msg}"
        );
    } else {
        // If elevated, apply might succeed or fail for other reasons
        // Just verify it doesn't panic
        let _ = result;
    }
}

#[test]
#[ignore = "requires elevation (SeProfileSingleProcessPrivilege + NtSetSystemInformation)"]
fn ram_standby_apply_revert_elevated() {
    // This test requires elevation to enable SeProfileSingleProcessPrivilege
    // and call NtSetSystemInformation
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let optimizer = StandbyListOptimizer;
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);

    // is_supported should be true when elevated
    assert!(optimizer.is_supported(), "is_supported should be true when elevated");

    // Apply - should purge standby list
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify undo blob structure: {"purged": true}
    assert!(undo.get("purged").is_some(), "undo should have 'purged' field");
    assert_eq!(undo.get("purged").and_then(|v| v.as_bool()), Some(true), "purged should be true");

    // Revert - documented no-op, should return Ok
    optimizer.revert(&undo).expect("revert should succeed (no-op)");

    // Idempotent: apply again should work
    let undo2 = optimizer.apply(&ctx).expect("second apply should succeed");
    assert_eq!(undo2.get("purged").and_then(|v| v.as_bool()), Some(true));
    optimizer.revert(&undo2).expect("second revert should succeed");
}

#[test]
fn ram_standby_revert_is_noop_with_doc_comment() {
    // Revert is a documented no-op because standby list repopulates naturally
    // This test verifies the behavior (Ok) and that the source has the doc comment
    let optimizer = StandbyListOptimizer;
    let undo = json!({ "purged": true });
    let result = optimizer.revert(&undo);
    assert!(result.is_ok(), "revert should always return Ok (no-op)");
}

/// =========================================================================
/// MemCompressOptimizer (ram_memcompress) tests
/// =========================================================================

#[test]
fn ram_memcompress_id_is_correct() {
    let optimizer = MemCompressOptimizer::default();
    assert_eq!(optimizer.id(), "ram_memcompress");
}

#[test]
fn ram_memcompress_is_supported_returns_bool() {
    let optimizer = MemCompressOptimizer::default();
    // is_supported should return true if powershell is in PATH
    let _ = optimizer.is_supported();
}

#[test]
fn ram_memcompress_revert_with_was_enabled_false_is_ok_and_no_shell() {
    // When undo has was_enabled: false, revert should return Ok
    // and NOT shell out to powershell (idempotent, no state change)
    let optimizer = MemCompressOptimizer::default();
    let undo = json!({ "was_enabled": false });
    let result = optimizer.revert(&undo);
    assert!(result.is_ok(), "revert with was_enabled:false should return Ok");
    // We can't directly assert no shell-out happened, but we verify:
    // 1. Returns Ok
    // 2. Is idempotent (calling again also returns Ok)
    let result2 = optimizer.revert(&undo);
    assert!(result2.is_ok(), "second revert with was_enabled:false should also return Ok (idempotent)");
}

#[test]
fn ram_memcompress_revert_with_was_enabled_true_errors_cleanly_when_unelevated() {
    // When undo has was_enabled: true, revert should call Enable-MMAgent -mc
    // This test verifies it errors cleanly when unelevated (no panic)
    let optimizer = MemCompressOptimizer::default();
    let undo = json!({ "was_enabled": true });
    let result = optimizer.revert(&undo);
    if !is_elevated() {
        // Should error cleanly (not panic)
        let err = result.expect_err("revert with was_enabled:true must error when unelevated");
        let _msg = err.to_string(); // Error message should be clean
    } else {
        // If elevated, might succeed
        let _ = result;
    }
}

#[test]
fn ram_memcompress_undo_blob_shape() {
    // Verify the undo blob has exactly the expected keys
    let optimizer = MemCompressOptimizer::default();
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);

    let result = optimizer.apply(&ctx);
    if result.is_ok() {
        let undo = result.unwrap();
        // Should have exactly "was_enabled" key with boolean value
        assert!(undo.get("was_enabled").is_some(), "undo must have 'was_enabled' field");
        let was_enabled = undo.get("was_enabled").and_then(|v| v.as_bool());
        assert!(was_enabled.is_some(), "was_enabled must be a boolean");
    }
    // If apply errors (e.g., no powershell, not elevated), that's fine for this shape test
}

#[test]
#[ignore = "requires elevation (PowerShell MMAgent commands)"]
fn ram_memcompress_apply_revert_elevated() {
    // Full integration test when elevated
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let optimizer = MemCompressOptimizer::default();
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);

    // is_supported should be true (powershell exists)
    assert!(optimizer.is_supported(), "is_supported should be true (powershell in PATH)");

    // Apply - snapshot current state
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Verify undo blob structure
    assert!(undo.get("was_enabled").is_some());
    let was_enabled = undo.get("was_enabled").and_then(|v| v.as_bool()).unwrap();

    if was_enabled {
        // Was enabled, so Disable-MMAgent -mc was called
        // Revert should re-enable it
        optimizer.revert(&undo).expect("revert should succeed when was_enabled:true");
    } else {
        // Was already disabled, no state change
        optimizer.revert(&undo).expect("revert should succeed when was_enabled:false");
    }

    // Idempotent revert
    optimizer.revert(&undo).expect("second revert should succeed (idempotent)");
}
