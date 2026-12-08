use sysinfo::{Pid, ProcessesToUpdate, System};

/// Returns PIDs of processes matching any of the given executable names/paths.
/// Matching is case-insensitive and matches against both full path (exact) and basename.
pub fn find_game_pids(exes: &[String]) -> Vec<u32> {
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);
    find_game_pids_in(&system, exes)
}

/// Returns PIDs of processes matching any of the given executable names/paths,
/// using the provided System instance (which should already be refreshed).
/// Matching is case-insensitive and matches against both full path (exact) and basename.
pub fn find_game_pids_in(system: &System, exes: &[String]) -> Vec<u32> {
    // Normalize target exes to lowercase for case-insensitive comparison
    let targets: Vec<String> = exes
        .iter()
        .map(|e| e.to_lowercase())
        .collect();

    let mut result = Vec::new();

    for (pid, process) in system.processes() {
        // Check exe path
        if let Some(exe_path) = process.exe() {
            let exe_str = exe_path.to_string_lossy().to_lowercase();

            // Check full path match (exact)
            if targets.iter().any(|t| t == &exe_str) {
                result.push(pid.as_u32());
                continue;
            }

            // Check basename match
            if let Some(basename) = exe_path.file_name() {
                let basename_str = basename.to_string_lossy().to_lowercase();
                if targets.iter().any(|t| t == &basename_str) {
                    result.push(pid.as_u32());
                    continue;
                }
            }
        }
    }

    result
}

/// Returns all descendant PIDs of the given root PIDs via parent chains.
/// Excludes the root PIDs themselves.
pub fn descendant_pids(roots: &[u32]) -> Vec<u32> {
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);
    descendant_pids_in(&system, roots)
}

/// Returns all descendant PIDs of the given root PIDs via parent chains,
/// using the provided System instance (which should already be refreshed).
/// Excludes the root PIDs themselves.
pub fn descendant_pids_in(system: &System, roots: &[u32]) -> Vec<u32> {
    let root_set: std::collections::HashSet<u32> = roots.iter().copied().collect();
    let mut descendants = Vec::new();

    // Build a map of pid -> parent_pid for efficient traversal
    let mut parent_map = std::collections::HashMap::new();
    for (pid, process) in system.processes() {
        if let Some(parent_pid) = process.parent() {
            parent_map.insert(pid.as_u32(), parent_pid.as_u32());
        }
    }

    // For each process, check if any ancestor is in roots
    for pid in system.processes().keys() {
        let pid_u32 = pid.as_u32();
        if root_set.contains(&pid_u32) {
            continue; // exclude roots
        }

        let mut current = pid_u32;
        while let Some(&parent) = parent_map.get(&current) {
            if root_set.contains(&parent) {
                descendants.push(pid_u32);
                break;
            }
            current = parent;
        }
    }

    descendants
}

/// Returns the executable basename for the given PID, if available.
/// Returns the basename as-is (preserving original case).
pub fn exe_basename(pid: u32) -> Option<String> {
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All);

    let pid = Pid::from_u32(pid);
    let process = system.process(pid)?;

    process
        .exe()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
}

/// Returns the full executable path for the given PID, if available.
/// Uses Windows APIs to get the path and converts from device path to DOS path.
#[cfg(windows)]
pub fn exe_path(pid: u32) -> Option<std::path::PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::System::ProcessStatus::GetProcessImageFileNameW;

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
    let handle = handle.ok()?;

    struct HandleGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) }.ok();
        }
    }
    let _guard = HandleGuard(handle);

    // GetProcessImageFileNameW has no size-query mode. Use a single call with a
    // generous fixed buffer (1024 u16 chars = 2048 bytes). Windows device paths
    // for executables are well under this limit. The function returns the number
    // of characters written (excluding null terminator), or 0 on failure.
    let mut buffer = [0u16; 1024];
    let result = unsafe { GetProcessImageFileNameW(handle, &mut buffer) };
    if result == 0 {
        return None;
    }

    // Convert from device path to DOS path
    let device_path = String::from_utf16_lossy(&buffer[..result as usize]);
    device_path_to_dos_path(&device_path).ok()
}

/// Convert a Windows device path to a DOS path
#[cfg(windows)]
fn device_path_to_dos_path(device_path: &str) -> anyhow::Result<std::path::PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetLogicalDriveStringsW, QueryDosDeviceW};

    let mut buffer = [0u16; 4096];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buffer)) };
    if len == 0 {
        return Err(anyhow::anyhow!("GetLogicalDriveStringsW failed"));
    }

    let drives_str = String::from_utf16_lossy(&buffer[..len as usize]);
    let drives: Vec<&str> = drives_str.split('\0').filter(|s| !s.is_empty()).collect();

    for drive in drives {
        // QueryDosDeviceW expects drive letter without trailing backslash (e.g., "C:" not "C:\\")
        let drive_letter = drive.trim_end_matches('\\');
        let mut target = [0u16; 260]; // MAX_PATH
        let drive_wide: Vec<u16> = drive_letter.encode_utf16().chain(Some(0)).collect();
        let result = unsafe {
            QueryDosDeviceW(windows::core::PCWSTR(drive_wide.as_ptr()), Some(&mut target))
        };
        if result > 0 {
            // QueryDosDeviceW returns length including null terminator. Trim nulls.
            let device_prefix = String::from_utf16_lossy(&target[..result as usize]).trim_end_matches('\0').to_string();
            if device_path.starts_with(&device_prefix) {
                let rest = &device_path[device_prefix.len()..];
                let dos_path = format!("{}{}", drive_letter, rest);
                return Ok(std::path::PathBuf::from(dos_path));
            }
        }
    }

    Err(anyhow::anyhow!("no matching drive found"))
}

/// Returns the full executable path for the given PID (stub for non-Windows).
#[cfg(not(windows))]
pub fn exe_path(_pid: u32) -> Option<std::path::PathBuf> {
    None
}
