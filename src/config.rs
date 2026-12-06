use serde::{Deserialize, Serialize};

/// Persisted application settings.
#[derive(Serialize, Deserialize, Clone)]
pub struct AppConfig {
    pub download_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            download_dir: "downloads".to_string(),
        }
    }
}

impl AppConfig {
    /// Load settings from `config.json`, falling back to defaults on any error.
    pub fn load() -> Self {
        std::fs::read_to_string("config.json")
            .and_then(|data| {
                serde_json::from_str(&data)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            })
            .unwrap_or_default()
    }

    /// Persist settings to `config.json`, ignoring write errors.
    pub fn save(&self) {
        if let Ok(data) = serde_json::to_string(self) {
            let _ = std::fs::write("config.json", data);
        }
    }
}
