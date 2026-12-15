use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Rolling temp cache max size in MB (default: 4096 MB = 4 GB)
    pub max_cache_mb: u64,
    /// Automatically copy trimmed/grabbed clip file to clipboard on completion
    pub insta_copy_on_grab: bool,
    /// Max preview stream height for zero-lag scrubbing (720 = fast, 1080 = sharp)
    pub preview_max_height: u32,
    /// Optional Pexels API key for extra 4K royalty-free stock footage
    pub pexels_api_key: Option<String>,
    /// Optional Pixabay API key
    pub pixabay_api_key: Option<String>,
    /// Priority YouTube creator handles/keywords boosted in scoring
    pub priority_creators: Vec<String>,
    /// Enabled providers
    pub enabled_providers: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            max_cache_mb: 4096,
            insta_copy_on_grab: true,
            preview_max_height: 720,
            pexels_api_key: None,
            pixabay_api_key: None,
            priority_creators: vec![
                "NIKOAED".into(),
                "NO7AM".into(),
                "RoninFX".into(),
                "Ninja FTBL".into(),
                "Visual Scene Packs".into(),
                "411 Scenepacks".into(),
                "Twixtor".into(),
                "Scenepack".into(),
                "Logoless".into(),
                "Pradumna".into(),
                "Motion Forge".into(),
                "Woyshnis Media".into(),
                "Hartnett Media".into(),
                "LifeThroughOptics".into(),
            ],
            enabled_providers: vec![
                "youtube".into(),
                "editpacks".into(),
                "sakugabooru".into(),
                "scenepacks".into(),
                "animeclipsraw".into(),
                "clipcafe".into(),
                "pradumnafx".into(),
                "dailymotion".into(),
                "peertube".into(),
                "archive".into(),
            ],
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("clipforge")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn cache_dir() -> PathBuf {
        dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("clipforge")
    }

    pub fn clips_cache_dir() -> PathBuf {
        Self::cache_dir().join("clips")
    }

    pub fn pinned_clips_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| Self::cache_dir())
            .join("clipforge")
            .join("pinned")
    }

    pub fn thumbs_cache_dir() -> PathBuf {
        Self::cache_dir().join("thumbs")
    }

    pub fn db_path() -> PathBuf {
        Self::cache_dir().join("clipforge.db")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(cfg) = toml::from_str::<AppConfig>(&raw) {
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(Self::config_path(), text).map_err(|e| e.to_string())
    }

    pub fn provider_enabled(&self, id: &str) -> bool {
        self.enabled_providers.iter().any(|p| p == id)
    }
}
