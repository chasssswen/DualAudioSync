use std::fs;
use std::path::PathBuf;

use audio_wasapi::RenderMode;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTarget {
    pub device_id: String,
    pub mode: RenderMode,
    pub volume: f32,
    pub muted: bool,
    pub target_buffer_ms: f32,
    pub delay_comp_ms: f32,
    pub clock_sync_enabled: bool,
}

impl Default for SavedTarget {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            mode: RenderMode::LowLatencyShared,
            volume: 1.0,
            muted: false,
            target_buffer_ms: 4.5,
            delay_comp_ms: 0.0,
            clock_sync_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub source_device_id: String,
    pub enable_low_latency_pacer: bool,
    pub targets: Vec<SavedTarget>,
    /// Automatically turn on sync output when the app launches.
    pub auto_start_sync: bool,
    /// Clicking the window close button hides to the tray instead of quitting.
    pub close_to_tray: bool,
    /// Show virtual sound cards (Voicemeeter, Steam Streaming, ...) in device pickers.
    pub show_virtual_devices: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            source_device_id: String::new(),
            enable_low_latency_pacer: true,
            targets: vec![SavedTarget::default()],
            auto_start_sync: false,
            close_to_tray: true,
            show_virtual_devices: false,
        }
    }
}

impl AppConfig {
    fn config_path() -> Option<PathBuf> {
        let proj = ProjectDirs::from("com", "DualAudioSync", "DualAudioSync")?;
        Some(proj.config_dir().join("config.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = fs::write(&path, text);
        }
    }
}
