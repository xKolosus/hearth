//! Anvil's own settings, `~/.hearth/anvil.json`, kept apart from the desktop's config.json.

use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnvilSettings {
    /// The shared lock file (one line: "<holder> <ISO time> <what>"). While it exists, Anvil counts it as a held
    /// exclusive slot.
    #[serde(default)]
    pub external_lock: Option<PathBuf>,
    /// Repos whose `hearth run --build-lock` may write that file (Parrots master's pilot: only "hearth"). Empty:
    /// Anvil never writes it.
    #[serde(default)]
    pub write_lock_for: Vec<String>,
}

impl AnvilSettings {
    pub fn path(paths: &HearthPaths) -> PathBuf {
        paths.hearth_state_dir.join("anvil.json")
    }

    pub fn load(paths: &HearthPaths) -> Self {
        std::fs::read_to_string(Self::path(paths))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, paths: &HearthPaths) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&paths.hearth_state_dir).map_err(|e| e.to_string())?;
        std::fs::write(Self::path(paths), text).map_err(|e| e.to_string())
    }
}
