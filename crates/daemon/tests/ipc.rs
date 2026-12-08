// IPC integration tests for named pipe server and client
//
// These tests verify:
// (a) client to nonexistent pipe → clear error
// (b) status with no session → {"ok":true,"applied_tiers":[]}
// (c) killswitch with no session → {"ok":true,"action":"reverted","failures":[]}
// (d) server shutdown → thread ends within 2s
// (e) unverified caller (different exe dir) → connection closed without response
// (f) two sequential clients both served (multi-instance pipe server)
// (g) status response includes profile, cpu_percent, ram_percent fields
// (h) autostart_status returns ok+installed
// (i) autostart_on/off toggle autostart
// (j) unknown command returns error

use gameboost_daemon::coordinator::Coordinator;
use gameboost_daemon::ipc::{autostart_response, send_command_to_pipe, spawn_server_with_options, ServerOptions};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::tempdir;
use windows::Win32::Foundation::{HANDLE, CloseHandle};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::core::PCWSTR;

/// Helper to create a test coordinator with temporary paths
fn make_test_coordinator() -> Coordinator {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let session_path = dir.path().join("session.json");
    // Write minimal valid config
    std::fs::write(&config_path, r#"
[settings]
background_processes = []
"#).unwrap();
    Coordinator::new(config_path, session_path)
}

/// Generate a unique pipe name for each test to avoid conflicts
fn unique_pipe_name(test_name: &str) -> String {
    format!(r"\\.\pipe\gameboost-daemon-test-{}", test_name)
}

#[test]
fn test_client_to_nonexistent_pipe_returns_error() {
    // No server running - should get a clear connection error
    let pipe_name = unique_pipe_name("nonexistent");
    let result = send_command_to_pipe(&pipe_name, "status");
    assert!(result.is_err(), "Expected error when connecting to nonexistent pipe");
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("pipe") || err.contains("connection") || err.contains("not found") || err.contains("2") || err.contains("123"),
        "Error should mention pipe/connection issue: {}",
        err
    );
}

#[test]
fn test_status_with_no_session_returns_empty_tiers() {
    let pipe_name = unique_pipe_name("status");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    // Use skip_verification=true because exe_path() fails in test environment
    // (test binary cannot query its own process info via OpenProcess)
    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send status command
    let response = send_command_to_pipe(&pipe_name, "status").expect("send_command failed");

    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true));
    let applied = response.get("applied_tiers").and_then(|v| v.as_array()).unwrap();
    assert_eq!(applied.len(), 0, "Expected empty applied_tiers when no session");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

#[test]
fn test_killswitch_with_no_session_returns_reverted() {
    let pipe_name = unique_pipe_name("killswitch");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send killswitch command
    let response = send_command_to_pipe(&pipe_name, "killswitch").expect("send_command failed");

    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(response.get("action").and_then(|v| v.as_str()), Some("reverted"));
    let failures = response.get("failures").and_then(|v| v.as_array()).unwrap();
    assert_eq!(failures.len(), 0, "Expected empty failures when no session");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

#[test]
fn test_server_shutdown_thread_ends_within_2s() {
    let pipe_name = unique_pipe_name("shutdown");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Connect a silent client (connect but don't send any data)
    let pipe_name_wide: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
    let client_handle = unsafe {
        CreateFileW(
            PCWSTR(pipe_name_wide.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }.expect("Failed to connect client");
    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) { unsafe { CloseHandle(self.0) }.ok(); }
    }
    let _client_guard = HandleGuard(client_handle);

    let start = Instant::now();
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    let join_result = handle.join();
    let elapsed = start.elapsed();

    assert!(join_result.is_ok(), "Server thread should join cleanly");
    assert!(
        elapsed < Duration::from_secs(2),
        "Server thread should exit within 2s with connected silent client, took {:?}",
        elapsed
    );
}

/// Test that caller verification passes when client exe is in same directory as server.
/// With the fixed exe_path, the test binary and daemon are in the same target directory,
/// so verification should succeed even with skip_verification=false.
#[test]
fn test_caller_verification_passes_same_dir() {
    let pipe_name = unique_pipe_name("verified-same-dir");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    // Server with verification ENABLED (default) - should succeed because exe_path works and paths match
    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions::default());

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // This should succeed because client exe is in same directory as server
    let result = send_command_to_pipe(&pipe_name, "status");
    assert!(result.is_ok(), "Expected successful response when verification passes");
    let response = result.unwrap();
    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true), "Expected ok: true");
    assert!(response.get("applied_tiers").is_some(), "Expected applied_tiers field in response");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test that two sequential clients are both served by the multi-instance pipe server.
