use crate::optimizer::{ApplyCtx, Optimizer};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::OnceLock;
use windows::Win32::Foundation::{BOOL, CloseHandle, GetLastError, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Optimizer for purging the system standby list (ram_standby).
///
/// Requires `SeProfileSingleProcessPrivilege` enabled on the process token.
/// Calls `NtSetSystemInformation(SystemMemoryListInformation=80, &command, 4)`
/// where `command = 4` (MemoryPurgeStandbyList).
///
/// Undo blob: `{"purged": true}`
/// Revert is a documented no-op: the standby list repopulates naturally on demand.
pub struct StandbyListOptimizer;

// NtSetSystemInformation is not in windows-rs 0.58, declare it ourselves
#[link(name = "ntdll")]
extern "system" {
    fn NtSetSystemInformation(
        SystemInformationClass: u32,
        SystemInformation: *const std::ffi::c_void,
        SystemInformationLength: u32,
    ) -> i32;
}

const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
const MEMORY_PURGE_STANDBY_LIST: u32 = 4;

impl Optimizer for StandbyListOptimizer {
    fn id(&self) -> &'static str {
        "ram_standby"
    }

    fn is_supported(&self) -> bool {
        // Cache the result: try to enable the privilege once.
        // NOTE: This caches permanently. The gameboost daemon is guaranteed to run
        // elevated from startup, so a false negative on first probe (e.g., unelevated)
        // cannot occur in production. No force_recheck is provided — keep it simple.
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| try_enable_privilege().is_ok())
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        // Enable SeProfileSingleProcessPrivilege
        try_enable_privilege().context("Failed to enable SeProfileSingleProcessPrivilege")?;

        // Call NtSetSystemInformation to purge standby list
        let command: u32 = MEMORY_PURGE_STANDBY_LIST;
        let status = unsafe {
            NtSetSystemInformation(
                SYSTEM_MEMORY_LIST_INFORMATION,
                &command as *const _ as *const std::ffi::c_void,
                4, // sizeof(DWORD)
            )
        };

        if status != 0 {
            bail!(
                "NtSetSystemInformation(SystemMemoryListInformation) failed with NTSTATUS: 0x{:x}",
                status
            );
        }

        Ok(json!({ "purged": true }))
    }

    fn revert(&self, _undo: &Value) -> Result<()> {
        // No-op: the standby list repopulates naturally on demand.
        // The undo blob {"purged": true} is kept for audit/debug purposes.
        Ok(())
    }
}

/// Try to enable SeProfileSingleProcessPrivilege on the current process token.
/// Returns Ok(()) if successful, Err with "privilege" in the message if not.
fn try_enable_privilege() -> Result<()> {
    unsafe {
        // Open current process token with ADJUST_PRIVILEGES | QUERY
        let mut token: HANDLE = HANDLE::default();
        let result = OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        );
        if result.is_err() {
            bail!("OpenProcessToken failed: {}", result.err().unwrap());
        }

        // Ensure token handle is closed on all exit paths
        struct TokenGuard(HANDLE);
        impl Drop for TokenGuard {
            fn drop(&mut self) {
                unsafe { let _ = CloseHandle(self.0); }
            }
        }
        let _guard = TokenGuard(token);

        // Lookup the LUID for SeProfileSingleProcessPrivilege
        let mut luid: LUID = LUID::default();
        let result = LookupPrivilegeValueW(None, windows::core::w!("SeProfileSingleProcessPrivilege"), &mut luid);
        if result.is_err() {
            bail!("LookupPrivilegeValueW failed: {}", result.err().unwrap());
        }

        // Prepare TOKEN_PRIVILEGES to enable the privilege
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };

        // Adjust token privileges
        let mut prev_tp_size: u32 = 0;
        let result = AdjustTokenPrivileges(
            token,
            BOOL(0), // DisableAllPrivileges = FALSE
            Some(&tp),
            0,
            None,
            Some(&mut prev_tp_size),
        );
        if result.is_err() {
            bail!("AdjustTokenPrivileges failed: {}", result.err().unwrap());
        }

        // Check GetLastError for ERROR_NOT_ALL_ASSIGNED (1300)
        let err = GetLastError();
        if err.0 == 1300 {
            // ERROR_NOT_ALL_ASSIGNED - privilege not held
            bail!("SeProfileSingleProcessPrivilege not assigned (requires elevation)");
        }

        Ok(())
    }
}

