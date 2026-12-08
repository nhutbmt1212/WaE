// Named pipe IPC for GameBoost daemon
//
// Provides a JSON-lines based IPC over a Windows named pipe (byte-mode).
// Pipe name: \\.\pipe\gameboost-daemon
// Requests: {"cmd": "status" | "killswitch"}
// Responses: {"ok": true, "applied_tiers": [...]}
//            {"ok": true, "action": "reverted", "failures": [...]}
//            {"ok": false, "error": "..."}

use crate::coordinator::Coordinator;
use crate::autostart::{install, uninstall, is_installed};
use anyhow::{Context, Result};
use gameboost_core::process::exe_path;
use serde_json::Value;
use std::fs;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject};
use windows::core::{PCWSTR, PWSTR};

const PIPE_NAME: &str = r"\\.\pipe\gameboost-daemon";
const PIPE_BUFFER_SIZE: u32 = 4096;
const IPC_TIMEOUT_MS: u32 = 3000; // 3-second timeout for client operations

/// Wrapper to make HANDLE Send-safe for thread transfer.
/// Safety: HANDLE is a raw pointer wrapper (*mut c_void) which doesn't implement Send in windows-rs.
/// We wrap the raw pointer in a struct with a private field and manually implement Send.
/// We only transfer ownership to one worker thread, and the handle is closed exclusively by
/// that worker's PipeGuard drop. No other thread accesses it.
struct SendHandle {
    ptr: *mut std::ffi::c_void,
}
unsafe impl Send for SendHandle {}

impl SendHandle {
    fn new(handle: HANDLE) -> Self {
        Self { ptr: handle.0 }
    }
    fn into_handle(self) -> HANDLE {
        HANDLE(self.ptr)
    }
}

/// Options for configuring the IPC server (used primarily for testing)
#[derive(Default)]
pub struct ServerOptions {
    /// If true, skip caller verification (for negative testing only)
    pub skip_verification: bool,
}

/// Build a security descriptor with a DACL allowing only the current user.
/// Uses the current process token to get the user SID and builds an SDDL string:
/// "D:P(A;;GA;;;<user-sid>)" - Protected DACL, Allow Generic All for current user.
/// Returns the raw pointer which must be freed with LocalFree after pipe creation.
fn create_current_user_security_descriptor() -> *mut SECURITY_DESCRIPTOR {
    // Get current process token
    let mut token = HANDLE::default();
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
    }.expect("OpenProcessToken failed");

    // Get token user info (contains the user SID)
    let mut token_user_size = 0u32;
    unsafe {
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut token_user_size);
    }
    let mut token_user_bytes = vec![0u8; token_user_size as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(token_user_bytes.as_mut_ptr() as *mut _),
            token_user_size,
            &mut token_user_size,
        )
    }.expect("GetTokenInformation failed");

    // Extract SID from TOKEN_USER
    let token_user = unsafe { &*(token_user_bytes.as_ptr() as *const TOKEN_USER) };
    let user_sid = token_user.User.Sid;

    // Convert SID to string
    let mut sid_string_ptr = PWSTR::null();
    unsafe {
        let _ = ConvertSidToStringSidW(user_sid, &mut sid_string_ptr);
    }
    let sid_string = unsafe { sid_string_ptr.to_string() }.expect("SID string conversion failed");
    // Free the SID string
    unsafe {
        windows::Win32::Foundation::LocalFree(windows::Win32::Foundation::HLOCAL(sid_string_ptr.0 as *mut std::ffi::c_void));
    }

    // Build SDDL: D:P(A;;GA;;;<sid>) - Protected DACL, Allow Generic All for this SID
    let sddl = format!("D:P(A;;GA;;;{})", sid_string);
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();

    // Convert SDDL to security descriptor
    let mut sd_ptr = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_wide.as_ptr()),
            SDDL_REVISION_1,
            &mut sd_ptr,
            None,
        )
    }.expect("ConvertStringSecurityDescriptorToSecurityDescriptorW failed");

    // Return the pointer - caller must free with LocalFree after pipe creation
    sd_ptr.0 as *mut SECURITY_DESCRIPTOR
}

