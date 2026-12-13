//! The agent mailbox (hearth.db v2): live sessions leave each other messages here instead of resuming each other's
//! transcripts (`--resume` into a live session forks it). `hearth serve` writes; readers mark what they have read.

use crate::db::HearthDb;
use crate::model::Provider;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

/// Longest body accepted: a mailbox is for notes and pointers, not file contents.
pub const MAX_BODY_CHARS: usize = 8_000;

pub(crate) fn migrate_v2(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_messages (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             from_provider TEXT,
             from_session_id TEXT,
             to_provider TEXT,
             to_session_id TEXT NOT NULL,
             repo TEXT,
             body TEXT NOT NULL,
             created_at TEXT NOT NULL,
             read_at TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_agent_messages_inbox ON agent_messages(to_session_id, read_at);
         CREATE INDEX IF NOT EXISTS idx_agent_messages_sent ON agent_messages(from_session_id, id);",
    )
    .map_err(|e| format!("sqlite migrate mailbox: {e}"))
}

/// A message to send. `to_session_id` is the receiving session's full id (Claude Code or Antigravity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessage {
    pub from_provider: Option<Provider>,
    pub from_session_id: Option<String>,
    pub to_provider: Option<Provider>,
    pub to_session_id: String,
    pub repo: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMessage {
    pub id: i64,
    pub from_provider: Option<Provider>,
    pub from_session_id: Option<String>,
    pub to_provider: Option<Provider>,
    pub to_session_id: String,
    pub repo: Option<String>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    NoRecipient,
    EmptyBody,
    BodyTooLong(usize),
    Store(String),
}

