//! `agent_messages` in hearth.db: v2's table and v3's additive columns (`depth`, `needs_action`, `sender_checked`),
//! and the reads and writes on it. `hearth serve` is the writer; readers mark what they have read.

use super::access::SenderCheck;
use super::caps::{admit, UnreadLoad};
use super::delivery_log::DeliveryRoute;
use super::message::{AgentMessage, MailError, NewMessage};
use super::needs_action::NeedsAction;
use crate::db::{DelegationSource, HearthDb};
use crate::model::Provider;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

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

/// v3, additive: columns with defaults, so v2 rows read as plain, depth-0 messages whose sender was not checked.
pub(crate) fn migrate_v3_columns(conn: &Connection) -> Result<(), String> {
    add_column_if_missing(conn, "agent_messages", "depth", "INTEGER NOT NULL DEFAULT 0")?;
    add_column_if_missing(conn, "agent_messages", "needs_action", "TEXT NOT NULL DEFAULT 'none'")?;
    add_column_if_missing(conn, "agent_messages", "sender_checked", "INTEGER NOT NULL DEFAULT 0")
}

/// SQLite has no `ADD COLUMN IF NOT EXISTS`: look first, so every open can run the migration again.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<(), String> {
    let mut found = false;
    {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| format!("table_info: {e}"))?;
        let names = stmt.query_map([], |r| r.get::<_, String>(1)).map_err(|e| format!("table_info: {e}"))?;
        for name in names.flatten() {
            found |= name == column;
        }
    }
    if found {
        return Ok(());
    }
    conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))
        .map_err(|e| format!("sqlite migrate {table}.{column}: {e}"))
}

/// Mail a session read this recently makes what it sends next a reply, one step deeper in the chain: however the mail
/// reached it (a woken turn, a hook, a read by hand). Without this two live sessions whose Stop hooks hand each other's
/// replies back could talk forever.
pub const REPLY_WINDOW_SECS: i64 = 900;

pub(super) const COLUMNS: &str = "id, from_provider, from_session_id, to_provider, to_session_id, repo, body, created_at, \
                       read_at, needs_action, depth, sender_checked";

impl HearthDb {
    /// Stores a message whose sender was not checked; returns its id. See [`HearthDb::send_agent_message_as`].
    pub fn send_agent_message(&self, msg: NewMessage, now: DateTime<Utc>) -> Result<i64, MailError> {
        self.send_agent_message_as(msg, SenderCheck::Unchecked, now)
    }

    /// Stores a message; returns its id. A message sent from a session inside a woken turn is one step deeper than
    /// the mail that woke it, or than the deepest mail it read within [`REPLY_WINDOW_SECS`]; anything else (a person, a
    /// session that read no mail lately) starts a chain at 0. The store sets this,
    /// not the sender, so no client can forget it. A message past the unread caps is refused.
    pub fn send_agent_message_as(&self, msg: NewMessage, sender: SenderCheck, now: DateTime<Utc>) -> Result<i64, MailError> {
        self.store_message(msg, sender.db_value(), now)
    }

    /// Stores what the person wrote in Hearth's window. Only the window calls this. A program of this account that writes
    /// into hearth.db by itself could still store such a row: the mark says who wrote through Hearth, no more.
    pub fn send_person_message(&self, msg: NewMessage, now: DateTime<Utc>) -> Result<i64, MailError> {
        let msg = NewMessage { from_provider: None, from_session_id: None, ..msg };
        self.store_message(msg, super::access::WRITTEN_BY_PERSON, now)
    }

