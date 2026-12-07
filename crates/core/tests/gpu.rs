use gameboost_core::optimizer::{ApplyCtx, Optimizer};
use gameboost_core::optimizers::gpu::{GpuPreferenceOptimizer, NvidiaOptimizer};
use gameboost_core::config::{GameProfile, Settings};
use gameboost_core::reg::{delete_value, read_sz, write_sz};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use std::path::PathBuf;

const GPU_PREF_TEST_ROOT: &str = r"SOFTWARE\Microsoft\DirectX\UserGpuPreferences";
/// The ONE test path pinned by the brief — ONLY used by gpu_preference_apply_writes_correct_value
const PINNED_EXE: &str = r"C:\Games\My Game\game.exe";
/// Unique paths for other tests to avoid parallel interference
const EXE_REVERT_ABSENT: &str = r"C:\Games\My Game Beta\game.exe";
const EXE_REVERT_EXISTING: &str = r"C:\Games\My Game Gamma\game.exe";

/// Clean up a test exe value
fn cleanup_exe(exe: &str) {
    let _ = delete_value(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, exe);
}

/// RAII guard to clean up on drop
struct GpuPrefTestGuard {
    exe_path: String,
}

impl GpuPrefTestGuard {
    fn new(exe: &str) -> Self {
        cleanup_exe(exe);
        Self { exe_path: exe.to_string() }
    }
}

impl Drop for GpuPrefTestGuard {
    fn drop(&mut self) {
        cleanup_exe(&self.exe_path);
    }
}

#[test]
fn gpu_preference_optimizer_id() {
    let opt = GpuPreferenceOptimizer;
    assert_eq!(opt.id(), "gpu_preference");
}

#[test]
fn gpu_preference_is_supported() {
    let opt = GpuPreferenceOptimizer;
    assert!(opt.is_supported());
}

#[test]
fn gpu_preference_apply_writes_correct_value() {
    let _guard = GpuPrefTestGuard::new(PINNED_EXE);

    let profile = GameProfile {
        exes: vec![PINNED_EXE.to_string()],
        ..Default::default()
    };
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let opt = GpuPreferenceOptimizer;
    let undo = opt.apply(&ctx).expect("apply should succeed");

    // Verify the value was written correctly
    let written = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, PINNED_EXE)
        .expect("read_sz should succeed");
    assert_eq!(written, Some("GpuPreference=2;".to_string()));

    // Verify undo blob structure
    let values = undo.get("values").and_then(|v| v.as_object())
        .expect("undo blob should have values object");
    let old_value = values.get(PINNED_EXE).expect("undo should contain the exe key");
    // Initially the value didn't exist, so it should be null
    assert!(old_value.is_null(), "old value should be null for non-existent value, got: {:?}", old_value);
}

#[test]
fn gpu_preference_revert_restores_absent_value() {
    let _guard = GpuPrefTestGuard::new(EXE_REVERT_ABSENT);

    let profile = GameProfile {
        exes: vec![EXE_REVERT_ABSENT.to_string()],
        ..Default::default()
    };
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let opt = GpuPreferenceOptimizer;
    let undo = opt.apply(&ctx).expect("apply should succeed");

    // Revert
    opt.revert(&undo).expect("revert should succeed");

    // Value should be deleted (absent)
    let after_revert = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, EXE_REVERT_ABSENT)
        .expect("read_sz should succeed");
    assert_eq!(after_revert, None, "value should be absent after revert");
}

