use crate::optimizer::{ApplyCtx, Optimizer};
use crate::reg::{delete_value, read_sz, write_sz};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

/// Registry path for GPU preferences (HKCU-safe)
const GPU_PREFERENCE_KEY: &str = r"SOFTWARE\Microsoft\DirectX\UserGpuPreferences";
/// Value data for high-performance GPU preference
const GPU_PREFERENCE_VALUE: &str = "GpuPreference=2;";

/// Standard nvidia-smi locations to probe
const NVIDIA_SMI_PATHS: &[&str] = &[
    r"C:\Windows\System32\nvidia-smi.exe",
    r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe",
];

/// Optimizer for Windows GPU preference (DirectX UserGpuPreferences)
///
/// Sets `GpuPreference=2;` (high-performance GPU) for each executable in the game profile.
/// This tells Windows to prefer the discrete/high-performance GPU for these executables.
pub struct GpuPreferenceOptimizer;

impl Optimizer for GpuPreferenceOptimizer {
    fn id(&self) -> &'static str {
        "gpu_preference"
    }

    fn apply(&self, ctx: &ApplyCtx) -> Result<Value> {
        let mut values = serde_json::Map::new();

        for exe in &ctx.profile.exes {
            // Snapshot the current value before writing
            let old_value = read_sz(HKEY_CURRENT_USER, GPU_PREFERENCE_KEY, exe)
                .with_context(|| format!("Failed to read GPU preference for {exe}"))?;

            // Store old value in undo blob (null if absent)
            match old_value {
                Some(v) => {
                    values.insert(exe.clone(), json!(v));
                }
                None => {
                    values.insert(exe.clone(), Value::Null);
                }
            }

            // Write the GPU preference value
            write_sz(HKEY_CURRENT_USER, GPU_PREFERENCE_KEY, exe, GPU_PREFERENCE_VALUE)
                .with_context(|| format!("Failed to write GPU preference for {exe}"))?;
        }

        Ok(json!({ "values": values }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        let values = undo
            .get("values")
            .and_then(|v| v.as_object())
            .context("undo blob missing values object")?;

        for (exe, old_value) in values {
            if old_value.is_null() {
                // Value was absent before, delete it
                delete_value(HKEY_CURRENT_USER, GPU_PREFERENCE_KEY, exe)
                    .with_context(|| format!("Failed to delete GPU preference for {exe}"))?;
            } else if let Some(v) = old_value.as_str() {
                // Restore old value
                write_sz(HKEY_CURRENT_USER, GPU_PREFERENCE_KEY, exe, v)
                    .with_context(|| format!("Failed to restore GPU preference for {exe}"))?;
            }
        }

        Ok(())
    }
}

/// Optimizer for NVIDIA GPU clock locking
///
/// Locks GPU clocks to the maximum factory-specified graphics clock
/// using `nvidia-smi -lgc <max>,<max>`. Reverts with `nvidia-smi -rgc`.
pub struct NvidiaOptimizer {
    smi_path: Option<PathBuf>,
}

impl NvidiaOptimizer {
    /// Create a new NvidiaOptimizer, probing standard locations for nvidia-smi.exe
    pub fn new() -> Self {
        let smi_path = Self::probe_smi_path();
        Self { smi_path }
    }

    /// Create a new NvidiaOptimizer with an explicit nvidia-smi path (for testing)
    ///
    /// If `None` is provided, the optimizer will not be supported.
    /// If `Some(path)` is provided but the file doesn't exist, the optimizer will not be supported.
    pub fn with_smi_path(path: Option<PathBuf>) -> Self {
        let smi_path = path.filter(|p| p.exists());
        Self { smi_path }
    }

    /// Probe standard locations for nvidia-smi.exe
    fn probe_smi_path() -> Option<PathBuf> {
        for path in NVIDIA_SMI_PATHS {
            let p = PathBuf::from(path);
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    /// Run nvidia-smi with the given arguments and capture stdout
    fn run_smi(&self, args: &[&str]) -> Result<String> {
        let smi_path = self.smi_path.as_ref()
            .context("nvidia-smi not available")?;

        let output = Command::new(smi_path)
            .args(args)
            .output()
            .with_context(|| format!("Failed to spawn nvidia-smi with args: {:?}", args))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("nvidia-smi {:?} failed: {}", args, stderr.trim());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.trim().to_string())
    }

    /// Query the maximum graphics clock across all GPUs
    fn query_max_graphics_clock(&self) -> Result<u32> {
        let output = self.run_smi(&[
            "--query-gpu=clocks.max.graphics",
            "--format=csv,noheader,nounits",
        ])?;

        // Parse each line (one per GPU), take the maximum
        let mut max_clock = 0u32;
        for line in output.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let clock: u32 = line.parse()
                .with_context(|| format!("Failed to parse clock value: {}", line))?;
            if clock > max_clock {
                max_clock = clock;
            }
        }

        if max_clock == 0 {
            bail!("No GPU clocks found in nvidia-smi output");
        }

        Ok(max_clock)
    }
}

impl Default for NvidiaOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Optimizer for NvidiaOptimizer {
    fn id(&self) -> &'static str {
        "nvidia_lock_clocks"
    }

    fn is_supported(&self) -> bool {
        self.smi_path.is_some()
    }

    fn apply(&self, _ctx: &ApplyCtx) -> Result<Value> {
        if !self.is_supported() {
            bail!("NVIDIA optimizer not supported: nvidia-smi not found at standard locations");
        }

        // Query the maximum factory graphics clock
        let max_clock = self.query_max_graphics_clock()?;

        // Lock clocks to the maximum (factory spec, no overclocking)
        self.run_smi(&["-lgc", &format!("{max_clock},{max_clock}")])
            .with_context(|| format!("Failed to lock GPU clocks to {max_clock} MHz"))?;

        Ok(json!({
            "smi_path": self.smi_path.as_ref().unwrap().display().to_string(),
            "locked_max": max_clock,
        }))
    }

    fn revert(&self, undo: &Value) -> Result<()> {
        // Verify the undo blob has the expected structure
        let _smi_path = undo
            .get("smi_path")
            .and_then(|v| v.as_str())
            .context("undo blob missing smi_path")?;

        let _locked_max = undo
            .get("locked_max")
            .and_then(|v| v.as_u64())
            .context("undo blob missing locked_max")?;

        // Reset GPU clocks to default
        self.run_smi(&["-rgc"])
            .context("Failed to reset GPU clocks")?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_optimizer_default_probes_paths() {
        // This test just ensures the constructor doesn't panic
        let opt = NvidiaOptimizer::new();
        // is_supported depends on whether nvidia-smi exists on the test machine
        let _ = opt.is_supported();
    }

    #[test]
    fn nvidia_optimizer_with_smi_path_none() {
        let opt = NvidiaOptimizer::with_smi_path(None);
        assert!(!opt.is_supported());
        assert_eq!(opt.smi_path, None);
    }

    #[test]
    fn nvidia_optimizer_with_smi_path_nonexistent() {
        let opt = NvidiaOptimizer::with_smi_path(Some(PathBuf::from(r"C:\NonExistent\nvidia-smi.exe")));
        assert!(!opt.is_supported());
        assert_eq!(opt.smi_path, None);
    }
}
