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
    /// Short-job backfill: when the head of the queue cannot start yet, a short job behind it (a `--max-minutes` of
    /// at most `short_job_minutes`) may start now if it fits, no exclusive job runs, and it is sure to end before the
    /// head could start. Never past an exclusive head (a bench starts the moment the machine is free), and never
    /// beside an exclusive job. On an idle machine, a long head that is neither exclusive nor `--build-lock` may let
    /// one short job go first, once, while it has waited under 15 minutes. Off by default: the shared queue's policy
    /// is the owners' call. A change is taken while serve runs.
    #[serde(default)]
    pub backfill: bool,
    /// What counts as short for backfill, in minutes of `--max-minutes`; held to 1..=15.
    #[serde(default = "short_job_minutes_default")]
    pub short_job_minutes: u32,
}

fn lock_handoff_default() -> u32 {
    LOCK_HANDOFF_SECS
}

fn short_job_minutes_default() -> u32 {
    crate::anvil::DEFAULT_SHORT_JOB_MINUTES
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
            backfill: false,
            short_job_minutes: crate::anvil::DEFAULT_SHORT_JOB_MINUTES,
        }
    }
}

impl AnvilSettings {
    /// The scheduler's backfill rule these settings describe.
    pub fn backfill_rule(&self) -> crate::anvil::BackfillRule {
        crate::anvil::BackfillRule::new(self.backfill, self.short_job_minutes)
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

    /// Like [`Self::load`], but a file that is there and cannot be read is an error, so nobody writes over it.
    pub fn load_strict(paths: &HearthPaths) -> Result<Self, String> {
        match std::fs::read_to_string(Self::path(paths)) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("anvil.json does not parse: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("anvil.json cannot be read: {e}")),
        }
    }

    /// Lets short jobs go first or not, and leaves the rest of the file as it is. Gives what the file says now.
    pub fn set_backfill(paths: &HearthPaths, on: bool) -> Result<bool, String> {
        let mut now = Self::load_strict(paths)?;
        if now.backfill != on {
            now.backfill = on;
            now.save(paths)?;
        }
        Ok(on)
    }

    pub fn save(&self, paths: &HearthPaths) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&paths.hearth_state_dir).map_err(|e| e.to_string())?;
        // In one step: serve reads it again as soon as it changes.
        let (file, half) = (Self::path(paths), Self::path(paths).with_extension("json.tmp"));
        std::fs::write(&half, text).and_then(|()| std::fs::rename(&half, &file)).map_err(|e| e.to_string())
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
        assert!(!s.backfill && !AnvilSettings::default().backfill, "backfill is off unless switched on");
        assert_eq!(s.short_job_minutes, 10);
        assert_eq!(s.backfill_rule(), crate::anvil::BackfillRule::default());
        let on: AnvilSettings = serde_json::from_str(r#"{"backfill": true, "short_job_minutes": 4}"#).unwrap();
        assert_eq!(on.backfill_rule(), crate::anvil::BackfillRule::on(4));
        let wide: AnvilSettings = serde_json::from_str(r#"{"backfill": true, "short_job_minutes": 90}"#).unwrap();
        assert_eq!(wide.backfill_rule().short_minutes, 15, "held to 15 minutes");
        let zero: AnvilSettings = serde_json::from_str(r#"{"backfill": true, "short_job_minutes": 0}"#).unwrap();
        assert_eq!(zero.backfill_rule().short_minutes, 1);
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
