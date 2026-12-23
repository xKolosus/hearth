//! Each slot's release secret in hearth.db: `RequestSlot` hands it to the holder, and only a `Release` or
//! `TimedOut` that presents it ends the slot (any token holder could otherwise end someone else's job, and with it
//! that job's whole process tree). Kept in hearth.db, not in memory, so a holder can still release after serve
//! restarts. Secrets of slots no longer live are pruned.

use super::slot::{SlotId, SlotState};
use crate::db::HearthDb;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_release_secrets (
             slot_id INTEGER PRIMARY KEY,
             secret TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS anvil_request_tokens (
             holder TEXT NOT NULL,
             client_token TEXT NOT NULL,
             slot_id INTEGER NOT NULL,
             PRIMARY KEY (holder, client_token)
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

    /// Forgets release secrets whose slot is not live and either does not exist in `anvil_slots`
    /// or ended before `before`. Returns how many went.
    pub fn prune_release_secrets_before(&self, before: DateTime<Utc>) -> Result<usize, String> {
        prune_slots_before(&self.conn, "anvil_release_secrets", before)
    }

    /// Records the idempotency token a holder sent for `id`.
    pub fn save_request_token(&self, holder: &str, client_token: &str, id: SlotId) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_request_tokens (holder, client_token, slot_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT(holder, client_token) DO UPDATE SET slot_id = excluded.slot_id",
                params![holder, client_token, id as i64],
            )
            .map(|_| ())
            .map_err(|e| format!("save request token {holder}/{client_token}: {e}"))
    }

    /// Looks up the slot created for `(holder, client_token)`, if any.
    pub fn slot_by_request_token(&self, holder: &str, client_token: &str) -> Result<Option<SlotId>, String> {
        self.conn
            .query_row(
                "SELECT slot_id FROM anvil_request_tokens WHERE holder = ?1 AND client_token = ?2",
                params![holder, client_token],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|opt| opt.map(|v| v.max(0) as SlotId))
            .map_err(|e| format!("read request token {holder}/{client_token}: {e}"))
    }

    /// Forgets request tokens whose slot is not live and either does not exist in `anvil_slots`
    /// or ended before `before`. Returns how many went.
    pub fn prune_request_tokens_before(&self, before: DateTime<Utc>) -> Result<usize, String> {
        prune_slots_before(&self.conn, "anvil_request_tokens", before)
    }
}

fn prune_slots_before(conn: &Connection, table: &str, before: DateTime<Utc>) -> Result<usize, String> {
    let sql = format!(
        "SELECT DISTINCT t.slot_id, s.state, s.ended_at
         FROM {table} t
         LEFT JOIN anvil_slots s ON s.id = t.slot_id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prune {table}: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| format!("prune {table}: {e}"))?;
    let mut doomed = Vec::new();
    for row in rows {
        let (slot_id, state, ended_at) = row.map_err(|e| format!("prune {table}: {e}"))?;
        let is_live = state
            .as_deref()
            .and_then(SlotState::parse)
            .is_some_and(SlotState::is_live);
        if is_live {
            continue;
        }
        let orphan = state.is_none();
        let old = ended_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|dt| dt.with_timezone(&Utc) < before);
        if orphan || old {
            doomed.push(slot_id);
        }
    }
    drop(stmt);
    let del_sql = format!("DELETE FROM {table} WHERE slot_id = ?1");
    let mut deleted = 0usize;
    for slot_id in doomed {
        deleted += conn
            .execute(&del_sql, params![slot_id])
            .map_err(|e| format!("prune {table} {slot_id}: {e}"))?;
    }
    Ok(deleted)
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

    #[test]
    fn request_tokens_round_trip_and_windowed_pruning_keeps_recent_ended_slots() {
        use super::super::slot::Slot;
        use super::super::weight::JobKind;
        use chrono::{Duration, TimeZone};

        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap();
        let slot = |id, state, ended_at| Slot {
            id,
            holder: "agent".into(),
            provider: None,
            repo: "hearth".into(),
            command: "cargo test".into(),
            kind: JobKind::Test,
            weight: JobKind::Test.default_weight(),
            pid: 1,
            expected_secs: None,
            state,
            lease_expires_at: t0 + Duration::seconds(90),
            created_at: t0,
            started_at: Some(t0),
            ended_at,
            night_only: false,
            night_skip: false,
            failed: None,
            session: None,
            name: None,
        };

        // Slot 1: live, Slot 2: ended recently, Slot 3: ended long ago, Slot 4: orphan (no row).
        db.save_anvil_slot(&slot(1, SlotState::Running, None)).unwrap();
        db.save_anvil_slot(&slot(2, SlotState::Done, Some(t0 + Duration::seconds(300)))).unwrap();
        db.save_anvil_slot(&slot(3, SlotState::Done, Some(t0 - Duration::seconds(900)))).unwrap();

        for (id, sec, tok) in [(1, "s1", "t1"), (2, "s2", "t2"), (3, "s3", "t3"), (4, "s4", "t4")] {
            db.save_release_secret(id, sec).unwrap();
            db.save_request_token("agent", tok, id).unwrap();
        }
        assert_eq!(db.slot_by_request_token("agent", "t2").unwrap(), Some(2));
        assert_eq!(db.slot_by_request_token("other", "t2").unwrap(), None);
        assert_eq!(db.slot_by_request_token("agent", "missing").unwrap(), None);

        let cutoff = t0;
        assert_eq!(db.prune_release_secrets_before(cutoff).unwrap(), 2, "old and orphan pruned");
        assert_eq!(db.prune_request_tokens_before(cutoff).unwrap(), 2, "old and orphan pruned");

        assert_eq!(db.release_secret(1).unwrap().as_deref(), Some("s1"));
        assert_eq!(db.release_secret(2).unwrap().as_deref(), Some("s2"));
        assert_eq!(db.release_secret(3).unwrap(), None);
        assert_eq!(db.release_secret(4).unwrap(), None);

        assert_eq!(db.slot_by_request_token("agent", "t1").unwrap(), Some(1));
        assert_eq!(db.slot_by_request_token("agent", "t2").unwrap(), Some(2));
        assert_eq!(db.slot_by_request_token("agent", "t3").unwrap(), None);
        assert_eq!(db.slot_by_request_token("agent", "t4").unwrap(), None);
    }
}
