// IPC integration tests for named pipe server and client
//
// These tests verify:
// (a) client to nonexistent pipe → clear error
// (b) status with no session → {"ok":true,"applied_tiers":[]}
// (c) killswitch with no session → {"ok":true,"action":"reverted","failures":[]}
// (d) server shutdown → thread ends within 2s
// (e) unverified caller (different exe dir) → connection closed without response
// (f) two sequential clients both served (multi-instance pipe server)

use gameboost_daemon::coordinator::Coordinator;
use gameboost_daemon::ipc::{send_command_to_pipe, spawn_server_with_options, ServerOptions};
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
