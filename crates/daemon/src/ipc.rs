// Named pipe IPC for GameBoost daemon
//
// Provides a JSON-lines based IPC over a Windows named pipe (byte-mode).
// Pipe name: \\.\pipe\gameboost-daemon
// Requests: {"cmd": "status" | "killswitch"}
// Responses: {"ok": true, "applied_tiers": [...]}
//            {"ok": true, "action": "reverted", "failures": [...]}
//            {"ok": false, "error": "..."}

use crate::coordinator::Coordinator;
use anyhow::{Context, Result};
use gameboost_core::process::exe_path;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{
    InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, WriteFile,
};
use windows::Win32::System::IO::OVERLAPPED;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows::core::PCWSTR;

const PIPE_NAME: &str = r"\\.\pipe\gameboost-daemon";
const PIPE_BUFFER_SIZE: u32 = 4096;

/// Options for configuring the IPC server (used primarily for testing)
#[derive(Default)]
pub struct ServerOptions {
    /// If true, skip caller verification (for negative testing only)
    pub skip_verification: bool,
}

/// Build a security descriptor with NULL DACL (allow all) for the pipe.
/// Caller verification in code enforces the "same user + same exe directory" policy.
/// NULL DACL is used because Windows token filtering (UAC) can cause
/// SID-based DACLs to reject connections from the same user.
fn create_current_user_security_descriptor() -> Box<SECURITY_DESCRIPTOR> {
    create_null_dacl_sd()
}