#[test]
fn gpu_preference_revert_restores_existing_value() {
    let _guard = GpuPrefTestGuard::new(EXE_REVERT_EXISTING);

    // Pre-populate with an existing value
    let existing_value = "GpuPreference=1;";
    write_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, EXE_REVERT_EXISTING, existing_value)
        .expect("pre-write should succeed");

    let profile = GameProfile {
        exes: vec![EXE_REVERT_EXISTING.to_string()],
        ..Default::default()
    };
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let opt = GpuPreferenceOptimizer;
    let undo = opt.apply(&ctx).expect("apply should succeed");

    // Verify the value was overwritten
    let written = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, EXE_REVERT_EXISTING)
        .expect("read_sz should succeed");
    assert_eq!(written, Some("GpuPreference=2;".to_string()));

    // Verify undo blob captured the old value
    let values = undo.get("values").and_then(|v| v.as_object())
        .expect("undo blob should have values object");
    let old_value = values.get(EXE_REVERT_EXISTING).expect("undo should contain the exe key");
    assert_eq!(old_value.as_str(), Some(existing_value), "old value should be captured");

    // Revert
    opt.revert(&undo).expect("revert should succeed");

    // Original value should be restored
    let after_revert = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, EXE_REVERT_EXISTING)
        .expect("read_sz should succeed");
    assert_eq!(after_revert, Some(existing_value.to_string()), "original value should be restored");
}

#[test]
fn gpu_preference_multiple_exes() {
    let exe1 = r"C:\Games\Game1\game1.exe";
    let exe2 = r"C:\Games\Game2\game2.exe";
    let _guard1 = GpuPrefTestGuard::new(exe1);
    let _guard2 = GpuPrefTestGuard::new(exe2);

    let profile = GameProfile {
        exes: vec![exe1.to_string(), exe2.to_string()],
        ..Default::default()
    };
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let opt = GpuPreferenceOptimizer;
    let undo = opt.apply(&ctx).expect("apply should succeed");

    // Both values should be written
    let val1 = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, exe1).unwrap();
    let val2 = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, exe2).unwrap();
    assert_eq!(val1, Some("GpuPreference=2;".to_string()));
    assert_eq!(val2, Some("GpuPreference=2;".to_string()));

    // Undo blob should have both
    let values = undo.get("values").and_then(|v| v.as_object()).unwrap();
    assert!(values.contains_key(exe1));
    assert!(values.contains_key(exe2));

    // Revert both
    opt.revert(&undo).expect("revert should succeed");

    let after1 = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, exe1).unwrap();
    let after2 = read_sz(HKEY_CURRENT_USER, GPU_PREF_TEST_ROOT, exe2).unwrap();
    assert_eq!(after1, None);
    assert_eq!(after2, None);
}

#[test]
fn nvidia_optimizer_id() {
    let opt = NvidiaOptimizer::default();
    assert_eq!(opt.id(), "nvidia_lock_clocks");
}

#[test]
fn nvidia_optimizer_without_smi_is_not_supported() {
    let opt = NvidiaOptimizer::with_smi_path(None);
    assert!(!opt.is_supported(), "should not be supported when no nvidia-smi path provided");
}

#[test]
fn nvidia_optimizer_with_nonexistent_smi_is_not_supported() {
    let opt = NvidiaOptimizer::with_smi_path(Some(PathBuf::from(r"C:\NonExistent\nvidia-smi.exe")));
    assert!(!opt.is_supported(), "should not be supported when nvidia-smi doesn't exist");
}

#[test]
fn nvidia_optimizer_apply_errors_when_not_supported() {
    let opt = NvidiaOptimizer::with_smi_path(None);
    let profile = GameProfile::default();
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let result = opt.apply(&ctx);
    assert!(result.is_err(), "apply should error when not supported");
    let err_msg = result.unwrap_err().to_string();
    assert!(err_msg.contains("not supported") || err_msg.contains("nvidia-smi"),
        "error should mention not supported or nvidia-smi, got: {}", err_msg);
}

#[test]
fn nvidia_optimizer_with_nonexistent_path_apply_errors() {
    let opt = NvidiaOptimizer::with_smi_path(Some(PathBuf::from(r"C:\NonExistent\nvidia-smi.exe")));
    let profile = GameProfile::default();
    let ctx = ApplyCtx {
        game_pids: vec![],
        background_pids: vec![],
        profile: &profile,
        settings: &Settings::default(),
    };

    let result = opt.apply(&ctx);
    assert!(result.is_err(), "apply should error when nvidia-smi doesn't exist");
    let err_msg = result.unwrap_err().to_string();
    assert!(err_msg.contains("not supported") || err_msg.contains("nvidia-smi") || err_msg.contains("not found"),
        "error should mention issue, got: {}", err_msg);
}
