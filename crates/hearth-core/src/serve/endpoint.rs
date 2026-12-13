//! Where a running `hearth serve` listens: `~/.hearth/serve.json` holds its loopback port, its token and its pid.
//! The folder is private to the user (see `HearthDb::open`), so only the user's own processes can read the token.

use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

pub fn endpoint_path(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("serve.json")
}

impl Endpoint {
    pub fn read(paths: &HearthPaths) -> Option<Endpoint> {
        let text = std::fs::read_to_string(endpoint_path(paths)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write(&self, paths: &HearthPaths) -> Result<(), String> {
        let path = endpoint_path(paths);
        let tmp = path.with_extension("tmp");
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))
    }

    /// Removes the file if it is still this endpoint's (a newer serve may have replaced it).
    pub fn remove_if_mine(&self, paths: &HearthPaths) {
        if Endpoint::read(paths).as_ref() == Some(self) {
            let _ = std::fs::remove_file(endpoint_path(paths));
        }
    }
}