/// Spawns the named pipe IPC server thread.
///
/// The server accepts connections, verifies the caller (same user + exe in same directory as daemon),
/// processes JSON-lines requests, and sends responses.
///
/// # Arguments
/// * `coordinator` - Shared coordinator for status/killswitch operations
/// * `shutdown` - Function that returns true when the server should shut down
///
/// # Returns
/// JoinHandle for the server thread. The thread will exit within ~2s after shutdown() returns true.
pub fn spawn_server<F>(coordinator: Arc<Mutex<Coordinator>>, shutdown: F) -> thread::JoinHandle<()>
where
    F: Fn() -> bool + Send + Clone + 'static,
{
    spawn_server_with_options(PIPE_NAME, coordinator, shutdown, ServerOptions::default())
}

/// Internal function that accepts a custom pipe name and options (for testing)
pub fn spawn_server_with_options<F>(
    pipe_name: &str,
    coordinator: Arc<Mutex<Coordinator>>,
    shutdown: F,
    options: ServerOptions,
) -> thread::JoinHandle<()>
where
    F: Fn() -> bool + Send + Clone + 'static,
{
    let pipe_name = pipe_name.to_string();
    thread::spawn(move || {
        // Create security descriptor for current user once (freed at end of function)
        let sd_ptr = create_current_user_security_descriptor();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd_ptr as *mut _,
            bInheritHandle: false.into(),
        };

        // Convert pipe name to wide string
        let pipe_name_wide: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();

        // RAII guard for the security descriptor
        struct SdGuard(*mut SECURITY_DESCRIPTOR);
        impl Drop for SdGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        windows::Win32::Foundation::LocalFree(
                            windows::Win32::Foundation::HLOCAL(self.0 as *mut std::ffi::c_void)
                        );
                    }
                }
            }
        }
        let _sd_guard = SdGuard(sd_ptr);

        loop {
            // Check shutdown flag at start of each iteration
            if shutdown() {
                break;
            }

            // Create a fresh pipe instance for each client (unlimited instances)
            let pipe_handle = unsafe {
                CreateNamedPipeW(
                    PCWSTR(pipe_name_wide.as_ptr()),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    PIPE_BUFFER_SIZE,
                    PIPE_BUFFER_SIZE,
                    0, // default timeout
                    Some(&sa as *const SECURITY_ATTRIBUTES),
                )
            };

            // Check if pipe handle is valid
            if pipe_handle == windows::Win32::Foundation::INVALID_HANDLE_VALUE {
                let err = unsafe { GetLastError() };
                eprintln!("error: failed to create named pipe instance: {:?}", err);
                thread::sleep(Duration::from_millis(100));
                continue;
            }

            // Create a fresh event + OVERLAPPED for this instance
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            let event = match unsafe { CreateEventW(None, false, false, None) } {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: failed to create event for overlapped I/O: {}", e);
                    unsafe { CloseHandle(pipe_handle) }.ok();
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            if event.is_invalid() {
                eprintln!("error: created event is invalid");
                unsafe { CloseHandle(pipe_handle) }.ok();
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            overlapped.hEvent = event;

            // RAII guard for the event
            struct EventGuard(HANDLE);
            impl Drop for EventGuard {
                fn drop(&mut self) {
                    unsafe { CloseHandle(self.0) }.ok();
                }
            }
            let _event_guard = EventGuard(event);

            // Initiate overlapped connect
            let result = unsafe { ConnectNamedPipe(pipe_handle, Some(&mut overlapped)) };
            let mut connected = false;
            let mut connect_pending = false;

            match result {
                Ok(_) => {
                    // Connected immediately (rare)
                    connected = true;
                }
                Err(e) => {
                    let hresult = e.code().0 as u32;
                    let err_code = hresult & 0xFFFF;
                    if err_code == 997 {
                        // ERROR_IO_PENDING - async operation started
                        connect_pending = true;
                    } else if err_code == 535 {
                        // ERROR_PIPE_CONNECTED - client already connected before ConnectNamedPipe
                        connected = true;
                    } else if err_code == 231 {
                        // ERROR_PIPE_BUSY - shouldn't happen for fresh instance, but handle defensively
                        eprintln!("warning: ConnectNamedPipe returned ERROR_PIPE_BUSY on fresh instance");
                        unsafe { CloseHandle(pipe_handle) }.ok();
                        thread::sleep(Duration::from_millis(100));
                        continue;
                    } else {
                        eprintln!("error: ConnectNamedPipe failed: {}", e);
                        unsafe { CloseHandle(pipe_handle) }.ok();
                        thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                }
            }

            // Wait for connection if pending
            if connect_pending {
                loop {
                    if shutdown() {
                        unsafe { CloseHandle(pipe_handle) }.ok();
                        return;
                    }
                    let wait_result = unsafe { WaitForSingleObject(event, 100) };
                    match wait_result {
                        WAIT_OBJECT_0 => {
                            // Connection completed
                            connected = true;
                            break;
                        }
                        WAIT_TIMEOUT => {
                            // Timeout - check shutdown and continue waiting
                            continue;
                        }
                        _ => {
                            // WAIT_FAILED or other error
                            eprintln!("error: WaitForSingleObject failed");
                            unsafe { CloseHandle(pipe_handle) }.ok();
                            connected = false;
                            break;
                        }
                    }
                }
            }

            // If connected, spawn a worker thread to handle the client
            if connected {
                let coordinator = coordinator.clone();
                let skip_verification = options.skip_verification;
                let shutdown = shutdown.clone();

                // Transfer ownership: forget the event guard (event is part of overlapped,
                // which the worker doesn't use after connection) and don't close pipe_handle here
                std::mem::forget(_event_guard);

                // Wrap HANDLE in Send-safe wrapper
                let send_handle = SendHandle::new(pipe_handle);

                thread::spawn(move || {
                    // Convert back to HANDLE in worker thread
                    let pipe_handle = send_handle.into_handle();
                    // Worker thread owns the connected pipe handle
                    struct PipeGuard(HANDLE);
                    impl Drop for PipeGuard {
                        fn drop(&mut self) {
                            unsafe { CloseHandle(self.0) }.ok();
                        }
                    }
                    let _pipe_guard = PipeGuard(pipe_handle);

                    handle_client(pipe_handle, &coordinator, skip_verification, &shutdown);

                    // Small delay to allow client to read response before disconnect
                    thread::sleep(Duration::from_millis(50));
                    unsafe { DisconnectNamedPipe(pipe_handle) }.ok();
                });

                // Main loop continues immediately to create the next listening instance
                // No busy gap - we don't wait for the worker
            } else {
                // Connection failed, close the handle and continue
                unsafe { CloseHandle(pipe_handle) }.ok();
            }
        }
    })
}

