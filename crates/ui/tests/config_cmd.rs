use gameboost_core::config::{Config, GameProfile, Settings};
use std::collections::{BTreeMap, BTreeSet};
use tempfile::NamedTempFile;

// Import the pure logic functions we'll implement
use gameboost_ui::config_cmd::{
    add_game_in_config, get_config_dto, remove_game_in_config, save_config_dto, set_game_tiers_in_config,
};

/// Helper to create a minimal valid Config for testing
fn test_config() -> Config {
    Config {
        games: vec![GameProfile {
            name: "test_game".to_string(),
            exes: vec!["test_game.exe".to_string()],
            enabled_tiers: BTreeSet::from(["cpu_priority".to_string()]),
            tier_settings: BTreeMap::new(),
        }],
        settings: Settings {
            background_processes: vec!["bg1.exe".to_string()],
            suspended_processes: vec!["sp1.exe".to_string()],
            stopped_services: vec!["svc1".to_string()],
        },
    }
}

#[test]
fn get_config_dto_roundtrips_through_config() {
    let mut config = test_config();
    // Add some extra fields that UI doesn't show
    config.settings.background_processes.push("extra_bg.exe".to_string());
    config.games[0].tier_settings.insert(
        "cpu_affinity".to_string(),
        serde_json::json!({ "reserved_cores": [0, 1] }),
    );

    let temp = NamedTempFile::new().unwrap();
    config.save(temp.path()).unwrap();

    let dto = get_config_dto(temp.path().to_str().unwrap()).unwrap();

    // ConfigDto = Config, so all fields should be preserved
    assert_eq!(dto.games.len(), 1);
    assert_eq!(dto.games[0].name, "test_game");
    assert_eq!(dto.settings.background_processes.len(), 2); // original + extra
    assert!(dto.settings.background_processes.contains(&"extra_bg.exe".to_string()));
    assert_eq!(dto.settings.suspended_processes.len(), 1);
    assert_eq!(dto.settings.stopped_services.len(), 1);
    // tier_settings should be preserved
    assert!(dto.games[0].tier_settings.contains_key("cpu_affinity"));
}

#[test]
fn save_config_dto_preserves_unseen_fields() {
    let mut config = test_config();
    // Add fields that UI doesn't show
    config.settings.background_processes.push("hidden_bg.exe".to_string());
    config.settings.suspended_processes.push("hidden_sp.exe".to_string());
    config.settings.stopped_services.push("hidden_svc".to_string());
    config.games[0].tier_settings.insert(
        "cpu_affinity".to_string(),
        serde_json::json!({ "reserved_cores": [2, 3] }),
    );

    let temp = NamedTempFile::new().unwrap();
    config.save(temp.path()).unwrap();

    // Load, modify only games[0].name via DTO, save back
    let mut dto = get_config_dto(temp.path().to_str().unwrap()).unwrap();
    dto.games[0].name = "renamed_game".to_string();

    save_config_dto(temp.path().to_str().unwrap(), dto).unwrap();

    // Reload and verify unseen fields preserved
    let reloaded = Config::load(temp.path()).unwrap();
    assert_eq!(reloaded.games[0].name, "renamed_game");
    assert_eq!(reloaded.settings.background_processes.len(), 2);
    assert!(reloaded.settings.background_processes.contains(&"hidden_bg.exe".to_string()));
    assert_eq!(reloaded.settings.suspended_processes.len(), 2);
    assert!(reloaded.settings.suspended_processes.contains(&"hidden_sp.exe".to_string()));
    assert_eq!(reloaded.settings.stopped_services.len(), 2);
    assert!(reloaded.settings.stopped_services.contains(&"hidden_svc".to_string()));
    // tier_settings of the game should be preserved
    assert!(reloaded.games[0].tier_settings.contains_key("cpu_affinity"));
    let reserved = reloaded.games[0].tier_settings["cpu_affinity"]
        .get("reserved_cores")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(reserved.len(), 2);
}

#[test]
fn add_game_in_config_basename_lowercase() {
    let mut config = Config::default();
    let exe_path = r"C:\Games\MyGame\MyGame.exe";

    let name = add_game_in_config(&mut config, exe_path).unwrap();

    assert_eq!(name, "mygame");
    assert_eq!(config.games.len(), 1);
    assert_eq!(config.games[0].name, "mygame");
    assert_eq!(config.games[0].exes, vec!["mygame.exe"]);
    assert!(config.games[0].enabled_tiers.is_empty());
    assert!(config.games[0].tier_settings.is_empty());
}

