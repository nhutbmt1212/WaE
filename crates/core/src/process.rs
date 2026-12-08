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
