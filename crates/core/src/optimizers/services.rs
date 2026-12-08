use crate::blacklist::protected_names;
use crate::optimizer::{ApplyCtx, Optimizer};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
    StartServiceW, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED, SC_MANAGER_ALL_ACCESS,
    SC_MANAGER_CONNECT, SC_STATUS_TYPE, SC_HANDLE,
};

/// Optimizer for stopping/starting Windows services (sys_services)
pub struct ServicesOptimizer;

impl Optimizer for ServicesOptimizer {
    fn id(&self) -> &'static str {
        "sys_services"
    }

    fn is_supported(&self) -> bool {
        true // Always supported in principle; apply will fail if not elevated
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let services_to_stop = &ctx.settings.stopped_services;

        // Filter out protected services first
        let services_to_process: Vec<String> = services_to_stop
            .iter()
            .map(|s| strip_exe_suffix(s))
            .filter(|s| !is_service_protected(s))
            .collect();

        // Early return if nothing to process
        if services_to_process.is_empty() {
            return Ok(json!({ "entries": [] }));
        }

        // Try to open SCM with full access; if that fails (e.g., not elevated),
        // fall back to connect-only access for query operations
        let scm = unsafe {
            OpenSCManagerW(None, None, SC_MANAGER_ALL_ACCESS)
        }.or_else(|_| unsafe {
            OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
        });

        let scm = match scm {
            Ok(h) => h,
            Err(e) => {
                // Cannot open SCM at all (e.g., access denied) - add all to failed
                let mut failed = Vec::new();
                for name in services_to_process {
                    failed.push(format!("{}: {}", name, e));
                }
                let mut undo = json!({ "entries": [] });
                undo["failed"] = json!(failed);
                return Ok(undo);
            }
        };

        let _scm_guard = ScmGuard(scm);

        let mut entries = Vec::new();
        let mut failed = Vec::new();

        for clean_name in services_to_process {
            // Open service with query/stop/start access
            let service_name_wide: Vec<u16> = clean_name.encode_utf16().chain(Some(0)).collect();
            let service = unsafe {
                OpenServiceW(
                    scm,
                    windows::core::PCWSTR(service_name_wide.as_ptr()),
                    SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START,
                )
            };

            let service = match service {
                Ok(h) => h,
                Err(e) => {
                    failed.push(format!("{}: {}", clean_name, e));
                    continue;
                }
            };

            let _service_guard = ServiceGuard(service);

            // Query current status
            let mut status = SERVICE_STATUS_PROCESS::default();
            let mut bytes_needed = 0u32;
            let status_size = std::mem::size_of::<SERVICE_STATUS_PROCESS>();

            let query_result = unsafe {
                QueryServiceStatusEx(
                    service,
                    SC_STATUS_TYPE(0), // SC_STATUS_PROCESS_INFO
                    Some(std::slice::from_raw_parts_mut(
                        &mut status as *mut _ as *mut u8,
                        status_size,
                    )),
                    &mut bytes_needed,
                )
            };

            if query_result.is_ok() {
                // Only record entry if service was RUNNING
                if status.dwCurrentState == SERVICE_RUNNING {
                    // Stop the service
                    let mut stop_status = SERVICE_STATUS::default();
                    let control_result = unsafe {
                        ControlService(
                            service,
                            SERVICE_CONTROL_STOP,
                            &mut stop_status as *mut _,
                        )
                    };

                    if control_result.is_ok() {
                        // Wait up to 10s for service to stop
                        let start = Instant::now();
                        let timeout = Duration::from_secs(10);
                        let mut stopped = false;

                        while start.elapsed() < timeout {
                            std::thread::sleep(Duration::from_millis(200));

                            let mut check_status = SERVICE_STATUS_PROCESS::default();
                            let mut check_bytes = 0u32;
                            let check_size = std::mem::size_of::<SERVICE_STATUS_PROCESS>();
                            let check_result = unsafe {
                                QueryServiceStatusEx(
                                    service,
                                    SC_STATUS_TYPE(0),
                                    Some(std::slice::from_raw_parts_mut(
                                        &mut check_status as *mut _ as *mut u8,
                                        check_size,
                                    )),
                                    &mut check_bytes,
                                )
                            };

                            if check_result.is_ok() && check_status.dwCurrentState == SERVICE_STOPPED {
                                stopped = true;
                                break;
                            }
                        }

                        if !stopped {
                            failed.push(format!("{}: timeout", clean_name));
                            continue;
                        }

                        // Service stopped successfully, record entry
                        entries.push(json!({
                            "service": clean_name,
                            "was_running": true
                        }));
                    } else {
                        // ControlService failed
                        failed.push(format!("{}: ControlService failed", clean_name));
                        continue;
                    }
                }
                // If service was not running, don't record an entry and don't try to stop
            } else {
                // QueryServiceStatusEx failed
                failed.push(format!("{}: QueryServiceStatusEx failed", clean_name));
                continue;
            }
        }

        // Build undo blob
        let mut undo = json!({ "entries": entries });
        if !failed.is_empty() {
            undo["failed"] = json!(failed);
        }

        Ok(undo)
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let entries = match undo.get("entries").and_then(|v| v.as_array()) {
            Some(e) => e,
            None => return Ok(()), // Missing or invalid entries -> no-op
        };

        if entries.is_empty() {
            return Ok(());
        }

        // Open SCM once
        let scm = unsafe {
            OpenSCManagerW(
                None,
                None,
                SC_MANAGER_ALL_ACCESS,
            )
        }?;

        let _scm_guard = ScmGuard(scm);

        let mut first_error = None;

        for entry in entries {
            let service_name = entry
                .get("service")
                .and_then(|v| v.as_str())
                .context("entry missing service name")?;

            let was_running = entry
                .get("was_running")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            if !was_running {
                continue;
            }

            let service_name_wide: Vec<u16> = service_name.encode_utf16().chain(Some(0)).collect();
            let service = unsafe {
                OpenServiceW(
                    scm,
                    windows::core::PCWSTR(service_name_wide.as_ptr()),
                    SERVICE_START | SERVICE_QUERY_STATUS,
                )
            };

            let service = match service {
                Ok(h) => h,
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(anyhow::anyhow!("{}: {}", service_name, e));
                    }
                    continue;
                }
            };

            let _service_guard = ServiceGuard(service);

            let start_result = unsafe { StartServiceW(service, None) };
            if start_result.is_ok() {
                // Wait briefly for service to start
                let mut check_status = SERVICE_STATUS_PROCESS::default();
                let mut check_bytes = 0u32;
                let check_size = std::mem::size_of::<SERVICE_STATUS_PROCESS>();
                for _ in 0..50 {
                    // Up to 10 seconds (50 * 200ms)
                    std::thread::sleep(Duration::from_millis(200));
                    let check_result = unsafe {
                        QueryServiceStatusEx(
                            service,
                            SC_STATUS_TYPE(0),
                            Some(std::slice::from_raw_parts_mut(
                                &mut check_status as *mut _ as *mut u8,
                                check_size,
                            )),
                            &mut check_bytes,
                        )
                    };
                    if check_result.is_ok() && check_status.dwCurrentState == SERVICE_RUNNING {
                        break;
                    }
                }
            } else {
                if first_error.is_none() {
                    first_error = Some(anyhow::anyhow!("{}: StartServiceW failed", service_name));
                }
            }
        }

        if let Some(err) = first_error {
            bail!(err);
        }

        Ok(())
    }
}