#[test]
fn add_game_in_config_rejects_duplicate_exe() {
    let mut config = Config::default();
    let exe_path = r"C:\Games\MyGame\MyGame.exe";

    add_game_in_config(&mut config, exe_path).unwrap();
    let result = add_game_in_config(&mut config, exe_path);

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("duplicate") || err.contains("already exists"));
}

#[test]
fn add_game_in_config_rejects_duplicate_basename_different_path() {
    let mut config = Config::default();
    add_game_in_config(&mut config, r"C:\Games\MyGame\MyGame.exe").unwrap();

    // Different path, same basename -> should reject
    let result = add_game_in_config(&mut config, r"D:\Other\MyGame.exe");

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("duplicate") || err.contains("already exists"));
}

#[test]
fn remove_game_in_config_removes_by_name() {
    let mut config = test_config();
    assert_eq!(config.games.len(), 1);

    let dto = remove_game_in_config(&mut config, "test_game").unwrap();

    assert_eq!(config.games.len(), 0);
    assert_eq!(dto.games.len(), 0);
}

#[test]
fn remove_game_in_config_errors_on_missing() {
    let mut config = test_config();

    let result = remove_game_in_config(&mut config, "nonexistent");

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("not found") || err.contains("missing"));
}

#[test]
fn set_game_tiers_in_config_validates_tier_ids() {
    let mut config = test_config();

    // Valid tier
    let result = set_game_tiers_in_config(&mut config, "test_game", vec!["cpu_priority".to_string()], None);
    assert!(result.is_ok());

    // Invalid tier
    let result = set_game_tiers_in_config(&mut config, "test_game", vec!["not_a_real_tier".to_string()], None);
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("unknown tier") || err.contains("invalid tier"));
}

#[test]
fn set_game_tiers_in_config_sets_enabled_tiers() {
    let mut config = test_config();
    config.games[0].enabled_tiers.clear();

    set_game_tiers_in_config(&mut config, "test_game", vec!["cpu_priority".to_string(), "cpu_ecoqos".to_string()], None).unwrap();

    let tiers: BTreeSet<_> = config.games[0].enabled_tiers.iter().cloned().collect();
    assert_eq!(tiers, BTreeSet::from(["cpu_priority".to_string(), "cpu_ecoqos".to_string()]));
}

#[test]
fn set_game_tiers_in_config_reserved_cores_sets_cpu_affinity_setting() {
    let mut config = test_config();
    config.games[0].enabled_tiers.insert("cpu_affinity".to_string());

    set_game_tiers_in_config(
        &mut config,
        "test_game",
        vec!["cpu_affinity".to_string()],
        Some(vec![0, 1, 2]),
    ).unwrap();

    let affinity = config.games[0].tier_settings.get("cpu_affinity").unwrap();
    let reserved = affinity.get("reserved_cores").and_then(|v| v.as_array()).unwrap();
    assert_eq!(reserved.len(), 3);
    assert_eq!(reserved[0].as_u64().unwrap(), 0);
    assert_eq!(reserved[1].as_u64().unwrap(), 1);
    assert_eq!(reserved[2].as_u64().unwrap(), 2);
}

#[test]
fn set_game_tiers_in_config_empty_reserved_cores_removes_cpu_affinity_key() {
    let mut config = test_config();
    config.games[0].enabled_tiers.insert("cpu_affinity".to_string());
    config.games[0].tier_settings.insert(
        "cpu_affinity".to_string(),
        serde_json::json!({ "reserved_cores": [0, 1] }),
    );

    // Empty list -> remove the key
    set_game_tiers_in_config(
        &mut config,
        "test_game",
        vec!["cpu_affinity".to_string()],
        Some(vec![]),
    ).unwrap();

    assert!(!config.games[0].tier_settings.contains_key("cpu_affinity"));
}

#[test]
fn set_game_tiers_in_config_none_reserved_cores_leaves_tier_settings_untouched() {
    let mut config = test_config();
    config.games[0].enabled_tiers.insert("cpu_affinity".to_string());
    config.games[0].tier_settings.insert(
        "cpu_affinity".to_string(),
        serde_json::json!({ "reserved_cores": [0, 1] }),
    );

    // None -> leave tier_settings untouched
    set_game_tiers_in_config(
        &mut config,
        "test_game",
        vec!["cpu_affinity".to_string()],
        None,
    ).unwrap();

    assert!(config.games[0].tier_settings.contains_key("cpu_affinity"));
    let reserved = config.games[0].tier_settings["cpu_affinity"]
        .get("reserved_cores")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(reserved.len(), 2);
}

