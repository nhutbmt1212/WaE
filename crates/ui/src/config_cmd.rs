//! Config CRUD commands — pure logic functions testable without Tauri.

use gameboost_core::config::{Config, GameProfile};
use gameboost_core::registry_map::all_optimizers;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// DTO for config serialization — same as Config since GameProfile already carries exes.
pub type ConfigDto = Config;

/// Tier info for frontend display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierInfo {
    pub id: String,
    pub supported: bool,
}

/// Get all tier IDs from the optimizer registry with support status (pure logic).
pub fn list_tiers_dto() -> Vec<TierInfo> {
    all_optimizers()
        .into_iter()
        .map(|o| TierInfo {
            id: o.id().to_string(),
            supported: o.is_supported(),
        })
        .collect()
}

/// Get all valid tier IDs from the optimizer registry.
fn valid_tier_ids() -> BTreeSet<String> {
    all_optimizers()
        .into_iter()
        .map(|o| o.id().to_string())
        .collect()
}

/// Load config from path, returning ConfigDto (== Config).
/// A missing file is NOT an error: returns Config::default() so the UI renders
/// and add_game/save create the file on first write (plan: create default config
/// on first use).
pub fn get_config_dto(path: &str) -> Result<ConfigDto, String> {
    let path = Path::new(path);
    if !path.exists() {
        return Ok(Config::default());
    }
    Config::load(path).map_err(|e| e.to_string())
}

/// Save ConfigDto to path, round-tripping through Config to preserve unseen fields.
pub fn save_config_dto(path: &str, config: ConfigDto) -> Result<(), String> {
    let path = Path::new(path);
    config.save(path).map_err(|e| e.to_string())
}

/// Add a game to config from exe path.
/// Name = exe basename without extension; exes = [basename.to_lowercase()].
/// Rejects if a game with that exe basename already exists.
pub fn add_game_in_config(config: &mut Config, exe_path: &str) -> Result<String, String> {
    let path = Path::new(exe_path);
    let file_name = path.file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid exe path")?;
    let basename = file_name.trim_end_matches(".exe").trim_end_matches(".EXE");
    let name = basename.to_lowercase();
    let exe_lower = format!("{}.exe", name);

    // Check for duplicate exe in any game
    for game in &config.games {
        if game.exes.iter().any(|e| e.eq_ignore_ascii_case(&exe_lower)) {
            return Err(format!("game with exe '{}' already exists", exe_lower));
        }
    }

    let profile = GameProfile {
        name: name.clone(),
        exes: vec![exe_lower],
        enabled_tiers: BTreeSet::new(),
        tier_settings: BTreeMap::new(),
    };
    config.games.push(profile);
    Ok(name)
}

/// Remove a game from config by name.
pub fn remove_game_in_config(config: &mut Config, name: &str) -> Result<ConfigDto, String> {
    let pos = config.games.iter().position(|g| g.name == name)
        .ok_or_else(|| format!("game '{}' not found", name))?;
    config.games.remove(pos);
    Ok(config.clone())
}

/// Set game tiers and optional reserved_cores for cpu_affinity.
/// Validates every tier ID against registry.
/// reserved_cores: Some(list) -> set tier_settings["cpu_affinity"]["reserved_cores"] = list
///                 Some(empty) -> remove cpu_affinity key from tier_settings
///                 None -> leave tier_settings untouched
pub fn set_game_tiers_in_config(
    config: &mut Config,
    name: &str,
    tiers: Vec<String>,
    reserved_cores: Option<Vec<usize>>,
) -> Result<ConfigDto, String> {
    let valid_ids = valid_tier_ids();

    // Validate all tier IDs
    for tier in &tiers {
        if !valid_ids.contains(tier) {
            return Err(format!("unknown tier id: {}", tier));
        }
    }

    let game = config.games.iter_mut()
        .find(|g| g.name == name)
        .ok_or_else(|| format!("game '{}' not found", name))?;

    game.enabled_tiers = tiers.into_iter().collect();

    match reserved_cores {
        Some(list) if list.is_empty() => {
            // Empty list -> remove cpu_affinity key
            game.tier_settings.remove("cpu_affinity");
        }
        Some(list) => {
            // Non-empty list -> set reserved_cores
            let mut map = Map::new();
            map.insert("reserved_cores".to_string(), Value::Array(
                list.into_iter().map(|v| Value::Number(v.into())).collect()
            ));
            game.tier_settings.insert("cpu_affinity".to_string(), Value::Object(map));
        }
        None => {
            // None -> leave tier_settings untouched
        }
    }

    Ok(config.clone())
}

#[cfg(test)]
mod tests {
    // Tests are in tests/config_cmd.rs
}

/// Tauri command: get config from path.
#[tauri::command]
pub fn get_config(path: String) -> Result<ConfigDto, String> {
    get_config_dto(&path)
}

