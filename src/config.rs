//! Persistent JSON configuration stored in `%APPDATA%\LiteCleaner\config.json`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Light,
    Dark,
    System,
}

impl Default for ThemeMode {
    fn default() -> Self {
        ThemeMode::System
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Selected Custom Clean item IDs.
    pub clean_selected: BTreeSet<String>,
    /// Selected Registry Cleaner category IDs.
    pub registry_categories: BTreeSet<String>,
    /// Registry exclusions (full `HIVE\SubKey|ValueName` or `HIVE\SubKey`).
    pub registry_exclusions: BTreeSet<String>,
    /// Skip confirmation prompt when clicking "Run Cleaner".
    pub skip_clean_confirm: bool,
    /// Skip prompt to close running apps before Custom Clean.
    pub skip_close_prompt: bool,
    /// Prompt to back up registry before fixing issues.
    pub prompt_registry_backup: bool,
    /// Show system components & updates in Uninstall Manager.
    pub show_system_components: bool,
    /// UI color theme mode (Light / Dark / System).
    pub theme_mode: ThemeMode,
    /// User-added custom files and folders cleaned by `win.adv.custom_paths`.
    pub custom_paths: Vec<String>,
    /// Files and folders excluded from Custom Clean.
    pub exclude_paths: Vec<String>,
    /// Domains whose cookies should be preserved (safely skips wiping cookie DBs when set).
    pub cookies_to_keep: Vec<String>,
    /// Overwrite deleted files with zeros before unlinking (1-pass secure deletion).
    pub secure_delete: bool,
    /// Show Windows Store (UWP/AppX) apps in Uninstall Manager.
    pub show_store_apps: bool,
    /// Schema version for migrating new default-checked rules.
    pub config_version: u32,
    /// Whether config was already initialized with defaults.
    pub initialized: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            clean_selected: BTreeSet::new(),
            registry_categories: BTreeSet::new(),
            registry_exclusions: BTreeSet::new(),
            skip_clean_confirm: false,
            skip_close_prompt: false,
            prompt_registry_backup: true,
            show_system_components: false,
            theme_mode: ThemeMode::System,
            custom_paths: Vec::new(),
            exclude_paths: Vec::new(),
            cookies_to_keep: Vec::new(),
            secure_delete: false,
            show_store_apps: false,
            config_version: 0,
            initialized: false,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("LiteCleaner").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(&path, json);
        }
    }

    #[cfg(test)]
    pub fn is_excluded(&self, key_id: &str) -> bool {
        let needle = key_id.to_ascii_lowercase();
        self.registry_exclusions
            .iter()
            .any(|e| e.to_ascii_lowercase() == needle)
    }

    pub fn add_exclusion(&mut self, key_id: String) {
        self.registry_exclusions.insert(key_id);
        self.save();
    }

    pub fn remove_exclusion(&mut self, key_id: &str) {
        self.registry_exclusions.remove(key_id);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exclusion_case_insensitive() {
        let mut cfg = AppConfig::default();
        cfg.registry_exclusions
            .insert("HKLM\\Software\\Example|Foo".to_string());
        assert!(cfg.is_excluded("hklm\\software\\example|foo"));
        assert!(!cfg.is_excluded("HKLM\\Software\\Other|Bar"));
    }
}