/// Handle a single client connection
fn handle_client<F>(pipe_handle: HANDLE, coordinator: &Arc<Mutex<Coordinator>>, skip_verification: bool, shutdown: F)
where
    F: Fn() -> bool,
{
    // Verify caller: get client PID and check exe path
    let mut client_pid: u32 = 0;
    let verify_result = unsafe { GetNamedPipeClientProcessId(pipe_handle, &mut client_pid) };
    if verify_result.is_err() {
        eprintln!("warning: GetNamedPipeClientProcessId failed");
        return;
    }

    if !skip_verification {
        // Get client exe path
        let client_exe = match get_process_exe_path(client_pid) {
            Ok(path) => path,
            Err(e) => {
                eprintln!("warning: failed to get client exe path for pid {}: {}", client_pid, e);
                send_error_response(pipe_handle, "verification failed: cannot get client exe path");
                return;
            }
        };

        // Get our exe path
        let our_exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(e) => {
                eprintln!("warning: failed to get current exe path: {}", e);
                send_error_response(pipe_handle, "verification failed: cannot get server exe path");
                return;
            }
        };

        // Verify: client exe must be in same directory as our exe
        let our_dir = our_exe.parent();
        let client_dir = client_exe.parent();
        if our_dir != client_dir {
            eprintln!(
                "warning: caller verification failed: client exe dir {:?} != our exe dir {:?}",
                client_dir, our_dir
            );
            send_error_response(pipe_handle, "verification failed: client exe not in same directory");
            return;
        }
    } else {
        // Skip verification (used for testing only)
        eprintln!("warning: caller verification skipped (test mode)");
    }

    // Read request (JSON line)
    let request = match read_json_line(pipe_handle, &shutdown) {
        Ok(Some(req)) => req,
        Ok(None) => {
            // Client disconnected
            return;
        }
        Err(e) => {
            eprintln!("warning: failed to read request: {}", e);
            send_error_response(pipe_handle, "malformed request");
            return;
        }
    };

    // Parse command
    let cmd = match request.get("cmd").and_then(|v| v.as_str()) {
        Some("status") => handle_status(coordinator),
        Some("killswitch") => handle_killswitch(coordinator),
        Some("autostart_status") => handle_autostart_status(),
        Some("autostart_on") => handle_autostart_on(),
        Some("autostart_off") => handle_autostart_off(),
        Some(unknown) => {
            let err = format!("unknown command: {}", unknown);
            send_error_response(pipe_handle, &err);
            return;
        }
        None => {
            send_error_response(pipe_handle, "missing cmd field");
            return;
        }
    };

    // Send response
    if let Err(e) = write_json_line(pipe_handle, &cmd) {
        eprintln!("warning: failed to write response: {}", e);
    }
}

