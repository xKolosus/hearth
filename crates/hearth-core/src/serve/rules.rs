//! The settings Anvil works by, read again when their file changes, so a change in Settings needs no restart.

use super::settings::AnvilSettings;
use crate::anvil::{BackfillRule, Budget, NightRule};
use crate::config::HearthConfig;
use crate::os::MachineTotals;
use crate::paths::HearthPaths;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rules {
    pub night: NightRule,
    pub budget: Budget,
    pub keep_ram_mb: u32,
    /// From anvil.json, the others from config.json.
    pub backfill: BackfillRule,
}

impl Rules {
    pub fn of(cfg: &HearthConfig, anvil: &AnvilSettings, totals: MachineTotals) -> Rules {
        Rules {
            night: NightRule::from_settings(&cfg.anvil_night_window, cfg.anvil_long_exclusive_minutes),
            budget: Budget::keeping(cfg.anvil_keep_cores, cfg.anvil_keep_ram_mb, totals.cores, totals.ram_mb),
            keep_ram_mb: cfg.anvil_keep_ram_mb,
            backfill: anvil.backfill_rule(),
        }
    }
}

/// Watches the two files by their time and size: one look at each entry, and a read only when one changed.
pub(super) struct RulesFile {
    paths: HearthPaths,
    files: [PathBuf; 2],
    totals: MachineTotals,
    seen: [Option<(SystemTime, u64)>; 2],
    now: Rules,
}

impl RulesFile {
    pub fn new(paths: &HearthPaths, totals: MachineTotals) -> RulesFile {
        let files = [HearthConfig::config_path(paths), AnvilSettings::path(paths)];
        // The time first: a change made while reading is seen as one next time.
        let seen = files.each_ref().map(|f| stamp(f));
        let now = Rules::of(&HearthConfig::load(paths), &AnvilSettings::load(paths), totals);
        RulesFile { paths: paths.clone(), files, totals, seen, now }
    }

    pub fn now(&self) -> Rules {
        self.now
    }

    /// The rules, if they are others than before. A file that cannot be read changes nothing.
    pub fn changed(&mut self) -> Option<Rules> {
        let seen = self.files.each_ref().map(|f| stamp(f));
        if seen == self.seen {
            return None;
        }
        let cfg = HearthConfig::load_strict(&self.paths).ok()?;
        let anvil = AnvilSettings::load_strict(&self.paths).ok()?;
        self.seen = seen;
        let rules = Rules::of(&cfg, &anvil, self.totals);
        (rules != std::mem::replace(&mut self.now, rules)).then_some(rules)
    }
}

fn stamp(file: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_setting_is_taken_without_a_restart_and_a_broken_file_is_not() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        };
        let mut file = RulesFile::new(&paths, MachineTotals { cores: 6, ram_mb: 16 * 1024 });
        assert_eq!(file.now().budget, Budget { cores: 4, ram_mb: 13 * 1024 });
        assert_eq!(file.changed(), None);
        let mut cfg = HearthConfig { anvil_keep_cores: 4, anvil_keep_ram_mb: 8 * 1024, anvil_night_window: "20:00-06:00".into(), ..Default::default() };
        cfg.save(&paths).unwrap();
        let now = file.changed().expect("the file is new");
        assert_eq!((now.budget, now.keep_ram_mb), (Budget { cores: 2, ram_mb: 8 * 1024 }, 8 * 1024));
        assert_eq!(now.night, NightRule::from_settings("20:00-06:00", 20));
        assert_eq!(file.changed(), None, "read once");
        // Something else in the file is no change of the rules.
        cfg.hidden_projects = vec!["one".into()];
        cfg.save(&paths).unwrap();
        assert_eq!(file.changed(), None);
        std::fs::write(HearthConfig::config_path(&paths), "{ not json").unwrap();
        assert_eq!(file.changed(), None);
        assert_eq!(file.now().budget.cores, 2);
        cfg.save(&paths).unwrap();
        // Short jobs first is in Anvil's own file, whose other settings stay.
        AnvilSettings { lock_handoff_secs: 7, short_job_minutes: 5, ..Default::default() }.save(&paths).unwrap();
        file.changed();
        assert!(!file.now().backfill.enabled);
        AnvilSettings::set_backfill(&paths, true).unwrap();
        assert_eq!(file.changed().unwrap().backfill, BackfillRule::on(5));
        assert_eq!(AnvilSettings::load(&paths).lock_handoff_secs, 7);
        std::fs::write(AnvilSettings::path(&paths), "{ not json").unwrap();
        assert!(file.changed().is_none() && AnvilSettings::set_backfill(&paths, false).is_err());
        assert_eq!(std::fs::read_to_string(AnvilSettings::path(&paths)).unwrap(), "{ not json", "never written over");
        std::fs::remove_file(AnvilSettings::path(&paths)).unwrap();
        file.changed();
        // Asked to keep everything, one core still works.
        cfg.anvil_keep_cores = 64;
        cfg.save(&paths).unwrap();
        assert_eq!(file.changed().unwrap().budget.cores, 1);
    }
}
