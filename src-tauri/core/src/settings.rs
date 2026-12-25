//! What used to be environment variables. Stored as JSON in the app data directory.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub max_concurrent: usize,
    pub min_free_gb: f64,
    /// e.g. "en" or "en,es"; empty means no subtitles
    pub sub_langs: String,
    pub fragments: u32,
    pub close_to_tray: bool,
    pub notifications: bool,
    /// use a GPU encoder for MP4/MKV when one works
    pub hardware: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_concurrent: 3, min_free_gb: 5.0, sub_langs: String::new(), fragments: 10, close_to_tray: true, notifications: true, hardware: true }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Self>(&s).ok()).unwrap_or_default().clamped()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn clamped(mut self) -> Self {
        self.max_concurrent = self.max_concurrent.clamp(1, 10);
        self.fragments = self.fragments.clamp(1, 32);
        self.min_free_gb = self.min_free_gb.max(0.0);
        self.sub_langs = self.sub_langs.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(",");
        self
    }
}