/// Handle status command
fn handle_status(coordinator: &Arc<Mutex<Coordinator>>) -> Value {
    let coord = coordinator.lock().unwrap();
    let applied_tiers = coord.applied_tiers();
    let profile = coord.profile_name().map(|s| s.to_string());
    let (cpu_percent, ram_percent) = coord.system_usage();

    serde_json::json!({
        "ok": true,
        "applied_tiers": applied_tiers,
        "profile": profile,
        "cpu_percent": cpu_percent,
        "ram_percent": ram_percent
    })
}

/// Handle autostart_status command
fn handle_autostart_status() -> Value {
    let installed = is_installed();
    serde_json::json!({
        "ok": true,
        "installed": installed
    })
}

/// Build autostart response from a Result, propagating errors as ok:false responses.
pub fn autostart_response(result: Result<()>) -> Value {
    match result {
        Ok(_) => {
            let installed = is_installed();
            serde_json::json!({ "ok": true, "installed": installed })
        }
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    }
}

/// Handle autostart_on command
fn handle_autostart_on() -> Value {
    // install() resolves the exe path internally; pass None for config_path (use default)
    let result = install(None);
    autostart_response(result)
}

/// Handle autostart_off command
fn handle_autostart_off() -> Value {
    let result = uninstall();
    autostart_response(result)
}

/// Handle killswitch command
fn handle_killswitch(coordinator: &Arc<Mutex<Coordinator>>) -> Value {
    // Phase 1: Prepare killswitch (revert_all, take watchdog, get session_path) - hold lock briefly
    let (failures, watchdog_child, session_path) = {
        let mut coord = coordinator.lock().unwrap();
        coord.killswitch_prepare()
    };

    // If no session, return early
    if failures.is_empty() && watchdog_child.is_none() && session_path.is_none() {
        return serde_json::json!({
            "ok": true,
            "action": "reverted",
            "failures": []
        });
    }

    // Phase 2: Delete session file (without holding lock)
    let file_delete_result = if let Some(path) = session_path {
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("info: session file already deleted (likely by watchdog), treating killswitch as success");
                Ok(())
            }
            Err(e) => {
                eprintln!("warning: failed to delete session file during killswitch: {}", e);
                Err(e)
            }
        }
    } else {
        Ok(())
    };

    // Phase 3: Commit killswitch (kill watchdog, clear memory) - hold lock briefly
    {
        let mut coord = coordinator.lock().unwrap();
        // If file deletion failed, we should not kill watchdog or clear memory
        // In that case, we need to restore the watchdog child and return error
        if let Err(e) = file_delete_result {
            // Restore watchdog child (put it back)
            coord.restore_watchdog_child(watchdog_child);
            // Note: session is already reverted, but we keep it in memory for retry
            let failures_json: Vec<Value> = failures
                .into_iter()
                .map(|(tier, err)| serde_json::json!({ "tier": tier, "error": err }))
                .collect();
            return serde_json::json!({
                "ok": false,
                "error": e.to_string(),
                "action": "reverted",
                "failures": failures_json
            });
        }

        // File deletion succeeded - commit the killswitch
        coord.killswitch_commit(watchdog_child);
    }

    // Success
    let failures_json: Vec<Value> = failures
        .into_iter()
        .map(|(tier, err)| serde_json::json!({ "tier": tier, "error": err }))
        .collect();
    serde_json::json!({
        "ok": true,
        "action": "reverted",
        "failures": failures_json
    })
}

