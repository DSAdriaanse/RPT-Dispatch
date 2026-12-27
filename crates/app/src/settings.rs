//! Saved settings. Passwords are never written here; they go to the system
//! keychain.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub node: String,
    pub remember_password: bool,
    pub mic: Option<String>,
    pub speaker: Option<String>,
    pub volume: f32,
    pub high_contrast: bool,
    pub always_on_top: bool,
    pub diagnostic_log: bool,
    pub nodes: BTreeMap<String, NodeSettings>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeSettings {
    pub name: String,
    pub timeout_s: u64,
    /// The repeater has `guilinkdefault = 0`, so busy follows real traffic and
    /// the app plays the courtesy tone.
    pub accurate_busy: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            host: String::new(),
            port: 4569,
            user: String::new(),
            node: String::new(),
            remember_password: true,
            mic: None,
            speaker: None,
            volume: 1.0,
            high_contrast: false,
            always_on_top: false,
            diagnostic_log: false,
            nodes: BTreeMap::new(),
        }
    }
}

impl Default for NodeSettings {
    fn default() -> Self {
        NodeSettings { name: String::new(), timeout_s: 180, accurate_busy: false }
    }
}

/// The folder for settings and logs.
pub fn folder() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "ASL Dispatch").map(|d| d.config_dir().to_path_buf())
}

impl Settings {
    /// The settings, and a warning if a file exists but cannot be used.
    pub fn load() -> (Settings, Option<String>) {
        let Some(path) = folder().map(|f| f.join("settings.json")) else {
            return (Settings::default(), None);
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(settings) => (settings, None),
                Err(e) => (Settings::default(), Some(format!("Settings file ignored: {e}"))),
            },
            Err(_) => (Settings::default(), None),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let folder = folder().ok_or("no settings folder")?;
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(folder.join("settings.json"), text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_or_partial_files_load_with_defaults() {
        let s: Settings = serde_json::from_str(r#"{"host":"h","nodes":{"408":{"name":"x"}}}"#).unwrap();
        assert_eq!(s.port, 4569);
        assert_eq!(s.nodes["408"].timeout_s, 180);
    }
}
