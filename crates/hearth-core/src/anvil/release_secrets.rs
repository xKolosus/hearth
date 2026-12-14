//! Each slot's release secret in hearth.db: `RequestSlot` hands it to the holder, and only a `Release` or
//! `TimedOut` that presents it ends the slot (any token holder could otherwise end someone else's job, and with it
//! that job's whole process tree). Kept in hearth.db, not in memory, so a holder can still release after serve
//! restarts. Secrets of slots no longer live are pruned.

use super::slot::{SlotId, SlotState};
use crate::db::HearthDb;
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_release_secrets (
             slot_id INTEGER PRIMARY KEY,
             secret TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("sqlite migrate anvil_release_secrets: {e}"))
}

/// Whether a release may go ahead, given the slot's stored secret and the one presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseCheck {
    Allowed,
    /// No secret, or another one: someone other than the holder.
    WrongSecret,
}

/// A slot without a stored secret was granted by a serve older than secrets: its holder never had one to show.
pub fn check_release(stored: Option<&str>, presented: Option<&str>) -> ReleaseCheck {
    match (stored, presented) {
        (None, _) => ReleaseCheck::Allowed,
        (Some(s), Some(p)) if crate::os::same_secret(s, p) => ReleaseCheck::Allowed,
        _ => ReleaseCheck::WrongSecret,
    }
}

impl HearthDb {
    pub fn save_release_secret(&self, id: SlotId, secret: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_release_secrets (slot_id, secret) VALUES (?1, ?2)
                 ON CONFLICT(slot_id) DO UPDATE SET secret = excluded.secret",
                params![id as i64, secret],
            )
            .map(|_| ())
            .map_err(|e| format!("save release secret {id}: {e}"))
    }

    pub fn release_secret(&self, id: SlotId) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT secret FROM anvil_release_secrets WHERE slot_id = ?1", params![id as i64], |r| r.get(0))
            .optional()
            .map_err(|e| format!("read release secret {id}: {e}"))
    }

    /// Forgets the secrets of slots that are no longer queued or running. Returns how many went.
    pub fn prune_release_secrets(&self) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM anvil_release_secrets WHERE slot_id NOT IN
                   (SELECT id FROM anvil_slots WHERE state IN (?1, ?2))",
                params![SlotState::Queued.as_str(), SlotState::Running.as_str()],
            )
            .map_err(|e| format!("prune release secrets: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_stored_secret_releases_and_a_slot_from_before_secrets_still_can() {
        assert_eq!(check_release(Some("s3cret"), Some("s3cret")), ReleaseCheck::Allowed);
        assert_eq!(check_release(Some("s3cret"), Some("guess")), ReleaseCheck::WrongSecret);
        assert_eq!(check_release(Some("s3cret"), None), ReleaseCheck::WrongSecret);
        assert_eq!(check_release(None, None), ReleaseCheck::Allowed);
    }

    #[test]
    fn secrets_are_stored_and_pruned_once_their_slot_is_not_live() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        db.save_release_secret(7, "abc").unwrap();
        assert_eq!(db.release_secret(7).unwrap().as_deref(), Some("abc"));
        assert_eq!(db.release_secret(8).unwrap(), None);
        assert_eq!(db.prune_release_secrets().unwrap(), 1, "slot 7 is not a live row");
        assert_eq!(db.release_secret(7).unwrap(), None);
    }
}
