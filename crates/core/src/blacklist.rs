use std::path::Path;

/// Returns the list of protected process names (basenames, case-insensitive match).
/// Includes system pseudo-process names without extensions (system, registry, memory compression, memory, idle).
pub fn protected_names() -> &'static [&'static str] {
    &[
        "csrss.exe",
        "wininit.exe",
        "winlogon.exe",
        "services.exe",
        "lsass.exe",
        "smss.exe",
        "svchost.exe",
        "dwm.exe",
        "audiodg.exe",
        "system",
        "registry",
        "memory compression",
        "explorer.exe",
        "taskhostw.exe",
        "fontdrvhost.exe",
        "sihost.exe",
        "securityhealthservice.exe",
        "msmpeng.exe",
        "memory",
        "idle",
    ]
}

/// Checks if a process name (or full path) is in the protected list.
/// Matching is case-insensitive and uses basename only for paths.
pub fn is_protected(exe_name: &str) -> bool {
    let basename = Path::new(exe_name)
        .components()
        .next_back()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or(exe_name);

    protected_names()
        .iter()
        .any(|name| name.eq_ignore_ascii_case(basename))
}
