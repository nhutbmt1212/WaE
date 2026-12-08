use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::services::ServicesOptimizer;
use serde_json::json;
use std::collections::BTreeMap;
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_STOPPED, SC_MANAGER_ALL_ACCESS, SC_STATUS_PROCESS_INFO,
};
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

fn query_service_status(service_name: &str) -> Option<u32> {
    let scm = unsafe {
        OpenSCManagerW(None, None, SC_MANAGER_ALL_ACCESS)
    }.ok()?;

    let name_wide: Vec<u16> = service_name.encode_utf16().chain(Some(0)).collect();
    let service = unsafe {
        OpenServiceW(scm, windows::core::PCWSTR(name_wide.as_ptr()), SERVICE_QUERY_STATUS)
    }.ok()?;

    let mut status = windows::Win32::System::Services::SERVICE_STATUS_PROCESS::default();
    let mut bytes_needed = 0u32;
    let status_size = std::mem::size_of::<windows::Win32::System::Services::SERVICE_STATUS_PROCESS>();
    let result = unsafe {
        QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            Some(std::slice::from_raw_parts_mut(
                &mut status as *mut _ as *mut u8,
                status_size,
            )),
            &mut bytes_needed,
        )
    };

    let _ = unsafe { CloseServiceHandle(service) };
    let _ = unsafe { CloseServiceHandle(scm) };

    if result.is_ok() {
        Some(status.dwCurrentState.0)
    } else {
        None
    }
}

#[test]
fn services_optimizer_id() {
    let optimizer = ServicesOptimizer;
    assert_eq!(optimizer.id(), "sys_services");
}

#[test]
fn services_optimizer_is_supported() {
    let optimizer = ServicesOptimizer;
    assert!(optimizer.is_supported());
}

#[test]
fn services_empty_settings_returns_empty_entries() {
    let optimizer = ServicesOptimizer;
    let profile = make_test_profile();
    let settings = Settings::default();
    let ctx = make_apply_ctx(&profile, &settings);

    let undo = optimizer.apply(&ctx).expect("apply should succeed with empty services");
    assert_eq!(undo.get("entries").and_then(|v| v.as_array()).map(|a| a.len()), Some(0));
    assert!(undo.get("failed").is_none() || undo.get("failed").and_then(|v| v.as_array()).map(|a| a.is_empty()).unwrap_or(true));

    // Revert with empty entries should succeed
    optimizer.revert(&undo).expect("revert with empty entries should succeed");
}

#[test]
fn services_protected_name_is_skipped() {
    let optimizer = ServicesOptimizer;
    let profile = make_test_profile();
    let settings = Settings {
        stopped_services: vec!["services".to_string()],
        ..Settings::default()
    };
    // "services" is in the protected list (from services.exe)
    let ctx = make_apply_ctx(&profile, &settings);

    let undo = optimizer.apply(&ctx).expect("apply should succeed with protected service");
    // Protected service should be silently skipped - no entry, no error
    assert_eq!(undo.get("entries").and_then(|v| v.as_array()).map(|a| a.len()), Some(0));
    assert!(undo.get("failed").is_none() || undo.get("failed").and_then(|v| v.as_array()).map(|a| a.is_empty()).unwrap_or(true));

    optimizer.revert(&undo).expect("revert should succeed");
}

#[test]
fn services_nonexistent_service_returns_error_in_failed() {
    let optimizer = ServicesOptimizer;
    let profile = make_test_profile();
    let settings = Settings {
        stopped_services: vec!["GameBoostNoSvc".to_string()],
        ..Settings::default()
    };
    // Non-existent service
    let ctx = make_apply_ctx(&profile, &settings);

    let undo = optimizer.apply(&ctx).expect("apply should not panic for nonexistent service");
    // Should have an error in failed list
    let failed = undo.get("failed").and_then(|v| v.as_array()).expect("failed should be array");
    assert_eq!(failed.len(), 1);
    let error_msg = failed[0].as_str().expect("failed entry should be string");
    assert!(error_msg.contains("GameBoostNoSvc"), "Error should name the service: {}", error_msg);

    // No entries since service doesn't exist
    assert_eq!(undo.get("entries").and_then(|v| v.as_array()).map(|a| a.len()), Some(0));

    optimizer.revert(&undo).expect("revert should succeed");
}