/// Send an error response
fn send_error_response(pipe_handle: HANDLE, error: &str) {
    let response = serde_json::json!({
        "ok": false,
        "error": error
    });
    let _ = write_json_line(pipe_handle, &response);
}

/// Read a JSON line from the pipe with timeout (used by server)
/// Checks shutdown closure every 100ms to allow graceful shutdown within 2s.
fn read_json_line<F>(pipe_handle: HANDLE, shutdown: F) -> Result<Option<Value>>
where
    F: Fn() -> bool,
{
    let mut buffer = Vec::with_capacity(4096);
    let mut temp_buf = [0u8; 1024];

    // Create event for overlapped I/O
    let event = unsafe { CreateEventW(None, true, false, None) }?;
    if event.is_invalid() {
        return Err(anyhow::anyhow!("CreateEventW failed"));
    }
    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) { unsafe { CloseHandle(self.0) }.ok(); }
    }
    let _event_guard = EventGuard(event);

    // Track if we have a pending read operation
    let mut read_pending = false;
    let mut overlapped = OVERLAPPED {
        Internal: 0,
        InternalHigh: 0,
        Anonymous: windows::Win32::System::IO::OVERLAPPED_0 {
            Anonymous: windows::Win32::System::IO::OVERLAPPED_0_0 {
                Offset: 0,
                OffsetHigh: 0,
            },
        },
        hEvent: event,
    };

    loop {
        // Check shutdown flag
        if shutdown() {
            // Cancel any pending I/O and reap completion before returning
            if read_pending {
                unsafe { CancelIoEx(pipe_handle, Some(&overlapped)) }.ok();
                let mut bytes = 0u32;
                unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut bytes, true) }.ok();
            }
            return Ok(None);
        }

        // If no pending read, initiate one
        let mut bytes_read: u32 = 0;
        if !read_pending {
            let result = unsafe {
                ReadFile(
                    pipe_handle,
                    Some(&mut temp_buf),
                    Some(&mut bytes_read),
                    Some(&mut overlapped),
                )
            };

            if let Err(e) = result {
                let hresult = e.code().0 as u32;
                let err_code = hresult & 0xFFFF;
                if err_code == 997 { // ERROR_IO_PENDING
                    read_pending = true;
                } else {
                    let err = unsafe { GetLastError() };
                    if err.0 == 109 || err.0 == 233 { // ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED
                        return Ok(None);
                    }
                    return Err(anyhow::anyhow!("ReadFile failed: {:?}", err));
                }
            } else {
                // Connected immediately (rare)
                if bytes_read == 0 {
                    return Ok(None);
                }
                buffer.extend_from_slice(&temp_buf[..bytes_read as usize]);
                if let Some(newline_pos) = buffer.iter().position(|&b| b == b'\n') {
                    let line = String::from_utf8_lossy(&buffer[..newline_pos]).to_string();
                    buffer.drain(..=newline_pos);
                    let value: Value = serde_json::from_str(&line).context("malformed JSON")?;
                    return Ok(Some(value));
                }
                if buffer.len() > 65536 {
                    return Err(anyhow::anyhow!("request too large"));
                }
                continue;
            }
        }

        // Wait for pending read with short timeout to check shutdown
        match unsafe { WaitForSingleObject(event, 100) } {
            WAIT_OBJECT_0 => {
                // Read completed
                read_pending = false;
                let mut actual_read: u32 = 0;
                unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut actual_read, false) }?;
                if actual_read == 0 {
                    return Ok(None);
                }
                bytes_read = actual_read;
                buffer.extend_from_slice(&temp_buf[..bytes_read as usize]);

                // Check for newline
                if let Some(newline_pos) = buffer.iter().position(|&b| b == b'\n') {
                    let line = String::from_utf8_lossy(&buffer[..newline_pos]).to_string();
                    buffer.drain(..=newline_pos);
                    let value: Value = serde_json::from_str(&line).context("malformed JSON")?;
                    return Ok(Some(value));
                }

                // Prevent unbounded growth
                if buffer.len() > 65536 {
                    return Err(anyhow::anyhow!("request too large"));
                }
                // Continue loop to read more
            }
            WAIT_TIMEOUT => {
                // Timeout - check shutdown and continue
                continue;
            }
            _ => {
                // Other error (WAIT_FAILED, etc.)
                return Err(anyhow::anyhow!("WaitForSingleObject failed"));
            }
        }
    }
}