    fn store_message(&self, msg: NewMessage, sender: i64, now: DateTime<Utc>) -> Result<i64, MailError> {
        let m = msg.validated()?;
        let load = self.unread_load(&m.to_session_id).map_err(MailError::Store)?;
        admit(load, &m.to_session_id, m.body.chars().count())?;
        let depth = match m.from_session_id.as_deref() {
            Some(from) => {
                let woken = self.open_auto_turn_depth(from, now).map_err(MailError::Store)?;
                let read = self.recently_read_depth(from, now).map_err(MailError::Store)?;
                woken.into_iter().chain(read).max().map_or(0, |d| d + 1)
            }
            None => 0,
        };
        self.conn
            .execute(
                "INSERT INTO agent_messages
                   (from_provider, from_session_id, to_provider, to_session_id, repo, body, created_at,
                    needs_action, depth, sender_checked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    m.from_provider.map(Provider::db_text),
                    m.from_session_id,
                    m.to_provider.map(Provider::db_text),
                    m.to_session_id,
                    m.repo,
                    m.body,
                    now.to_rfc3339(),
                    m.needs_action.db_text(),
                    i64::from(depth),
                    sender,
                ],
            )
            .map_err(|e| MailError::Store(format!("send message: {e}")))?;
        let id = self.conn.last_insert_rowid();
        self.mark_new_mail(&m.to_session_id);
        // Mail that asks for work hands it over: the sender leads the receiver. Failing to note it never fails the send.
        if m.needs_action != NeedsAction::None && !m.to_session_id.is_empty() {
            if let Some(from) = m.from_session_id.as_deref().filter(|f| *f != m.to_session_id) {
                let _ = self.record_delegation(&m.to_session_id, from, DelegationSource::Mail, now);
            }
        }
        Ok(id)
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
        self.read_inbox_via(to_session_id, all, mark_read, None, now)
    }