/// RAII guard for SCM handle
struct ScmGuard(SC_HANDLE);

impl Drop for ScmGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// RAII guard for service handle
struct ServiceGuard(SC_HANDLE);

impl Drop for ServiceGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Strip optional .exe suffix from service name
fn strip_exe_suffix(name: &str) -> String {
    if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
        name[..name.len() - 4].to_string()
    } else {
        name.to_string()
    }
}

/// Check if a service name is protected (strip .exe from both input and protected names)
pub fn is_service_protected(name: &str) -> bool {
    let clean = strip_exe_suffix(name).to_lowercase();
    protected_names().iter().any(|p| strip_exe_suffix(p).to_lowercase() == clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_exe_suffix() {
        assert_eq!(strip_exe_suffix("SysMain"), "SysMain");
        assert_eq!(strip_exe_suffix("SysMain.exe"), "SysMain");
        assert_eq!(strip_exe_suffix("WSearch.exe"), "WSearch");
        assert_eq!(strip_exe_suffix("services.exe"), "services");
    }

    #[test]
    fn test_is_service_protected() {
        // "services" is in the protected list (from services.exe)
        assert!(is_service_protected("services"));
        assert!(is_service_protected("services.exe"));
        assert!(is_service_protected("Services"));
        assert!(is_service_protected("SERVICES.EXE"));

        // SysMain is not protected
        assert!(!is_service_protected("SysMain"));
        assert!(!is_service_protected("SysMain.exe"));
    }
}