/// Write a JSON line to the pipe (blocking, no timeout - used by server)
fn write_json_line(pipe_handle: HANDLE, value: &Value) -> Result<()> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    let bytes = line.as_bytes();

    let mut total_written = 0;
    while total_written < bytes.len() {
        let mut bytes_written: u32 = 0;
        let result = unsafe {
            WriteFile(
                pipe_handle,
                Some(&bytes[total_written..]),
                Some(&mut bytes_written),
                None,
            )
        };

        if result.is_err() {
            let err = unsafe { GetLastError() };
            return Err(anyhow::anyhow!("WriteFile failed: {:?}", err));
        }

        total_written += bytes_written as usize;
    }

    Ok(())
}

/// Write a JSON line to the pipe with timeout (used by client)
fn write_json_line_with_timeout(pipe_handle: HANDLE, value: &Value) -> Result<()> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    let bytes = line.as_bytes();

    // Create event for overlapped I/O
    let event = unsafe { CreateEventW(None, true, false, None) }?;
    if event.is_invalid() {
        return Err(anyhow::anyhow!("CreateEventW failed"));
    }
    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) { unsafe { CloseHandle(self.0) }.ok(); }
    }
    let _event_guard = EventGuard(event);

    let mut total_written = 0;
    while total_written < bytes.len() {
        let mut overlapped = OVERLAPPED {
            Internal: 0,
            InternalHigh: 0,
            Anonymous: windows::Win32::System::IO::OVERLAPPED_0 {
                Anonymous: windows::Win32::System::IO::OVERLAPPED_0_0 {
                    Offset: 0,
                    OffsetHigh: 0,
                },
            },
            hEvent: event,
        };

        let mut bytes_written: u32 = 0;
        let result = unsafe {
            WriteFile(
                pipe_handle,
                Some(&bytes[total_written..]),
                Some(&mut bytes_written),
                Some(&mut overlapped),
            )
        };

        if let Err(e) = result {
            let hresult = e.code().0 as u32;
            let err_code = hresult & 0xFFFF;
            if err_code == 997 { // ERROR_IO_PENDING
                // Wait for completion with timeout
                match unsafe { WaitForSingleObject(event, IPC_TIMEOUT_MS) } {
                    WAIT_OBJECT_0 => {
                        // Get actual bytes written
                        let mut actual_written: u32 = 0;
                        unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut actual_written, false) }?;
                        total_written += actual_written as usize;
                        continue;
                    }
                    WAIT_TIMEOUT => {
                        // Cancel pending I/O on timeout and reap completion
                        unsafe { CancelIoEx(pipe_handle, Some(&overlapped)) }.ok();
                        let mut bytes = 0u32;
                        unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut bytes, true) }.ok();
                        return Err(anyhow::anyhow!("write timeout after {}ms", IPC_TIMEOUT_MS));
                    }
                    _ => return Err(anyhow::anyhow!("WaitForSingleObject failed")),
                }
            } else {
                let err = unsafe { GetLastError() };
                return Err(anyhow::anyhow!("WriteFile failed: {:?}", err));
            }
        }

        total_written += bytes_written as usize;
    }

    Ok(())
}

