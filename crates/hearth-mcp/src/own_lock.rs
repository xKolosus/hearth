//! The build lock (`build-lock.json`) as this MCP server took it. `hearth_lock_release` used to remove the lock
//! whoever held it; now it removes only a lock this server acquired, and only while the file still holds that
//! same lock. Cosmin's own `hearth lock release` and the desktop still release any lock.

use hearth_core::ledger::LockRelease;
use hearth_core::{BuildLock, Ledger};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// The lock this process took, per lock file (tests run many state folders in one process).
static TAKEN: Mutex<Option<HashMap<PathBuf, BuildLock>>> = Mutex::new(None);

/// Remembers the lock this server just acquired.
pub fn remember(path: PathBuf, lock: BuildLock) {
    if let Ok(mut taken) = TAKEN.lock() {
        taken.get_or_insert_with(HashMap::new).insert(path, lock);
    }
}

/// What releasing found.
#[derive(Debug, Clone)]
pub enum OwnRelease {
    Released,
    AlreadyFree,
    /// Held, but not by a lock this server took.
    NotOurs(BuildLock),
}

/// Releases the lock at `path` only if this server took it and the file still holds it.
pub fn release(ledger: &Ledger, path: PathBuf) -> Result<OwnRelease, String> {
    let mine = TAKEN.lock().ok().and_then(|mut t| t.as_mut().and_then(|m| m.remove(&path)));
    let Some(mine) = mine else {
        return Ok(match ledger.read_build_lock() {
            None => OwnRelease::AlreadyFree,
            Some(theirs) => OwnRelease::NotOurs(theirs),
        });
    };
    Ok(match ledger.release_build_lock_if(&mine)? {
        LockRelease::Released => OwnRelease::Released,
        LockRelease::AlreadyFree => OwnRelease::AlreadyFree,
        LockRelease::HeldByOther(theirs) => OwnRelease::NotOurs(theirs),
    })
}