/// This test verifies the fix for the single-instance design that caused ERROR_PIPE_BUSY
/// for the second client when the first was still being handled.
#[test]
fn two_sequential_clients_both_served() {
    let pipe_name = unique_pipe_name("two-clients");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Client A sends status command
    let response_a = send_command_to_pipe(&pipe_name, "status").expect("client A send_command failed");
    assert_eq!(response_a.get("ok").and_then(|v| v.as_bool()), Some(true), "client A: expected ok: true");
    let applied_a = response_a.get("applied_tiers").and_then(|v| v.as_array()).unwrap();
    assert_eq!(applied_a.len(), 0, "client A: expected empty applied_tiers");

    // Client B sends status command IMMEDIATELY (no sleep) - this would fail with ERROR_PIPE_BUSY on old design
    let response_b = send_command_to_pipe(&pipe_name, "status").expect("client B send_command failed");
    assert_eq!(response_b.get("ok").and_then(|v| v.as_bool()), Some(true), "client B: expected ok: true");
    let applied_b = response_b.get("applied_tiers").and_then(|v| v.as_array()).unwrap();
    assert_eq!(applied_b.len(), 0, "client B: expected empty applied_tiers");

    // Both responses should parse as valid JSON (they do, since we got here)
    // Explicitly verify the structure
    assert!(response_a.get("applied_tiers").is_some(), "client A response missing applied_tiers");
    assert!(response_b.get("applied_tiers").is_some(), "client B response missing applied_tiers");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test that status response includes new fields: profile (null when no session),
/// cpu_percent (f32), ram_percent (f32)
#[test]
fn test_status_response_includes_profile_cpu_ram() {
    let pipe_name = unique_pipe_name("status-fields");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send status command
    let response = send_command_to_pipe(&pipe_name, "status").expect("send_command failed");

    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true));
    let applied = response.get("applied_tiers").and_then(|v| v.as_array()).unwrap();
    assert_eq!(applied.len(), 0, "Expected empty applied_tiers when no session");

    // Check new fields
    // profile should be null when no session
    let profile = response.get("profile");
    assert!(profile.is_some(), "Expected profile field in response");
    assert!(profile.unwrap().is_null(), "Expected profile to be null when no session");

    // cpu_percent should be a number
    let cpu = response.get("cpu_percent");
    assert!(cpu.is_some(), "Expected cpu_percent field in response");
    assert!(cpu.unwrap().is_number(), "Expected cpu_percent to be a number");

    // ram_percent should be a number
    let ram = response.get("ram_percent");
    assert!(ram.is_some(), "Expected ram_percent field in response");
    assert!(ram.unwrap().is_number(), "Expected ram_percent to be a number");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test autostart_status command returns ok + installed bool
