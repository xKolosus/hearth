//! One tray per user, as serve's instance.rs does it: an exclusive lock on `~/.hearth/tray.lock`, held for the
//! tray's whole life and dropped by the OS when it exits, even on a crash. A second tray finds it taken and leaves.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Held while the tray runs; the lock goes with it.
#[derive(Debug)]
pub struct TrayInstance {
    _file: File,
}

#[derive(Debug)]
pub enum Claim {
    Ours(TrayInstance),
    HeldByAnother,
}

pub fn lock_path(state_dir: &Path) -> PathBuf {
    state_dir.join("tray.lock")
}

/// Claims the one tray of this user. `state_dir` must exist (main lets hearth.db create it).
pub fn claim(state_dir: &Path) -> Result<Claim, String> {
    let path = lock_path(state_dir);
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Claim::Ours(TrayInstance { _file: file })),
        Err(TryLockError::WouldBlock) => Ok(Claim::HeldByAnother),
        Err(TryLockError::Error(e)) => Err(format!("lock {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_tray_is_refused_until_the_first_one_ends() {
        let dir = std::env::temp_dir().join(format!("hearth-tray-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = claim(&dir).unwrap();
        assert!(matches!(first, Claim::Ours(_)));
        assert!(matches!(claim(&dir).unwrap(), Claim::HeldByAnother));
        drop(first);
        assert!(matches!(claim(&dir).unwrap(), Claim::Ours(_)), "free again once the first ended");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
