//! Mail put away: unread for days in a session that stayed closed. It leaves the unread counts, so those show what
//! somebody can still read, and nothing else changes: it is not deleted, it stays in the records (as a hold), and it is
//! in the inbox when the session opens again. Who is closed is for the caller to find out (`serve::mail_away`).

use crate::db::HearthDb;
use std::collections::HashSet;

/// The hold a message put away is noted with.
pub const HELD_PUT_AWAY: &str = "put_away";
/// How it is said, to the sender and in the records.
pub const PUT_AWAY_LABEL: &str = "put away: the session stayed closed";

/// SQL: message `m` was put away, and nothing delivered or returned it since.
const PUT_AWAY: &str = "EXISTS (SELECT 1 FROM mail_events a WHERE a.message_id = m.id AND a.kind = 'held'
     AND a.detail = 'put_away' AND a.id > COALESCE((SELECT MAX(d.id) FROM mail_events d WHERE d.message_id = m.id
     AND d.kind IN ('delivered', 'returned')), 0))";

impl HearthDb {
    /// SQL: message `m` is unread and somebody can still be expected to read it.
    pub(super) fn waits_sql(&self) -> Result<String, String> {
        // A database a read-only viewer opens may predate the records: nothing was put away in it.
        Ok(if self.has_mail_events()? { format!("(m.read_at IS NULL AND NOT {PUT_AWAY})") } else { "(m.read_at IS NULL)".into() })
    }

    /// Of these messages, the unread ones that were put away.
    pub fn put_away_among(&self, ids: impl IntoIterator<Item = i64>) -> Result<HashSet<i64>, String> {
        let mut away = HashSet::new();
        if !self.has_mail_events()? {
            return Ok(away);
        }
        let sql = format!("SELECT 1 FROM agent_messages m WHERE m.id = ?1 AND m.read_at IS NULL AND {PUT_AWAY}");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("mail put away: {e}"))?;
        for id in ids {
            if stmt.exists([id]).map_err(|e| format!("mail put away: {e}"))? {
                away.insert(id);
            }
        }
        Ok(away)
    }
}
