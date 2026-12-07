use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub games: Vec<GameProfile>,
    pub settings: Settings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameProfile {
    pub name: String,
    pub exes: Vec<String>,
    pub enabled_tiers: BTreeSet<String>,
    pub tier_settings: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub background_processes: Vec<String>,
    pub suspended_processes: Vec<String>,
    pub stopped_services: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            games: Vec::new(),
            settings: Settings::default(),
        }
    }
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            exes: Vec::new(),
            enabled_tiers: BTreeSet::new(),
            tier_settings: BTreeMap::new(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            background_processes: Vec::new(),
            suspended_processes: Vec::new(),
            stopped_services: Vec::new(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config = toml::from_str(&content)?;
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let content = toml::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        Ok(())
    }
}