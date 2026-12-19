//! Anvil's own settings, `~/.hearth/anvil.json`, kept apart from the desktop's config.json.

use crate::mailbox::{AutoSwitch, DeliveryLimits};
use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How long serve keeps a hand-written build lock's hold after the file goes, by default.
pub const LOCK_HANDOFF_SECS: u32 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnvilSettings {
    /// The shared lock file (one line: "<holder> <ISO time> <what>"). While it exists, Anvil counts it as a held
    /// exclusive slot.
    #[serde(default)]
    pub external_lock: Option<PathBuf>,
    /// Repos whose `hearth run --build-lock` may write that file (Parrots master's pilot: only "hearth"). Empty:
    /// Anvil never writes it.
    #[serde(default)]
    pub write_lock_for: Vec<String>,
    /// Whether serve wakes idle sessions for their mail (`hearth mail auto on|off`). Off unless switched on.
    #[serde(default)]
    pub mail_auto: AutoSwitch,
    /// The waker's guards; any field left out takes its default.
    #[serde(default)]
    pub mail_limits: DeliveryLimits,
    /// Seconds serve keeps holding the machine after a build lock written by hand disappears, so a session waiting
    /// on that file by hand can take it before a queued `--build-lock` run does. 0: no grace.
    #[serde(default = "lock_handoff_default")]
    pub lock_handoff_secs: u32,
    /// Other machine-wide heavy-job locks (a file or a folder). `hearth run --build-lock` waits while one exists,
    /// and rechecks them right after taking its own lock, backing off if one appeared.
    #[serde(default)]
    pub other_locks: Vec<PathBuf>,
}

fn lock_handoff_default() -> u32 {
    LOCK_HANDOFF_SECS
}

impl Default for AnvilSettings {
    fn default() -> Self {
        Self {
            external_lock: None,
            write_lock_for: Vec::new(),
            mail_auto: AutoSwitch::default(),
            mail_limits: DeliveryLimits::default(),
            lock_handoff_secs: LOCK_HANDOFF_SECS,
            other_locks: Vec::new(),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn an_older_anvil_json_reads_with_the_waker_off_and_the_default_limits() {
        let s: AnvilSettings = serde_json::from_str(r#"{"external_lock": null, "write_lock_for": ["hearth"]}"#).unwrap();
        assert_eq!(s.mail_auto, AutoSwitch::Off);
        assert_eq!(s.mail_limits, DeliveryLimits::default());
        assert_eq!(s.write_lock_for, vec!["hearth".to_string()]);
        assert_eq!((s.lock_handoff_secs, s.other_locks.len()), (60, 0));
        assert_eq!(AnvilSettings::default().lock_handoff_secs, 60);
    }

    #[test]
    fn the_switch_is_saved_beside_the_other_settings() {
        let dir = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        };
        let s = AnvilSettings {
            write_lock_for: vec!["hearth".into()],
            mail_auto: AutoSwitch::On,
            ..AnvilSettings::default()
        };
        s.save(&paths).unwrap();
        let text = std::fs::read_to_string(AnvilSettings::path(&paths)).unwrap();
        assert!(text.contains(r#""mail_auto": "on""#), "{text}");
        assert_eq!(AnvilSettings::load(&paths), s);
    }
}