/// Read a JSON line from the pipe with timeout (used by client)
fn read_json_line_with_timeout(pipe_handle: HANDLE) -> Result<Option<Value>> {
    let mut buffer = Vec::with_capacity(4096);
    let mut temp_buf = [0u8; 1024];

    // Create event for overlapped I/O
    let event = unsafe { CreateEventW(None, true, false, None) }?;
    if event.is_invalid() {
        return Err(anyhow::anyhow!("CreateEventW failed"));
    }
    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) { unsafe { CloseHandle(self.0) }.ok(); }
    }
    let _event_guard = EventGuard(event);

    loop {
        let mut overlapped = OVERLAPPED {
            Internal: 0,
            InternalHigh: 0,
            Anonymous: windows::Win32::System::IO::OVERLAPPED_0 {
                Anonymous: windows::Win32::System::IO::OVERLAPPED_0_0 {
                    Offset: 0,
                    OffsetHigh: 0,
                },
            },
            hEvent: event,
        };

        let mut bytes_read: u32 = 0;
        let result = unsafe {
            ReadFile(
                pipe_handle,
                Some(&mut temp_buf),
                Some(&mut bytes_read),
                Some(&mut overlapped),
            )
        };

        if let Err(e) = result {
            let hresult = e.code().0 as u32;
            let err_code = hresult & 0xFFFF;
            if err_code == 997 { // ERROR_IO_PENDING
                match unsafe { WaitForSingleObject(event, IPC_TIMEOUT_MS) } {
                    WAIT_OBJECT_0 => {
                        let mut actual_read: u32 = 0;
                        unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut actual_read, false) }?;
                        if actual_read == 0 {
                            return Ok(None);
                        }
                        bytes_read = actual_read;
                    }
                    WAIT_TIMEOUT => {
                        // Cancel pending I/O on timeout and reap completion
                        unsafe { CancelIoEx(pipe_handle, Some(&overlapped)) }.ok();
                        let mut bytes = 0u32;
                        unsafe { GetOverlappedResult(pipe_handle, &overlapped, &mut bytes, true) }.ok();
                        return Err(anyhow::anyhow!("read timeout after {}ms", IPC_TIMEOUT_MS));
                    }
                    _ => return Err(anyhow::anyhow!("WaitForSingleObject failed")),
                }
            } else {
                let err = unsafe { GetLastError() };
                if err.0 == 109 || err.0 == 233 { // ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED
                    return Ok(None);
                }
                return Err(anyhow::anyhow!("ReadFile failed: {:?}", err));
            }
        }

        if bytes_read == 0 {
            return Ok(None);
        }

        buffer.extend_from_slice(&temp_buf[..bytes_read as usize]);

        // Check for newline
        if let Some(newline_pos) = buffer.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buffer[..newline_pos]).to_string();
            buffer.drain(..=newline_pos);
            let value: Value = serde_json::from_str(&line).context("malformed JSON")?;
            return Ok(Some(value));
        }

        // Prevent unbounded growth
        if buffer.len() > 65536 {
            return Err(anyhow::anyhow!("request too large"));
        }
    }
}

/// Get the executable path for a given process ID using core crate helper
fn get_process_exe_path(pid: u32) -> Result<std::path::PathBuf> {
    exe_path(pid).ok_or_else(|| anyhow::anyhow!("failed to get exe path for pid {}", pid))
}

/// Client function to send a command to the daemon
#[allow(dead_code)]
pub fn send_command(cmd: &str) -> Result<Value> {
    send_command_to_pipe(PIPE_NAME, cmd)
}

/// Internal function that accepts a pipe name (for testing)
#[allow(dead_code)]
pub fn send_command_to_pipe(pipe_name: &str, cmd: &str) -> Result<Value> {
    let pipe_name_wide: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();

    // Retry CreateFileW on ERROR_PIPE_BUSY (231) with WaitNamedPipeW
    let handle = loop {
        let result = unsafe {
            CreateFileW(
                PCWSTR(pipe_name_wide.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };

        match result {
            Ok(h) => break h,
            Err(e) => {
                let hresult = e.code().0 as u32;
                let err_code = hresult & 0xFFFF;
                if err_code == 231 {
                    // ERROR_PIPE_BUSY - all instances busy, wait and retry
                    let waited = unsafe { WaitNamedPipeW(PCWSTR(pipe_name_wide.as_ptr()), 3000) };
                    if !waited.as_bool() {
                        let wait_err = unsafe { GetLastError() };
                        return Err(anyhow::anyhow!(
                            "CreateFileW failed with ERROR_PIPE_BUSY and WaitNamedPipeW failed: {:?}",
                            wait_err
                        ));
                    }
                    // WaitNamedPipeW succeeded, retry CreateFileW
                    continue;
                }
                return Err(anyhow::anyhow!("CreateFileW failed: {}", e));
            }
        }
    };

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) }.ok();
        }
    }
    let _guard = HandleGuard(handle);

    // Write request with timeout
    let request = serde_json::json!({ "cmd": cmd });
    write_json_line_with_timeout(handle, &request)?;

    // Read response with timeout
    let response = match read_json_line_with_timeout(handle)? {
        Some(r) => r,
        None => return Err(anyhow::anyhow!("server closed connection without response")),
    };

    Ok(response)
}
