//! Agent messages as conversations: every two parties that wrote each other are one, whoever wrote first. Reading
//! here marks nothing read: that is for the session a message is for.

use super::message::AgentMessage;
use super::store::{parse_time, row_to_message, COLUMNS};
use crate::db::HearthDb;
use crate::model::Provider;
use chrono::{DateTime, Utc};
use rusqlite::params;

/// How much of the last message a conversation carries, for its line in a list.
const PREVIEW_CHARS: i64 = 200;

/// The two parties of a conversation, in a fixed order. The person at Hearth is the empty id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatKey {
    pub a: String,
    pub b: String,
}

impl ChatKey {
    pub fn new(one: &str, other: &str) -> ChatKey {
        let (a, b) = if one <= other { (one, other) } else { (other, one) };
        ChatKey { a: a.to_string(), b: b.to_string() }
    }

    /// The person's own conversation with a session.
    pub fn with_person(session: &str) -> ChatKey {
        ChatKey::new("", session)
    }

    pub fn has(&self, id: &str) -> bool {
        self.a == id || self.b == id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatThread {
    pub key: ChatKey,
    pub a_provider: Option<Provider>,
    pub b_provider: Option<Provider>,
    pub count: u32,
    pub unread: u32,
    /// Who wrote the newest message: one of the two.
    pub last_from: String,
    /// The start of the newest message, and when it was sent.
    pub last: String,
    pub last_at: Option<DateTime<Utc>>,
}

/// Changes whenever a message was sent, read, given back or removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ChatMark {
    newest: i64,
    count: i64,
    read: i64,
}

impl HearthDb {
    pub fn chat_mark(&self) -> Result<ChatMark, String> {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0), COUNT(*), COUNT(read_at) FROM agent_messages", [], |r| {
                Ok(ChatMark { newest: r.get(0)?, count: r.get(1)?, read: r.get(2)? })
            })
            .map_err(|e| format!("messages: {e}"))
    }

    /// The conversations, the one with the newest message first, at most `limit`.
    pub fn chat_threads(&self, limit: usize) -> Result<Vec<ChatThread>, String> {
        let sql = format!(
            "SELECT g.a, g.b, g.n, g.unread, g.pa, g.pb, SUBSTR(m.body, 1, ?2), m.created_at,
                    COALESCE(m.from_session_id, '')
             FROM (SELECT MIN(f, t) AS a, MAX(f, t) AS b, COUNT(*) AS n, SUM(w) AS unread, MAX(id) AS last,
                          MAX(CASE WHEN f <= t THEN fp ELSE tp END) AS pa,
                          MAX(CASE WHEN f <= t THEN tp ELSE fp END) AS pb
                   FROM (SELECT id, COALESCE(from_session_id, '') AS f, to_session_id AS t, from_provider AS fp,
                                to_provider AS tp, {} AS w FROM agent_messages m)
                   GROUP BY 1, 2) g
             JOIN agent_messages m ON m.id = g.last
             ORDER BY g.last DESC LIMIT ?1",
            self.waits_sql()?
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("conversations: {e}"))?;
        let provider = |s: Option<String>| s.as_deref().and_then(Provider::from_db_text);
        let rows = stmt
            .query_map(params![limit as i64, PREVIEW_CHARS], |r| {
                Ok(ChatThread {
                    key: ChatKey { a: r.get(0)?, b: r.get(1)? },
                    count: r.get(2)?,
                    unread: r.get(3)?,
                    a_provider: provider(r.get(4)?),
                    b_provider: provider(r.get(5)?),
                    last: r.get(6)?,
                    last_at: parse_time(r.get(7)?),
                    last_from: r.get(8)?,
                })
            })
            .map_err(|e| format!("conversations: {e}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// The newest `limit` messages of a conversation, oldest first.
    pub fn chat_messages(&self, key: &ChatKey, limit: usize) -> Result<Vec<AgentMessage>, String> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_messages
             WHERE (COALESCE(from_session_id, '') = ?1 AND to_session_id = ?2)
                OR (COALESCE(from_session_id, '') = ?2 AND to_session_id = ?1)
             ORDER BY id DESC LIMIT ?3"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("conversation: {e}"))?;
        let rows = stmt.query_map(params![key.a, key.b, limit as i64], row_to_message).map_err(|e| format!("conversation: {e}"))?;
        let mut found: Vec<AgentMessage> = rows.filter_map(Result::ok).collect();
        found.reverse();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::NewMessage;

    fn send(db: &HearthDb, from: Option<&str>, to: &str, provider: Option<Provider>, body: &str) -> i64 {
        let msg = NewMessage {
            from_provider: None,
            from_session_id: from.map(str::to_string),
            to_provider: provider,
            to_session_id: to.into(),
            repo: None,
            body: body.into(),
            needs_action: Default::default(),
        };
        db.send_agent_message(msg, Utc::now()).unwrap()
    }

    #[test]
    fn both_directions_are_one_conversation_and_reading_it_marks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        assert!(db.chat_threads(10).unwrap().is_empty());
        let first = send(&db, Some("neon"), "claude", Some(Provider::Anthropic), "can you look?");
        send(&db, Some("claude"), "neon", Some(Provider::Google), "yes, done");
        send(&db, None, "claude", Some(Provider::Anthropic), "hello from me");
        let before = db.chat_mark().unwrap();

        let all = db.chat_threads(10).unwrap();
        assert_eq!(all.iter().map(|t| t.key.clone()).collect::<Vec<_>>(), [ChatKey::with_person("claude"), ChatKey::new("neon", "claude")]);
        let pair = &all[1];
        assert_eq!((pair.count, pair.unread, pair.last.as_str(), pair.last_from.as_str()), (2, 2, "yes, done", "claude"));
        assert_eq!(all[0].last_from, "", "the person");
        assert_eq!((pair.a_provider, pair.b_provider), (Some(Provider::Anthropic), Some(Provider::Google)));

        let said: Vec<String> = db.chat_messages(&pair.key, 10).unwrap().into_iter().map(|m| m.body).collect();
        assert_eq!(said, ["can you look?", "yes, done"]);
        assert_eq!(db.chat_messages(&pair.key, 1).unwrap()[0].body, "yes, done", "the newest ones when there are more");
        assert_eq!(db.chat_messages(&all[0].key, 10).unwrap().len(), 1);
        assert_eq!(db.chat_mark().unwrap(), before, "reading changed nothing");

        db.mark_messages_read("claude", &[first], Utc::now()).unwrap();
        assert_ne!(db.chat_mark().unwrap(), before);
        assert_eq!(db.chat_threads(10).unwrap()[1].unread, 1);
        assert_eq!(db.chat_threads(1).unwrap().len(), 1);
    }
}
