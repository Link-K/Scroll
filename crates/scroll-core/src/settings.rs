use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub language: String,
    pub theme: ThemePreference,
    pub font_size: f32,
    pub content_width: f32,
    pub autosave_ms: u64,
    pub last_workspace: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_string(),
            theme: ThemePreference::System,
            font_size: 17.0,
            content_width: 760.0,
            autosave_ms: 600,
            last_workspace: None,
        }
    }
}

impl Settings {
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|directory| directory.join("Scroll").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::default_path() else {
            return Self::default();
        };
        Self::load_from(path)
    }

    pub fn load_from(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let Some(path) = Self::default_path() else {
            anyhow::bail!("no configuration directory available");
        };
        self.save_to(path)
    }

    pub fn save_to(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_settings_at_an_injected_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("settings.json");
        let settings = Settings {
            language: "en-US".to_string(),
            font_size: 21.0,
            last_workspace: Some(directory.path().join("notes")),
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();

        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.language, "en-US");
        assert_eq!(loaded.font_size, 21.0);
        assert_eq!(loaded.last_workspace, settings.last_workspace);
    }

    #[test]
    fn missing_settings_file_falls_back_to_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let loaded = Settings::load_from(directory.path().join("missing.json"));
        assert_eq!(loaded.language, Settings::default().language);
        assert_eq!(loaded.theme, ThemePreference::System);
    }
}