    /// [`HearthDb::read_inbox`], recording `route` as what delivered the mail it marks read. Whole bodies are
    /// returned, so with `mark_read` every message returned counts as read (see `delivery_log`).
    pub fn read_inbox_via(
        &self,
        to_session_id: &str,
        all: bool,
        mark_read: bool,
        route: Option<DeliveryRoute>,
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
            let shown: Vec<i64> = msgs.iter().map(|m| m.id).collect();
            self.mark_delivered(to_session_id, &shown, route, true, now)?;
        }
        Ok(msgs)
    }

    /// What the person sent from Hearth since `since`, oldest first: mail with no sending session, which is how a prompt
    /// for a session open elsewhere is left (`session_guard::deliver_to_inbox`).
    pub fn person_messages(&self, since: DateTime<Utc>) -> Result<Vec<AgentMessage>, String> {
        let sql = format!("SELECT {COLUMNS} FROM agent_messages WHERE from_session_id IS NULL AND created_at >= ?1 ORDER BY id");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("read sent mail: {e}"))?;
        let rows = stmt.query_map(params![since.to_rfc3339()], row_to_message).map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Recent agent-to-agent messages since `since`, oldest first, bounded to `limit` newest messages, for inline
    /// display inside session conversations.
    pub fn recent_agent_mail(&self, since: DateTime<Utc>, limit: u32) -> Result<Vec<AgentMessage>, String> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_messages WHERE from_session_id IS NOT NULL AND created_at >= ?1 ORDER BY id DESC LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("read agent mail: {e}"))?;
        let rows = stmt
            .query_map(params![since.to_rfc3339(), i64::from(limit.max(1))], row_to_message)
            .map_err(|e| e.to_string())?;
        let mut msgs: Vec<AgentMessage> = rows.filter_map(Result::ok).collect();
        msgs.reverse();
        Ok(msgs)
    }

    /// One message by id, whoever it was for (`hearth inbox --id N`); marked read at `now` with `mark_read`.
    pub fn agent_message(&self, id: i64, mark_read: bool, now: DateTime<Utc>) -> Result<Option<AgentMessage>, String> {
        let sql = format!("SELECT {COLUMNS} FROM agent_messages WHERE id = ?1");
        let found = self
            .conn
            .query_row(&sql, params![id], row_to_message)
            .optional()
            .map_err(|e| format!("read message {id}: {e}"))?;
        if let (Some(m), true) = (&found, mark_read) {
            self.mark_messages_read(&m.to_session_id, &[m.id], now)?;
        }
        Ok(found)
    }

    /// Marks these of `to_session_id`'s messages read at `now` (ones already read keep their time). Only the
    /// messages a digest named are delivered, so only they are marked. Returns how many changed.
    /// No route is recorded: see [`HearthDb::mark_delivered`].
    pub fn mark_messages_read(&self, to_session_id: &str, ids: &[i64], now: DateTime<Utc>) -> Result<usize, String> {
        self.mark_delivered(to_session_id, ids, None, false, now)
    }

    /// Puts messages back in the inbox: a woken turn that never ran delivered nothing.
    pub fn mark_messages_unread(&self, ids: &[i64]) -> Result<(), String> {
        for id in ids {
            self.conn
                .execute("UPDATE agent_messages SET read_at = NULL WHERE id = ?1", params![id])
                .map_err(|e| format!("mark unread: {e}"))?;
        }
        Ok(())
    }

    /// When a session's mail was last marked read: mail newer than this has not been delivered.
    /// The deepest mail `session` read within [`REPLY_WINDOW_SECS`] of `now`, if any.
    pub fn recently_read_depth(&self, session: &str, now: DateTime<Utc>) -> Result<Option<u32>, String> {
        let since = now - chrono::Duration::seconds(REPLY_WINDOW_SECS);
        let depth: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(depth) FROM agent_messages WHERE to_session_id = ?1 AND read_at IS NOT NULL AND read_at >= ?2",
                params![session.trim(), since.to_rfc3339()],
                |r| r.get(0),
            )
            .map_err(|e| format!("recently read depth: {e}"))?;
        Ok(depth.map(|d| d.max(0) as u32))
    }

    pub fn last_delivery_at(&self, to_session_id: &str) -> Result<Option<DateTime<Utc>>, String> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT MAX(read_at) FROM agent_messages WHERE to_session_id = ?1",
                params![to_session_id.trim()],
                |r| r.get(0),
            )
            .map_err(|e| format!("last delivery: {e}"))?;
        Ok(parse_time(text))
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

    /// Removes messages read before `before`, with their delivery records; unread ones are never removed. Returns
    /// how many went.
    pub fn prune_read_messages(&self, before: DateTime<Utc>) -> Result<usize, String> {
        let gone = self
            .conn
            .execute(
                "DELETE FROM agent_messages WHERE read_at IS NOT NULL AND read_at < ?1",
                params![before.to_rfc3339()],
            )
            .map_err(|e| format!("prune messages: {e}"))?;
        self.prune_orphan_mail_events()?;
        Ok(gone)
    }

    /// The unread mail the caps weigh a new message for `to_session_id` against.
    fn unread_load(&self, to_session_id: &str) -> Result<UnreadLoad, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(to_session_id = ?1), 0), COALESCE(SUM(LENGTH(body)), 0)
                 FROM agent_messages WHERE read_at IS NULL",
                params![to_session_id.trim()],
                |r| {
                    Ok(UnreadLoad {
                        for_recipient: u32::try_from(r.get::<_, i64>(0)?.max(0)).unwrap_or(u32::MAX),
                        total_chars: u64::try_from(r.get::<_, i64>(1)?.max(0)).unwrap_or(u64::MAX),
                    })
                },
            )
            .map_err(|e| format!("unread load: {e}"))
    }

    /// Unread messages per session, for badges: (session id, count), busiest first. Mail put away is left out.
    pub fn unread_message_counts(&self) -> Result<Vec<(String, u32)>, String> {
        let sql = format!(
            "SELECT m.to_session_id, COUNT(*) FROM agent_messages m WHERE {}
             GROUP BY m.to_session_id ORDER BY COUNT(*) DESC, m.to_session_id",
            self.waits_sql()?
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("unread counts: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u32)))
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}

pub(crate) fn parse_time(s: Option<String>) -> Option<DateTime<Utc>> {
    s.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|d| d.with_timezone(&Utc))
}

pub(super) fn row_to_message(r: &Row<'_>) -> rusqlite::Result<AgentMessage> {
    let provider = |s: Option<String>| s.as_deref().and_then(Provider::from_db_text);
    let needs: Option<String> = r.get(9)?;
    let depth: i64 = r.get(10)?;
    let checked: i64 = r.get(11)?;
    Ok(AgentMessage {
        id: r.get(0)?,
        from_provider: provider(r.get(1)?),
        from_session_id: r.get(2)?,
        to_provider: provider(r.get(3)?),
        to_session_id: r.get(4)?,
        repo: r.get(5)?,
        body: r.get(6)?,
        created_at: parse_time(r.get(7)?).unwrap_or_default(),
        read_at: parse_time(r.get(8)?),
        // A flag this build does not know reads as plain: never as more permission than was asked.
        needs_action: needs.as_deref().and_then(NeedsAction::from_db_text).unwrap_or_default(),
        depth: u32::try_from(depth.max(0)).unwrap_or(u32::MAX),
        sender: SenderCheck::from_db_value(checked),
        from_person: checked == super::access::WRITTEN_BY_PERSON,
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
            needs_action: NeedsAction::None,
        }
    }

    fn open(dir: &TempDir) -> HearthDb {
        HearthDb::open_path(&dir.path().join("hearth.db")).unwrap()
    }

    #[test]
    fn mail_sent_soon_after_reading_mail_is_a_reply_one_step_deeper() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        // claude-1 writes to neon-1 (depth 0); neon-1 reads it (a hook, or by hand) and answers within the window.
        let first = db.send_agent_message(to_neon("question"), t(0)).unwrap();
        db.mark_messages_read("neon-1", &[first], t(10)).unwrap();
        let answer = NewMessage {
            from_session_id: Some("neon-1".into()),
            to_session_id: "claude-1".into(),
            ..to_neon("answer")
        };
        let a = db.send_agent_message(answer.clone(), t(20)).unwrap();
        assert_eq!(db.agent_message(a, false, t(21)).unwrap().unwrap().depth, 1, "a reply");
        // Long after that read, what neon-1 sends opens a new chain.
        let later = db.send_agent_message(answer, t(10 + REPLY_WINDOW_SECS + 1)).unwrap();
        assert_eq!(db.agent_message(later, false, t(5_000)).unwrap().unwrap().depth, 0, "a new conversation");
        assert_eq!(db.recently_read_depth("nobody", t(0)).unwrap(), None);
    }

    #[test]
    fn a_message_is_delivered_once_and_stays_readable_with_all() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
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
        let db = open(&dir);
        assert_eq!(db.send_agent_message(to_neon("   "), t(0)), Err(MailError::EmptyBody));
        let mut m = to_neon("hi");
        m.to_session_id = " ".into();
        assert_eq!(db.send_agent_message(m, t(0)), Err(MailError::NoRecipient));
        let long = "x".repeat(super::super::MAX_BODY_CHARS + 1);
        assert_eq!(
            db.send_agent_message(to_neon(&long), t(0)),
            Err(MailError::BodyTooLong(super::super::MAX_BODY_CHARS + 1))
        );
    }

    #[test]
    fn the_flag_is_stored_and_plain_mail_starts_a_chain_at_depth_zero() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let id = db.send_agent_message(NewMessage { needs_action: NeedsAction::Build, ..to_neon("run the tests") }, t(0)).unwrap();
        let m = db.agent_message(id, false, t(1)).unwrap().unwrap();
        assert_eq!((m.needs_action, m.depth, m.read_at), (NeedsAction::Build, 0, None));
        let m = db.agent_message(id, true, t(2)).unwrap().unwrap();
        assert_eq!(m.read_at, None, "returned as it was before marking");
        assert_eq!(db.agent_message(id, false, t(3)).unwrap().unwrap().read_at, Some(t(2)));
        assert_eq!(db.agent_message(999, true, t(3)).unwrap(), None);
    }

    #[test]
    fn only_the_named_messages_of_that_session_are_marked_and_can_be_put_back() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let a = db.send_agent_message(to_neon("a"), t(0)).unwrap();
        let b = db.send_agent_message(to_neon("b"), t(1)).unwrap();
        assert_eq!(db.last_delivery_at("neon-1").unwrap(), None);
        assert_eq!(db.mark_messages_read("someone-else", &[a, b], t(2)).unwrap(), 0, "not their mail");
        assert_eq!(db.mark_messages_read("neon-1", &[a], t(2)).unwrap(), 1);
        assert_eq!(db.mark_messages_read("neon-1", &[a], t(3)).unwrap(), 0, "read once");
        assert_eq!(db.last_delivery_at("neon-1").unwrap(), Some(t(2)));
        let unread = db.read_inbox("neon-1", false, false, t(4)).unwrap();
        assert_eq!(unread.iter().map(|m| m.id).collect::<Vec<_>>(), vec![b]);
        db.mark_messages_unread(&[a]).unwrap();
        assert_eq!(db.read_inbox("neon-1", false, false, t(5)).unwrap().len(), 2);
    }

    #[test]
    fn the_person_and_a_session_write_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let note = |from: Option<&str>, to: &str| NewMessage {
            from_provider: None,
            from_session_id: from.map(str::to_string),
            to_provider: Some(Provider::Google),
            to_session_id: to.into(),
            repo: None,
            body: "hello".into(),
            needs_action: NeedsAction::Write,
        };
        // Whatever sender the message states, the window's is the person's.
        let asked = db.send_person_message(note(Some("neon-1"), "claude-1"), t(0)).unwrap();
        let asked = db.agent_message(asked, false, t(0)).unwrap().unwrap();
        assert!(asked.from_person && asked.from_session_id.is_none() && asked.sender == SenderCheck::Unchecked);
        let plain = db.send_agent_message(note(None, "claude-1"), t(0)).unwrap();
        assert!(!db.agent_message(plain, false, t(0)).unwrap().unwrap().from_person, "no sender is not the person");

        let answer = db.send_agent_message_as(note(Some("claude-1"), " Person "), SenderCheck::Checked, t(1)).unwrap();
        let answer = db.agent_message(answer, false, t(1)).unwrap().unwrap();
        assert!(answer.is_for_person() && answer.to_name() == "person" && !answer.from_person);
        assert_eq!(answer.to_provider, None);
        let key = crate::mailbox::ChatKey::with_person("claude-1");
        assert_eq!(db.chat_messages(&key, 9).unwrap().len(), 3, "one conversation");
        assert_eq!(db.mark_messages_read("", &[answer.id], t(2)).unwrap(), 1);
        assert_eq!(db.send_agent_message(note(Some("claude-1"), "  "), t(3)), Err(MailError::NoRecipient));
    }

    #[test]
    fn unread_mail_is_capped_per_recipient_and_reading_makes_room() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        for i in 0..super::super::caps::MAX_UNREAD_PER_RECIPIENT {
            db.send_agent_message(to_neon(&format!("note {i}")), t(0)).unwrap();
        }
        assert_eq!(
            db.send_agent_message(to_neon("one too many"), t(1)),
            Err(MailError::InboxFull { to: "neon-1".into(), unread: 100 })
        );
        let mut other = to_neon("for someone else");
        other.to_session_id = "claude-2".into();
        assert!(db.send_agent_message(other, t(1)).is_ok(), "another inbox still has room");
        db.read_inbox("neon-1", false, true, t(2)).unwrap();
        assert!(db.send_agent_message(to_neon("after reading"), t(3)).is_ok());
    }

    #[test]
    fn the_sender_check_is_stored_and_old_rows_read_unchecked() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let a = db.send_agent_message_as(to_neon("checked"), SenderCheck::Checked, t(0)).unwrap();
        let b = db.send_agent_message(to_neon("from a shell"), t(1)).unwrap();
        assert_eq!(db.agent_message(a, false, t(2)).unwrap().unwrap().sender, SenderCheck::Checked);
        assert_eq!(db.agent_message(b, false, t(2)).unwrap().unwrap().sender, SenderCheck::Unchecked);
    }

    #[test]
    fn a_v2_database_gains_the_columns_and_its_rows_read_as_plain_depth_zero_mail() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        {
            let conn = Connection::open(&path).unwrap();
            migrate_v2(&conn).unwrap();
            conn.execute(
                "INSERT INTO agent_messages (to_session_id, body, created_at) VALUES ('neon-1', 'old', ?1)",
                params![t(0).to_rfc3339()],
            )
            .unwrap();
        }
        let db = HearthDb::open_path(&path).unwrap();
        let db_again = HearthDb::open_path(&path).unwrap();
        let old = db_again.read_inbox("neon-1", false, false, t(1)).unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!((old[0].needs_action, old[0].depth, old[0].sender), (NeedsAction::None, 0, SenderCheck::Unchecked));
        drop(db);
    }

    #[test]
    fn mail_that_needs_work_records_a_delegation_and_plain_mail_does_not() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        db.send_agent_message(to_neon("just a question"), t(0)).unwrap();
        assert!(db.open_delegations().unwrap().is_empty());

        let mut work = to_neon("please write it");
        work.needs_action = NeedsAction::Write;
        db.send_agent_message(work, t(1)).unwrap();
        assert_eq!(db.open_delegations().unwrap().get("neon-1").map(String::as_str), Some("claude-1"));

        let mut build = to_neon("build it");
        build.needs_action = NeedsAction::Build;
        build.to_session_id = "neon-2".into();
        db.send_agent_message(build, t(2)).unwrap();
        assert_eq!(db.open_delegations().unwrap().len(), 2);
    }

    #[test]
    fn mail_without_a_sender_or_to_oneself_records_no_delegation() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let mut anon = to_neon("do it");
        anon.needs_action = NeedsAction::Write;
        anon.from_session_id = None;
        db.send_agent_message(anon, t(0)).unwrap();
        let mut me = to_neon("do it");
        me.needs_action = NeedsAction::Write;
        me.from_session_id = Some("neon-1".into());
        db.send_agent_message(me, t(1)).unwrap();
        assert!(db.open_delegations().unwrap().is_empty());
    }

    #[test]
    fn a_v3_database_gains_delegations_and_keeps_its_messages() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        {
            let conn = Connection::open(&path).unwrap();
            migrate_v2(&conn).unwrap();
            migrate_v3_columns(&conn).unwrap();
            conn.execute_batch("CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT INTO schema_meta VALUES ('schema_version', '3');").unwrap();
            conn.execute(
                "INSERT INTO agent_messages (to_session_id, body, created_at, needs_action) VALUES ('neon-1', 'old', ?1, 'write')",
                params![t(0).to_rfc3339()],
            )
            .unwrap();
        }
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
        let old = db.read_inbox("neon-1", true, false, t(1)).unwrap();
        assert_eq!((old.len(), old[0].body.as_str(), old[0].needs_action), (1, "old", NeedsAction::Write));
        assert!(db.open_delegations().unwrap().is_empty());
        assert!(db.record_delegation("c", "p", DelegationSource::Manual, t(2)).unwrap());
    }

    #[test]
    fn recent_agent_mail_returns_oldest_first_and_excludes_person_deliveries() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let mut from_person = to_neon("person prompt");
        from_person.from_session_id = None;
        db.send_agent_message(from_person, t(0)).unwrap();
        db.send_agent_message(to_neon("first agent note"), t(10)).unwrap();
        db.send_agent_message(to_neon("second agent note"), t(20)).unwrap();

        let got = db.recent_agent_mail(t(0), 50).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].body, "first agent note");
        assert_eq!(got[1].body, "second agent note");

        let capped = db.recent_agent_mail(t(0), 1).unwrap();
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].body, "second agent note");
    }
}