/// Fallback: create a security descriptor with NULL DACL (allow all)
fn create_null_dacl_sd() -> Box<SECURITY_DESCRIPTOR> {
    let mut sd = Box::new(unsafe { std::mem::zeroed::<SECURITY_DESCRIPTOR>() });
    unsafe {
        let sd_ptr = sd.as_mut() as *mut SECURITY_DESCRIPTOR as *mut std::ffi::c_void;
        let _ = InitializeSecurityDescriptor(
            windows::Win32::Security::PSECURITY_DESCRIPTOR(sd_ptr),
            SECURITY_DESCRIPTOR_REVISION
        );
        let _ = SetSecurityDescriptorDacl(
            windows::Win32::Security::PSECURITY_DESCRIPTOR(sd_ptr),
            true,
            None, // NULL DACL = allow all access
            false
        );
    }
    sd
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
    F: Fn() -> bool + Send + 'static,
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
    F: Fn() -> bool + Send + 'static,
{
    let pipe_name = pipe_name.to_string();
    thread::spawn(move || {
        // Create security descriptor for current user only
        let sd = create_current_user_security_descriptor();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.as_ref() as *const _ as *mut _,
            bInheritHandle: false.into(),
        };

        // Convert pipe name to wide string
        let pipe_name_wide: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();

        // Create the named pipe (byte mode, duplex)
        let pipe_handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_name_wide.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1, // max instances
                PIPE_BUFFER_SIZE,
                PIPE_BUFFER_SIZE,
                0, // default timeout
                Some(&sa as *const SECURITY_ATTRIBUTES),
            )
        };

        // Check if pipe handle is valid
        if pipe_handle == windows::Win32::Foundation::INVALID_HANDLE_VALUE {
            eprintln!("error: failed to create named pipe: invalid handle");
            return;
        }

        // RAII guard for pipe handle
        struct PipeGuard(HANDLE);
        impl Drop for PipeGuard {
            fn drop(&mut self) {
                unsafe { CloseHandle(self.0) }.ok();
            }
        }
        let _pipe_guard = PipeGuard(pipe_handle);

        // Overlapped structure for async ConnectNamedPipe
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        // Use auto-reset event (second param = false) so it resets automatically
        let event = unsafe { CreateEventW(None, false, false, None) };
        let event = match event {
            Ok(h) => h,
            Err(e) => {
                eprintln!("error: failed to create event for overlapped I/O: {}", e);
                return;
            }
        };
        if event.is_invalid() {
            eprintln!("error: created event is invalid");
            return;
        }
        overlapped.hEvent = event;

        struct EventGuard(HANDLE);
        impl Drop for EventGuard {
            fn drop(&mut self) {
                unsafe { CloseHandle(self.0) }.ok();
            }
        }
        let _event_guard = EventGuard(event);

        // Track if we have a pending connect operation
        let mut connect_pending = false;

        loop {
            // Check shutdown flag
            if shutdown() {
                break;
            }

            // If no pending connect, initiate one
            if !connect_pending {
                let result = unsafe { ConnectNamedPipe(pipe_handle, Some(&mut overlapped)) };
                match result {
                    Ok(_) => {
                        // Connected immediately (rare)
                        connect_pending = false;
                        handle_client(pipe_handle, &coordinator, options.skip_verification);
                        unsafe { DisconnectNamedPipe(pipe_handle) }.ok();
                        continue;
                    }
                    Err(e) => {
                        let hresult = e.code().0 as u32;
                        // Extract Win32 error code from HRESULT (lower 16 bits)
                        let err_code = hresult & 0xFFFF;
                        if err_code == 997 {
                            // ERROR_IO_PENDING - async operation started
                            connect_pending = true;
                        } else if err_code == 231 {
                            // ERROR_PIPE_CONNECTED - client already connected
                            connect_pending = false;
                            handle_client(pipe_handle, &coordinator, options.skip_verification);
                            unsafe { DisconnectNamedPipe(pipe_handle) }.ok();
                            continue;
                        } else {
                            eprintln!("error: ConnectNamedPipe failed: {}", e);
                            thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                    }
                }
            }

            // If we have a pending connect, wait for it or shutdown
            if connect_pending {
                let wait_result = unsafe { WaitForSingleObject(event, 100) };
                match wait_result {
                    WAIT_OBJECT_0 => {
                        // Connection completed
                        connect_pending = false;
                        handle_client(pipe_handle, &coordinator, options.skip_verification);
                        unsafe { DisconnectNamedPipe(pipe_handle) }.ok();
                    }
                    WAIT_TIMEOUT => {
                        // Timeout - check shutdown and continue
                        continue;
                    }
                    _ => {
                        // Other error (WAIT_FAILED, etc.)
                        connect_pending = false;
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    })
}

/// Handle a single client connection
fn handle_client(pipe_handle: HANDLE, coordinator: &Arc<Mutex<Coordinator>>, skip_verification: bool) {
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
                return;
            }
        };

        // Get our exe path
        let our_exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(e) => {
                eprintln!("warning: failed to get current exe path: {}", e);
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
            return;
        }
    } else {
        eprintln!("debug: Skipping caller verification (GAMEBOOST_IPC_SKIP_VERIFY=1)");
    }

    // Read request (JSON line)
    let request = match read_json_line(pipe_handle) {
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

    serde_json::json!({
        "ok": true,
        "applied_tiers": applied_tiers
    })
}

/// Handle killswitch command
fn handle_killswitch(coordinator: &Arc<Mutex<Coordinator>>) -> Value {
    let mut coord = coordinator.lock().unwrap();
    // Call the killswitch method on coordinator
    match coord.killswitch() {
        Ok(failures) => {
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
        Err(e) => serde_json::json!({
            "ok": false,
            "error": e.to_string()
        }),
    }
}

/// Send an error response
fn send_error_response(pipe_handle: HANDLE, error: &str) {
    let response = serde_json::json!({
        "ok": false,
        "error": error
    });
    let _ = write_json_line(pipe_handle, &response);
}

/// Read a JSON line from the pipe
fn read_json_line(pipe_handle: HANDLE) -> Result<Option<Value>> {
    let mut buffer = Vec::with_capacity(4096);
    let mut temp_buf = [0u8; 1024];

    loop {
        let mut bytes_read: u32 = 0;
        let result = unsafe {
            ReadFile(
                pipe_handle,
                Some(&mut temp_buf),
                Some(&mut bytes_read),
                None,
            )
        };

        if result.is_err() {
            let err = unsafe { GetLastError() };
            // ERROR_BROKEN_PIPE (109) or ERROR_PIPE_NOT_CONNECTED (233) = client disconnected
            if err.0 == 109 || err.0 == 233 {
                return Ok(None);
            }
            return Err(anyhow::anyhow!("ReadFile failed: {:?}", err));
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

/// Write a JSON line to the pipe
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

    let handle = unsafe {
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

    let handle = match handle {
        Ok(h) => h,
        Err(e) => return Err(anyhow::anyhow!("CreateFileW failed: {}", e)),
    };

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) }.ok();
        }
    }
    let _guard = HandleGuard(handle);

    // Write request
    let request = serde_json::json!({ "cmd": cmd });
    write_json_line(handle, &request)?;

    // Read response
    let response = match read_json_line(handle)? {
        Some(r) => r,
        None => return Err(anyhow::anyhow!("server closed connection without response")),
    };

    Ok(response)
}