#[test]
fn set_game_tiers_in_config_errors_on_missing_game() {
    let mut config = test_config();

    let result = set_game_tiers_in_config(&mut config, "nonexistent", vec!["cpu_priority".to_string()], None);

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("not found") || err.contains("missing"));
}

#[test]
fn list_tiers_returns_all_optimizer_ids() {
    let tiers = gameboost_ui::config_cmd::list_tiers_dto();

    // Should have at least the 18 known tier IDs
    assert!(tiers.len() >= 18, "Expected at least 18 tiers, got {}", tiers.len());

    // Check specific known tier IDs exist
    let tier_ids: Vec<_> = tiers.iter().map(|t| t.id.as_str()).collect();
    assert!(tier_ids.contains(&"cpu_priority"));
    assert!(tier_ids.contains(&"cpu_ecoqos"));
    assert!(tier_ids.contains(&"cpu_affinity"));
    assert!(tier_ids.contains(&"cpu_core_parking"));
    assert!(tier_ids.contains(&"cpu_priority_bg"));
    assert!(tier_ids.contains(&"cpu_ecoqos_bg"));
    assert!(tier_ids.contains(&"gpu_preference"));
    assert!(tier_ids.contains(&"nvidia_lock_clocks"));
    assert!(tier_ids.contains(&"power_plan"));
    assert!(tier_ids.contains(&"ram_memcompress"));
    assert!(tier_ids.contains(&"ram_standby"));
    assert!(tier_ids.contains(&"ram_trim"));
    assert!(tier_ids.contains(&"registry_tweaks"));
    assert!(tier_ids.contains(&"sys_gamedvr"));
    assert!(tier_ids.contains(&"sys_mmcss"));
    assert!(tier_ids.contains(&"sys_services"));
    assert!(tier_ids.contains(&"sys_suspend_bg"));
    assert!(tier_ids.contains(&"timer_resolution"));

    // All tiers should have supported field (bool)
    for tier in &tiers {
        // Just verify the field exists and is a bool - we can't assert specific values
        // as they depend on the test environment (e.g., nvidia-smi presence, elevation)
        let _ = tier.supported;
    }
}

#[test]
fn list_tiers_supported_field_is_bool() {
    let tiers = gameboost_ui::config_cmd::list_tiers_dto();
    for tier in tiers {
        // This test just ensures the struct serializes correctly with a bool
        let json = serde_json::to_value(&tier).unwrap();
        assert!(json.get("supported").unwrap().is_boolean());
        assert!(json.get("id").unwrap().is_string());
    }
}

#[test]
fn get_config_dto_missing_file_returns_default_not_error() {
    // A config file that does not exist must NOT be an error: the UI must render
    // an empty list and add_game must create the file on first write.
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nonexistent.toml");
    let path_str = missing.to_str().unwrap();

    let cfg = get_config_dto(path_str).expect("missing file must return default config");
    assert!(cfg.games.is_empty());

    // add flow on top of the default must create the file
    let mut cfg = get_config_dto(path_str).unwrap();
    let name = add_game_in_config(&mut cfg, r"C:\Games\MyGame.exe").unwrap();
    assert_eq!(name, "mygame");
    save_config_dto(path_str, cfg).expect("first save must create the file");
    assert!(missing.exists());

    // and re-reading gives the persisted game back
    let cfg2 = get_config_dto(path_str).unwrap();
    assert_eq!(cfg2.games.len(), 1);
    assert_eq!(cfg2.games[0].name, "mygame");
}

#[test]
fn process_filter_keeps_only_user_exe_processes() {
    use gameboost_ui::config_cmd::process_passes_filter;

    // games pass
    assert!(process_passes_filter("cyberpunk2077.exe", r"C:\Games\Cyberpunk2077\bin\x64\Cyberpunk2077.exe"));
    assert!(process_passes_filter("mygame.exe", r"D:\MyGame.exe"));

    // non-exe rejected
    assert!(!process_passes_filter("notepad", r"C:\Windows\notepad.exe"));

    // our own tooling rejected
    assert!(!process_passes_filter("gameboost-ui.exe", r"D:\WaE\target\release\gameboost-ui.exe"));
    assert!(!process_passes_filter("gameboost-daemon.exe", r"D:\WaE\target\release\gameboost-daemon.exe"));

    // system processes rejected
    assert!(!process_passes_filter("svchost.exe", r"C:\Windows\System32\svchost.exe"));
    assert!(!process_passes_filter("lsass.exe", r"C:\Windows\System32\lsass.exe"));
    assert!(!process_passes_filter("explorer.exe", r"C:\Windows\explorer.exe"));

    // empty exe path rejected (access-denied processes)
    assert!(!process_passes_filter("mystery.exe", ""));
}