#[test]
#[ignore = "requires elevation (SCM mutation)"]
fn services_sysmain_stop_start_roundtrip_elevated() {
    // This test requires elevation to mutate SCM
    assert!(is_elevated(), "Test must run elevated (run as administrator)");

    let optimizer = ServicesOptimizer;
    let profile = make_test_profile();
    let settings = Settings {
        stopped_services: vec!["SysMain".to_string()],
        ..Settings::default()
    };
    let ctx = make_apply_ctx(&profile, &settings);

    // Snapshot initial state
    let initial_state = query_service_status("SysMain").expect("Failed to query SysMain status");
    let was_running = initial_state == SERVICE_RUNNING.0;

    // Apply - should stop the service
    let undo = optimizer.apply(&ctx).expect("apply should succeed when elevated");

    // Panic guard: ensure revert is called even if asserts panic
    struct RevertGuard {
        optimizer: ServicesOptimizer,
        undo: serde_json::Value,
        defused: bool,
    }
    impl Drop for RevertGuard {
        fn drop(&mut self) {
            if !self.defused {
                let _ = self.optimizer.revert(&self.undo);
            }
        }
    }
    let mut guard = RevertGuard {
        optimizer,
        undo,
        defused: false,
    };

    // Verify undo structure
    let entries = guard.undo.get("entries").and_then(|v| v.as_array()).expect("entries should be array");
    if was_running {
        assert_eq!(entries.len(), 1, "Should have one entry for running service");
        let entry = &entries[0];
        assert_eq!(entry.get("service").and_then(|v| v.as_str()), Some("SysMain"));
        assert_eq!(entry.get("was_running").and_then(|v| v.as_bool()), Some(true));
    } else {
        assert_eq!(entries.len(), 0, "Should have no entries for non-running service");
    }

    // Verify service is now stopped
    let after_apply_state = query_service_status("SysMain").expect("Failed to query SysMain status after apply");
    if was_running {
        assert_eq!(after_apply_state, SERVICE_STOPPED.0, "Service should be stopped after apply");
    }

    // Revert - should start the service
    guard.optimizer.revert(&guard.undo).expect("revert should succeed");

    // Verify service is restored to original state
    let after_revert_state = query_service_status("SysMain").expect("Failed to query SysMain status after revert");
    if was_running {
        assert_eq!(after_revert_state, SERVICE_RUNNING.0, "Service should be running after revert");
    } else {
        assert_eq!(after_revert_state, SERVICE_STOPPED.0, "Service should remain stopped after revert");
    }

    // Defuse the guard since revert succeeded
    guard.defused = true;
}

#[test]
fn services_protected_names_case_insensitive() {
    // Verify protected names matching is case-insensitive
    use gameboost_core::optimizers::services::is_service_protected;
    assert!(is_service_protected("services"));
    assert!(is_service_protected("SERVICES"));
    assert!(is_service_protected("Services"));
    assert!(is_service_protected("services.exe"));
    assert!(is_service_protected("SERVICES.EXE"));

    // SysMain should not be protected
    assert!(!is_service_protected("SysMain"));
    assert!(!is_service_protected("sysmain"));
    assert!(!is_service_protected("SYMAIN.EXE"));
}

#[test]
fn services_revert_with_empty_entries_ok() {
    let optimizer = ServicesOptimizer;
    let undo = json!({ "entries": [] });
    optimizer.revert(&undo).expect("revert with empty entries should succeed");
}

#[test]
fn services_revert_with_missing_entries_ok() {
    let optimizer = ServicesOptimizer;
    let undo = json!({});
    optimizer.revert(&undo).expect("revert with missing entries should succeed");
}
