//! The machine's real build lock, the file serve follows (`external_lock` in `~/.hearth/anvil.json`, today Parrots
//! master's build.lock). Hearth's older `hearth lock` writes its own `~/.hearth/build-lock.json`, which nobody else
//! reads: on its own it said FREE while another session's build held the machine.

use hearth_core::serve::{AnvilSettings, LockFile, LockSource};
use hearth_core::HearthPaths;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineLock {
    /// No machine lock is set in anvil.json: only Hearth's own lock applies.
    NotSet,
    Free(PathBuf),
    /// The file and its first line, as the holder wrote it.
    Held(PathBuf, String),
}

pub fn machine_lock(paths: &HearthPaths) -> MachineLock {
    let Some(path) = AnvilSettings::load(paths).external_lock else { return MachineLock::NotSet };
    let line = LockFile(path.clone()).read().and_then(|t| t.lines().next().map(|l| l.trim().to_string()));
    match line {
        Some(l) if !l.is_empty() => MachineLock::Held(path, l),
        _ => MachineLock::Free(path),
    }
}

impl MachineLock {
    pub fn is_held(&self) -> bool {
        matches!(self, MachineLock::Held(..))
    }

    /// One line for status and doctor, or nothing when no machine lock is set.
    pub fn summary(&self) -> Option<String> {
        match self {
            MachineLock::NotSet => None,
            MachineLock::Free(p) => Some(format!("FREE ({})", p.display())),
            MachineLock::Held(p, line) => Some(format!("HELD ({}): {line}", p.display())),
        }
    }

    /// Why Hearth's own lock must not be taken now, if it must not.
    pub fn refusal(&self) -> Option<String> {
        match self {
            MachineLock::Held(p, line) => Some(format!(
                "The machine's build lock is held ({}): {line}. Hearth's own lock would not keep your build off it: queue heavy work with `hearth run` instead.",
                p.display()
            )),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn paths(tmp: &TempDir) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        }
    }

    #[test]
    fn the_machine_lock_is_read_from_the_file_serve_follows() {
        let tmp = TempDir::new().unwrap();
        let p = paths(&tmp);
        assert_eq!(machine_lock(&p), MachineLock::NotSet);
        assert_eq!(MachineLock::NotSet.summary(), None);

        let file = tmp.path().join("build.lock");
        AnvilSettings { external_lock: Some(file.clone()), ..AnvilSettings::default() }.save(&p).unwrap();
        assert_eq!(machine_lock(&p), MachineLock::Free(file.clone()));
        assert!(machine_lock(&p).refusal().is_none());

        std::fs::write(&file, "parrots-characters slot_head: gaits, cap 55 min 19:32:26\n").unwrap();
        let held = machine_lock(&p);
        assert!(held.is_held());
        assert!(held.summary().unwrap().ends_with(": parrots-characters slot_head: gaits, cap 55 min 19:32:26"));
        assert!(held.refusal().unwrap().contains("hearth run"));
    }
}