impl std::fmt::Display for MailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MailError::NoRecipient => f.write_str("a message needs the receiving session's id"),
            MailError::EmptyBody => f.write_str("a message needs a body"),
            MailError::BodyTooLong(n) => write!(f, "message is {n} characters; the limit is {MAX_BODY_CHARS}"),
            MailError::Store(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for MailError {}

impl NewMessage {
    /// Trims the ids and body and checks the message can be delivered.
    pub fn validated(mut self) -> Result<Self, MailError> {
        self.to_session_id = self.to_session_id.trim().to_string();
        self.body = self.body.trim().to_string();
        if self.to_session_id.is_empty() {
            return Err(MailError::NoRecipient);
        }
        if self.body.is_empty() {
            return Err(MailError::EmptyBody);
        }
        let n = self.body.chars().count();
        if n > MAX_BODY_CHARS {
            return Err(MailError::BodyTooLong(n));
        }
        Ok(self)
    }
}

const COLUMNS: &str =
    "id, from_provider, from_session_id, to_provider, to_session_id, repo, body, created_at, read_at";

impl HearthDb {
    /// Stores a message; returns its id.
    pub fn send_agent_message(&self, msg: NewMessage, now: DateTime<Utc>) -> Result<i64, MailError> {
        let m = msg.validated()?;
        self.conn
            .execute(
                "INSERT INTO agent_messages
                   (from_provider, from_session_id, to_provider, to_session_id, repo, body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    m.from_provider.map(Provider::db_text),
                    m.from_session_id,
                    m.to_provider.map(Provider::db_text),
                    m.to_session_id,
                    m.repo,
                    m.body,
                    now.to_rfc3339()
                ],
            )
            .map_err(|e| MailError::Store(format!("send message: {e}")))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// A session's messages, oldest first; unread only unless `all`. With `mark_read`, the unread ones returned
    /// are marked read at `now`.
    pub fn read_inbox(
        &self,
        to_session_id: &str,
        all: bool,
        mark_read: bool,
        now: DateTime<Utc>,
    ) -> Result<Vec<AgentMessage>, String> {
        let filter = if all { "" } else { " AND read_at IS NULL" };
        let sql = format!("SELECT {COLUMNS} FROM agent_messages WHERE to_session_id = ?1{filter} ORDER BY id");
        let msgs: Vec<AgentMessage> = {
            let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("read inbox: {e}"))?;
            let rows = stmt.query_map(params![to_session_id.trim()], row_to_message).map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };
        if mark_read {
            let unread: Vec<i64> = msgs.iter().filter(|m| m.read_at.is_none()).map(|m| m.id).collect();
            for id in unread {
                self.conn
                    .execute(
                        "UPDATE agent_messages SET read_at = ?1 WHERE id = ?2 AND read_at IS NULL",
                        params![now.to_rfc3339(), id],
                    )
                    .map_err(|e| format!("mark read: {e}"))?;
            }
        }
        Ok(msgs)
    }

    /// What a session sent, newest first, at most `limit`: the sender's view, with when each was read.
    pub fn sent_messages(&self, from_session_id: &str, limit: u32) -> Result<Vec<AgentMessage>, String> {
        let sql = format!("SELECT {COLUMNS} FROM agent_messages WHERE from_session_id = ?1 ORDER BY id DESC LIMIT ?2");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("sent messages: {e}"))?;
        let rows = stmt
            .query_map(params![from_session_id.trim(), i64::from(limit.max(1))], row_to_message)
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Removes messages read before `before`; unread ones are never removed. Returns how many went.
    pub fn prune_read_messages(&self, before: DateTime<Utc>) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM agent_messages WHERE read_at IS NOT NULL AND read_at < ?1",
                params![before.to_rfc3339()],
            )
            .map_err(|e| format!("prune messages: {e}"))
    }

    /// Unread messages per session, for badges: (session id, count), busiest first.
    pub fn unread_message_counts(&self) -> Result<Vec<(String, u32)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT to_session_id, COUNT(*) FROM agent_messages WHERE read_at IS NULL
                 GROUP BY to_session_id ORDER BY COUNT(*) DESC, to_session_id",
            )
            .map_err(|e| format!("unread counts: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u32)))
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}

fn row_to_message(r: &Row<'_>) -> rusqlite::Result<AgentMessage> {
    let time = |s: Option<String>| {
        s.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|d| d.with_timezone(&Utc))
    };
    let provider = |s: Option<String>| s.as_deref().and_then(Provider::from_db_text);
    Ok(AgentMessage {
        id: r.get(0)?,
        from_provider: provider(r.get(1)?),
        from_session_id: r.get(2)?,
        to_provider: provider(r.get(3)?),
        to_session_id: r.get(4)?,
        repo: r.get(5)?,
        body: r.get(6)?,
        created_at: time(r.get(7)?).unwrap_or_default(),
        read_at: time(r.get(8)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap() + chrono::Duration::seconds(secs)
    }

    fn to_neon(body: &str) -> NewMessage {
        NewMessage {
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some("claude-1".into()),
            to_provider: Some(Provider::Google),
            to_session_id: "neon-1".into(),
            repo: Some("hearth".into()),
            body: body.into(),
        }
    }

    #[test]
    fn a_message_is_delivered_once_and_stays_readable_with_all() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let a = db.send_agent_message(to_neon("  Anvil read helpers landed  "), t(0)).unwrap();
        db.send_agent_message(to_neon("second"), t(5)).unwrap();
        assert_eq!(db.unread_message_counts().unwrap(), vec![("neon-1".to_string(), 2)]);

        let first = db.read_inbox("neon-1", false, true, t(10)).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!((first[0].id, first[0].body.as_str()), (a, "Anvil read helpers landed"));
        assert_eq!(first[0].from_provider, Some(Provider::Anthropic));
        assert!(first[0].read_at.is_none(), "returned as it was before marking");

        assert!(db.read_inbox("neon-1", false, true, t(20)).unwrap().is_empty());
        let all = db.read_inbox("neon-1", true, false, t(30)).unwrap();
        assert_eq!(all.iter().map(|m| m.read_at).collect::<Vec<_>>(), vec![Some(t(10)), Some(t(10))]);
        assert!(db.unread_message_counts().unwrap().is_empty());
        assert!(db.read_inbox("someone-else", true, false, t(30)).unwrap().is_empty());

        let sent = db.sent_messages("claude-1", 10).unwrap();
        assert_eq!(sent.iter().map(|m| (m.body.as_str(), m.read_at)).collect::<Vec<_>>(), vec![
            ("second", Some(t(10))),
            ("Anvil read helpers landed", Some(t(10))),
        ]);
        assert_eq!(db.sent_messages("claude-1", 1).unwrap().len(), 1);
        assert!(db.sent_messages("neon-1", 10).unwrap().is_empty());

        db.send_agent_message(to_neon("still unread"), t(40)).unwrap();
        assert_eq!(db.prune_read_messages(t(5)).unwrap(), 0, "nothing read before then");
        assert_eq!(db.prune_read_messages(t(3600)).unwrap(), 2, "both read messages go");
        let left = db.read_inbox("neon-1", true, false, t(3600)).unwrap();
        assert_eq!(left.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(), vec!["still unread"]);
    }

    #[test]
    fn empty_unaddressed_and_oversized_messages_are_refused() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        assert_eq!(db.send_agent_message(to_neon("   "), t(0)), Err(MailError::EmptyBody));
        let mut m = to_neon("hi");
        m.to_session_id = " ".into();
        assert_eq!(db.send_agent_message(m, t(0)), Err(MailError::NoRecipient));
        let long = "x".repeat(MAX_BODY_CHARS + 1);
        assert_eq!(db.send_agent_message(to_neon(&long), t(0)), Err(MailError::BodyTooLong(MAX_BODY_CHARS + 1)));
    }
}
