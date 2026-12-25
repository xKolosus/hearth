//! The settings Anvil works by, read again when their file changes, so a change in Settings needs no restart.

use crate::anvil::{Budget, NightRule};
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
}

impl Rules {
    pub fn of(cfg: &HearthConfig, totals: MachineTotals) -> Rules {
        Rules {
            night: NightRule::from_settings(&cfg.anvil_night_window, cfg.anvil_long_exclusive_minutes),
            budget: Budget::keeping(cfg.anvil_keep_cores, cfg.anvil_keep_ram_mb, totals.cores, totals.ram_mb),
            keep_ram_mb: cfg.anvil_keep_ram_mb,
        }
    }
}

/// Watches config.json by its time and size: one look at the file's entry, and a read only when it changed.
pub(super) struct RulesFile {
    paths: HearthPaths,
    file: PathBuf,
    totals: MachineTotals,
    seen: Option<(SystemTime, u64)>,
    now: Rules,
}

impl RulesFile {
    pub fn new(paths: &HearthPaths, totals: MachineTotals) -> RulesFile {
        let file = HearthConfig::config_path(paths);
        // The time first: a change made while reading is seen as one next time.
        let seen = stamp(&file);
        let now = Rules::of(&HearthConfig::load(paths), totals);
        RulesFile { paths: paths.clone(), file, totals, seen, now }
    }

    pub fn now(&self) -> Rules {
        self.now
    }

    /// The rules, if they are others than before. A file that cannot be read changes nothing.
    pub fn changed(&mut self) -> Option<Rules> {
        let stamp = stamp(&self.file);
        if stamp == self.seen {
            return None;
        }
        let cfg = HearthConfig::load_strict(&self.paths).ok()?;
        self.seen = stamp;
        let rules = Rules::of(&cfg, self.totals);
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
        // Asked to keep everything, one core still works.
        cfg.anvil_keep_cores = 64;
        cfg.save(&paths).unwrap();
        assert_eq!(file.changed().unwrap().budget.cores, 1);
    }
}
