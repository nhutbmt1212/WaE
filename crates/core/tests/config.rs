use gameboost_core::config::{Config, GameProfile, Settings};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::PathBuf;
use tempfile::NamedTempFile;
use serde_json::json;

#[test]
fn toml_round_trip_with_spaces_and_backslashes() {
    let config = Config {
        games: vec![GameProfile {
            name: "Test Game".to_string(),
            exes: vec!["C:\\Games\\My Game\\game.exe".to_string()],
            enabled_tiers: BTreeSet::new(),
            tier_settings: BTreeMap::new(),
        }],
        settings: Settings {
            background_processes: vec![],
            suspended_processes: vec![],
            stopped_services: vec![],
        },
    };

    let temp_file = NamedTempFile::new().unwrap();
    let path = temp_file.path().to_path_buf();

    config.save(&path).unwrap();
    let loaded = Config::load(&path).unwrap();

    assert_eq!(config, loaded);
}

#[test]
fn unknown_tier_id_is_kept() {
    let toml_content = r#"
[[games]]
name = "Test Game"
exes = ["game.exe"]
enabled_tiers = ["cpu_priority", "nonexistent_tier"]
tier_settings = {}

[settings]
background_processes = []
suspended_processes = []
stopped_services = []
"#;

    let temp_file = NamedTempFile::new().unwrap();
    std::fs::write(temp_file.path(), toml_content).unwrap();
    let loaded = Config::load(temp_file.path()).unwrap();

    assert_eq!(loaded.games.len(), 1);
    let tiers: Vec<_> = loaded.games[0].enabled_tiers.iter().cloned().collect();
    assert_eq!(tiers, vec!["cpu_priority".to_string(), "nonexistent_tier".to_string()]);
}

#[test]
fn empty_enabled_tiers_parses_to_empty_set() {
    let toml_content = r#"
[[games]]
name = "Test Game"
exes = ["game.exe"]
enabled_tiers = []
tier_settings = {}

[settings]
background_processes = []
suspended_processes = []
stopped_services = []
"#;

    let temp_file = NamedTempFile::new().unwrap();
    std::fs::write(temp_file.path(), toml_content).unwrap();
    let loaded = Config::load(temp_file.path()).unwrap();

    assert_eq!(loaded.games.len(), 1);
    assert!(loaded.games[0].enabled_tiers.is_empty());
}