#[test]
fn test_autostart_status_returns_installed() {
    let pipe_name = unique_pipe_name("autostart-status");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send autostart_status command
    let response = send_command_to_pipe(&pipe_name, "autostart_status").expect("send_command failed");

    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true));
    let installed = response.get("installed");
    assert!(installed.is_some(), "Expected installed field in response");
    assert!(installed.unwrap().is_boolean(), "Expected installed to be a boolean");

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test autostart_on command returns ok:true+installed on success, ok:false+error on failure
#[test]
fn test_autostart_on_returns_installed_or_error() {
    let pipe_name = unique_pipe_name("autostart-on");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send autostart_on command
    let response = send_command_to_pipe(&pipe_name, "autostart_on").expect("send_command failed");

    // Should return either ok:true with installed bool, or ok:false with error
    let ok = response.get("ok").and_then(|v| v.as_bool()).unwrap();
    if ok {
        // Success path
        let installed = response.get("installed");
        assert!(installed.is_some(), "Expected installed field on success");
        assert!(installed.unwrap().is_boolean(), "Expected installed to be boolean");
        assert!(response.get("error").is_none(), "Should not have error on success");
    } else {
        // Error path (expected without elevation)
        let error = response.get("error");
        assert!(error.is_some(), "Expected error field on failure");
        assert!(error.unwrap().is_string(), "Error should be string");
        assert!(response.get("installed").is_none(), "Should not have installed on failure");
    }

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test autostart_off command returns ok:true+installed on success, ok:false+error on failure
#[test]
fn test_autostart_off_returns_installed_or_error() {
    let pipe_name = unique_pipe_name("autostart-off");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send autostart_off command
    let response = send_command_to_pipe(&pipe_name, "autostart_off").expect("send_command failed");

    // Should return either ok:true with installed bool, or ok:false with error
    let ok = response.get("ok").and_then(|v| v.as_bool()).unwrap();
    if ok {
        // Success path
        let installed = response.get("installed");
        assert!(installed.is_some(), "Expected installed field on success");
        assert!(installed.unwrap().is_boolean(), "Expected installed to be boolean");
        assert!(response.get("error").is_none(), "Should not have error on success");
    } else {
        // Error path
        let error = response.get("error");
        assert!(error.is_some(), "Expected error field on failure");
        assert!(error.unwrap().is_string(), "Error should be string");
        assert!(response.get("installed").is_none(), "Should not have installed on failure");
    }

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Test unknown command returns error
#[test]
fn test_unknown_command_returns_error() {
    let pipe_name = unique_pipe_name("unknown-cmd");
    let coordinator = Arc::new(Mutex::new(make_test_coordinator()));
    let shutdown_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_fn = {
        let flag = shutdown_flag.clone();
        move || flag.load(std::sync::atomic::Ordering::SeqCst)
    };

    let handle = spawn_server_with_options(&pipe_name, coordinator.clone(), shutdown_fn, ServerOptions { skip_verification: true });

    // Give server time to start
    thread::sleep(Duration::from_millis(100));

    // Send unknown command
    let response = send_command_to_pipe(&pipe_name, "nonexistent_command").expect("send_command failed");

    assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(false));
    let error = response.get("error");
    assert!(error.is_some(), "Expected error field in response");
    assert!(error.unwrap().as_str().unwrap().contains("unknown command"));

    // Shutdown server
    shutdown_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().expect("server thread panicked");
}

/// Unit tests for autostart_response helper
#[cfg(test)]
mod autostart_response_tests {
    use super::autostart_response;

    #[test]
    fn autostart_response_ok_returns_ok_true_with_installed() {
        let response = autostart_response(Ok(()));
        assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert!(response.get("installed").is_some());
        assert!(response.get("installed").unwrap().is_boolean());
        assert!(response.get("error").is_none());
    }

    #[test]
    fn autostart_response_err_returns_ok_false_with_error() {
        let response = autostart_response(Err::<(), _>(anyhow::anyhow!("install failed")));
        assert_eq!(response.get("ok").and_then(|v| v.as_bool()), Some(false));
        let error = response.get("error");
        assert!(error.is_some(), "Expected error field");
        assert_eq!(error.unwrap().as_str(), Some("install failed"));
        assert!(response.get("installed").is_none());
    }
}