/// Optimizer for toggling Windows Memory Compression (ram_memcompress).
///
/// Uses PowerShell to query and modify MMAgent MemoryCompression state.
///
/// Apply: snapshots current state via `(Get-MMAgent).MemoryCompression`
///   - If False: undo `{"was_enabled": false}`, no state change
///   - If True: runs `Disable-MMAgent -mc`, undo `{"was_enabled": true}`
///
/// Revert:
///   - If `was_enabled: true`, runs `Enable-MMAgent -mc`
///   - If `was_enabled: false`, no-op
///
/// Undo blob: `{"was_enabled": bool}`
pub struct MemCompressOptimizer {
    powershell_path: String,
}

impl Default for MemCompressOptimizer {
    fn default() -> Self {
        Self {
            powershell_path: "powershell".to_string(),
        }
    }
}

impl MemCompressOptimizer {
    /// Override the PowerShell executable path (for testing).
    pub fn with_powershell_path(mut self, path: impl Into<String>) -> Self {
        self.powershell_path = path.into();
        self
    }

    fn run_powershell(&self, command: &str) -> Result<std::process::Output> {
        std::process::Command::new(&self.powershell_path)
            .args(["-NoProfile", "-Command", command])
            .output()
            .context("Failed to spawn PowerShell")
    }
}

impl Optimizer for MemCompressOptimizer {
    fn id(&self) -> &'static str {
        "ram_memcompress"
    }

    fn is_supported(&self) -> bool {
        // Cache: check if powershell is resolvable once.
        // NOTE: This caches permanently. The gameboost daemon is guaranteed to run
        // with PowerShell available from startup, so a false negative on first probe
        // cannot occur in production. No force_recheck is provided — keep it simple.
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            self.run_powershell("exit 0").is_ok()
        })
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        // Query current MemoryCompression state
        let output = self
            .run_powershell("(Get-MMAgent).MemoryCompression")
            .context("Failed to query MemoryCompression state")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Get-MMAgent failed: {}", stderr.trim());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim();

        // Parse "True" or "False" (case-insensitive).
        // PowerShell's bool formatting is culture-invariant ("True"/"False") even on
        // non-English locales (e.g., Vietnamese Windows), so case-insensitive match is safe.
        let was_enabled = match trimmed.to_lowercase().as_str() {
            "true" => true,
            "false" => false,
            _ => {
                bail!(
                    "Unexpected Get-MMAgent output: '{}' (expected True/False)",
                    trimmed
                );
            }
        };

        if !was_enabled {
            // Already disabled - no state change
            return Ok(json!({ "was_enabled": false }));
        }

        // Disable Memory Compression
        let output = self
            .run_powershell("Disable-MMAgent -mc")
            .context("Failed to run Disable-MMAgent")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.trim().is_empty() {
                bail!("Disable-MMAgent failed with empty stderr");
            }
            bail!("Disable-MMAgent failed: {}", stderr.trim());
        }

        Ok(json!({ "was_enabled": true }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let was_enabled = undo
            .get("was_enabled")
            .and_then(|v| v.as_bool())
            .context("undo blob missing 'was_enabled' boolean")?;

        if !was_enabled {
            // Was already disabled - no-op, do not shell out
            return Ok(());
        }

        // Re-enable Memory Compression
        let output = self
            .run_powershell("Enable-MMAgent -mc")
            .context("Failed to run Enable-MMAgent")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.trim().is_empty() {
                bail!("Enable-MMAgent failed with empty stderr");
            }
            bail!("Enable-MMAgent failed: {}", stderr.trim());
        }

        Ok(())
    }
}