/// Tauri command: save config to path.
#[tauri::command]
pub fn save_config(path: String, config: ConfigDto) -> Result<(), String> {
    save_config_dto(&path, config)
}

/// Tauri command: add game from exe path.
#[tauri::command]
pub fn add_game(path: String, exe_path: String) -> Result<ConfigDto, String> {
    let mut config = get_config_dto(&path)?;
    add_game_in_config(&mut config, &exe_path)?;
    save_config_dto(&path, config.clone())?;
    Ok(config)
}

/// Tauri command: remove game by name.
#[tauri::command]
pub fn remove_game(path: String, name: String) -> Result<ConfigDto, String> {
    let mut config = get_config_dto(&path)?;
    let dto = remove_game_in_config(&mut config, &name)?;
    save_config_dto(&path, config.clone())?;
    Ok(dto)
}

/// Tauri command: set game tiers and optional reserved_cores.
#[tauri::command]
pub fn set_game_tiers(
    path: String,
    name: String,
    tiers: Vec<String>,
    reserved_cores: Option<Vec<usize>>,
) -> Result<ConfigDto, String> {
    let mut config = get_config_dto(&path)?;
    let dto = set_game_tiers_in_config(&mut config, &name, tiers, reserved_cores)?;
    save_config_dto(&path, config.clone())?;
    Ok(dto)
}

/// Tauri command: list all available tiers with support status.
#[tauri::command]
pub fn list_tiers() -> Vec<TierInfo> {
    list_tiers_dto()
}

/// A running process shown in the process picker (Task Manager style).
#[derive(Debug, Clone, Serialize)]
pub struct ProcessDto {
    pub pid: u32,
    pub name: String,
    pub exe: String,
}

/// List running processes with a window of interest: only .exe images,
/// excluding our own tool's processes (gameboost-ui / gameboost-daemon /
/// gameboostctl) and system-critical names the user would never game on.
/// Pure filter logic separated for testability.
pub fn process_passes_filter(name_lower: &str, exe: &str) -> bool {
    if !name_lower.ends_with(".exe") {
        return false;
    }
    const EXCLUDED: &[&str] = &[
        "gameboost-ui.exe",
        "gameboost-daemon.exe",
        "gameboostctl.exe",
        "conhost.exe",
        "cmd.exe",
        "dwm.exe",
        "explorer.exe",
        "registry.exe",
        "csrss.exe",
        "winlogon.exe",
        "services.exe",
        "lsass.exe",
        "smss.exe",
        "wininit.exe",
        "svchost.exe",
        "fontdrvhost.exe",
        "sihost.exe",
        "taskhostw.exe",
        "ctfmon.exe",
        "searchhost.exe",
        "shellexperiencehost.exe",
        "startmenuexperiencehost.exe",
        "textinputhost.exe",
        "runtimebroker.exe",
        "applicationframehost.exe",
        "systemsettings.exe",
        "msmpeng.exe",
        "securityhealthservice.exe",
        "securityhealthsystray.exe",
        "wudfhost.exe",
        "spoolsv.exe",
        "memory",
        "system",
        "system idle process",
        "wmiadap.exe",
        "wmiprvse.exe",
        "dllhost.exe",
        "audiodg.exe",
    ];
    !EXCLUDED.contains(&name_lower)
        && !exe.is_empty()
}

/// Tauri command: enumerate running processes for the Task-Manager-style picker.
#[tauri::command]
pub fn list_running_processes() -> Vec<ProcessDto> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        ProcessRefreshKind::new().with_exe(UpdateKind::Always),
    );

    let mut out: Vec<ProcessDto> = sys
        .processes()
        .values()
        .filter_map(|p| {
            let name = p.name().to_string_lossy().to_string();
            let exe = p
                .exe()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            if !process_passes_filter(&name.to_lowercase(), &exe) {
                return None;
            }
            Some(ProcessDto {
                pid: p.pid().as_u32(),
                name,
                exe,
            })
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out.dedup_by(|a, b| {
        a.exe.eq_ignore_ascii_case(&b.exe)
    });
    out
}

/// Tauri command: open a native file picker for a game .exe.
/// Runs the dialog from Rust so the frontend doesn't depend on the plugin's
/// injected JS API (window.__TAURI__.dialog was unreliable in the static build).
/// Returns None when the user cancels.
#[tauri::command]
pub fn pick_game_exe(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    app.dialog()
        .file()
        .add_filter("Executable", &["exe"])
        .pick_file(move |file_path| {
            let s = file_path.map(|p| p.to_string());
            let _ = tx.send(s);
        });
    // Sync command — runs on the command thread pool, blocking here is fine.
    rx.recv().map_err(|e| format!("dialog channel error: {e}"))
}
