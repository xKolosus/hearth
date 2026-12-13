//! One serve per user. "Is one answering?" followed by "start one" let several agents calling at once each start
//! a serve, each with its own scheduler writing slots to the same hearth.db. An exclusive lock on
//! `~/.hearth/serve.lock`, held for serve's whole life and dropped by the OS when it exits (even on a crash), makes
//! the second one stop at once.

use crate::paths::HearthPaths;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::PathBuf;

/// Held while serve runs; the lock goes with it.
#[derive(Debug)]
pub struct Instance {
    _file: File,
}

pub fn instance_lock_path(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("serve.lock")
}

/// Claims the one serve of this user, or says another holds it.
pub fn claim_instance(paths: &HearthPaths) -> Result<Instance, String> {
    std::fs::create_dir_all(&paths.hearth_state_dir).map_err(|e| format!("create {}: {e}", paths.hearth_state_dir.display()))?;
    let path = instance_lock_path(paths);
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Instance { _file: file }),
        Err(TryLockError::WouldBlock) => Err("another hearth serve is already running".into()),
        Err(TryLockError::Error(e)) => Err(format!("lock {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_serve_is_refused_until_the_first_one_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("hearth"),
            code_roots: Vec::new(),
        };
        let first = claim_instance(&paths).expect("the first serve");
        assert!(claim_instance(&paths).unwrap_err().contains("already running"));
        drop(first);
        claim_instance(&paths).expect("free again once the first ended");
    }
}
