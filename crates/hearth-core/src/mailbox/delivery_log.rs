//! Delivery records (hearth.db v8, `mail_events`): what became of each message, so Hearth mail can be measured
//! against other ways sessions talk. Per message: when it was sent, delivered (first put in front of the
//! session, by which route), read (its whole body was in front of the session) and answered, and every reason it
//! was held on the way.
//!
//! - Delivered: the time it was marked read, with the route that did it (a hook, a woken turn, a read by hand).
//! - Read: a route that shows whole bodies (`hearth inbox`, `hearth_read_inbox`, `--id N`), or a digest line that
//!   already held the whole body (what the person wrote, or a one-line message of at most 80 characters).
//! - Answered: the first message the recipient sent back to the sender after the delivery and within
//!   [`REPLY_WINDOW_SECS`] of it. The mailbox keeps no reply-to link; this is the same window that makes a message a
//!   reply one level deeper (its depth), narrowed to the two sessions in question.
//! - Held: the waker's reasons (auto off, session open, open state unknown with what could not be read, ...), a
//!   hook that fired in a subagent and left the mail for its parent, a woken turn refused or failed that put the
//!   mail back, mail for a session no scan knows. Each reason is noted once per message until it is delivered (or
//!   put back), however often or in whatever order the reasons come.

use super::access::WRITTEN_BY_PERSON;
use super::delivery_policy::HoldReason;
use super::message::AgentMessage;
use super::needs_action::NeedsAction;
use super::put_away::{HELD_PUT_AWAY, PUT_AWAY_LABEL};
use super::store::{parse_time, row_to_message, COLUMNS, REPLY_WINDOW_SECS};
use super::digest::subject;
use crate::db::HearthDb;
use crate::model::{format_duration, Provider};
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A subagent's hook left the mail for its parent session.
pub const HELD_SUBAGENT: &str = "subagent";
/// A woken turn could not run: its mail went back in the inbox.
pub const HELD_WAKE_FAILED: &str = "wake_failed";
/// Mail for a session no scan knows: nothing can resume it.
pub const HELD_NO_SESSION: &str = "no_session";
/// A record note: the woken turn ran while another process held the session too.
pub const NOTED_FORKED: &str = "forked";

/// SQL: message `m` has no `held` note for reason `?3` since its last delivery or return.
const NOT_NOTED: &str = "NOT EXISTS (SELECT 1 FROM mail_events e WHERE e.message_id = m.id AND e.kind = 'held'
     AND e.detail = ?3 AND e.id > COALESCE((SELECT MAX(d.id) FROM mail_events d WHERE d.message_id = m.id
     AND d.kind IN ('delivered', 'returned')), 0))";

pub(crate) fn migrate_v8(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS mail_events (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             message_id INTEGER NOT NULL,
             at TEXT NOT NULL,
             kind TEXT NOT NULL,
             detail TEXT,
             note TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_mail_events_message ON mail_events(message_id, id);",
    )
    .map_err(|e| format!("sqlite migrate mail_events: {e}"))
}

/// What put a message in front of its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryRoute {
    /// Claude Code PostToolUse (`--hook=tool`) or a plugin's `--hook=text`: between two tool calls.
    ToolHook,
    /// Claude Code UserPromptSubmit (`--hook=context`) or agy PreInvocation (`--hook=agy-pre`).
    PromptHook,
    /// Claude Code Stop (`--hook=stop`) or agy Stop (`--hook=agy-stop`): the turn kept going.
    StopHook,
    /// Serve's waker resumed the session for it.
    Wake,
    /// `hearth inbox` (or `--id N`) read by hand.
    Cli,
    /// `hearth_read_inbox`, an agent reading its own mail through MCP.
    Mcp,
}

impl DeliveryRoute {
    pub const ALL: [DeliveryRoute; 6] = [
        DeliveryRoute::ToolHook,
        DeliveryRoute::PromptHook,
        DeliveryRoute::StopHook,
        DeliveryRoute::Wake,
        DeliveryRoute::Cli,
        DeliveryRoute::Mcp,
    ];

    pub fn db_text(self) -> &'static str {
        match self {
            DeliveryRoute::ToolHook => "tool_hook",
            DeliveryRoute::PromptHook => "prompt_hook",
            DeliveryRoute::StopHook => "stop_hook",
            DeliveryRoute::Wake => "wake",
            DeliveryRoute::Cli => "cli",
            DeliveryRoute::Mcp => "mcp",
        }
    }

    pub fn from_db_text(s: &str) -> Option<DeliveryRoute> {
        DeliveryRoute::ALL.into_iter().find(|r| r.db_text() == s.trim())
    }

    pub fn label(self) -> &'static str {
        match self {
            DeliveryRoute::ToolHook => "tool hook",
            DeliveryRoute::PromptHook => "prompt hook",
            DeliveryRoute::StopHook => "stop hook",
            DeliveryRoute::Wake => "wake",
            DeliveryRoute::Cli => "hearth inbox",
            DeliveryRoute::Mcp => "mcp read",
        }
    }
}

/// A hold reason as `hearth mail log` shows it.
pub fn held_label(reason: &str) -> String {
    if let Some(r) = HoldReason::ALL.into_iter().find(|r| r.db_text() == reason) {
        return r.label().trim_start_matches("held: ").to_string();
    }
    match reason {
        HELD_SUBAGENT => "subagent context".into(),
        HELD_WAKE_FAILED => "wake failed".into(),
        HELD_NO_SESSION => "session unknown".into(),
        NOTED_FORKED => "ran beside another process".into(),
        HELD_PUT_AWAY => PUT_AWAY_LABEL.into(),
        other => other.to_string(),
    }
}

/// One reason a message waited, first seen at `at`; `why` says more where there is more (what could not be read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeldNote {
    pub reason: String,
    pub at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// Where a message stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// Not delivered, and nothing recorded a reason.
    Waiting,
    /// Not delivered; `held` says why.
    Held,
    Delivered,
    Read,
    Answered,
}

/// What became of one message.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeliveryRecord {
    pub id: i64,
    pub from: Option<String>,
    pub from_provider: Option<Provider>,
    pub to: String,
    pub to_provider: Option<Provider>,
    pub needs_action: NeedsAction,
    pub depth: u32,
    pub sent_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
    /// `None` with a delivery time: delivered before routes were recorded, or by an older client.
    pub route: Option<DeliveryRoute>,
    pub read_at: Option<DateTime<Utc>>,
    pub answered_at: Option<DateTime<Utc>>,
    /// The message that answered it.
    pub answer_id: Option<i64>,
    /// Every reason it waited, in the order first seen, before delivery or still: each hold reason once, each time
    /// it was put back on its own.
    pub held: Vec<HeldNote>,
    /// What happened to it that held nothing back (a woken turn that ran beside another process holding the session).
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub notes: Vec<HeldNote>,
    pub state: DeliveryState,
}

/// Which records to read: newest first, at most `limit`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeliveryFilter {
    /// Sent at or after this.
    pub since: Option<DateTime<Utc>>,
    /// Sent to or by this session.
    pub session: Option<String>,
    pub limit: u32,
}

impl HearthDb {
    /// Marks these of `to`'s messages delivered (read) at `now` by `route`, recording each first delivery.
    /// `full_body`: the caller showed whole bodies, so every one named counts as read, already delivered or not.
    /// Returns how many were newly delivered.
    pub fn mark_delivered(
        &self,
        to: &str,
        ids: &[i64],
        route: Option<DeliveryRoute>,
        full_body: bool,
        now: DateTime<Utc>,
    ) -> Result<usize, String> {
        self.mark_delivered_ids(to, ids, route, full_body, now).map(|ids| ids.len())
    }

    /// [`HearthDb::mark_delivered`], saying which of `ids` this call delivered: those still unread when it ran.
    /// One transaction: the marks and their records are written together or not at all.
    pub fn mark_delivered_ids(
        &self,
        to: &str,
        ids: &[i64],
        route: Option<DeliveryRoute>,
        full_body: bool,
        now: DateTime<Utc>,
    ) -> Result<Vec<i64>, String> {
        let (to, at) = (to.trim(), now.to_rfc3339());
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
            .map_err(|e| format!("mark read: {e}"))?;
        let mut delivered = Vec::new();
        for &id in ids {
            let n = tx
                .execute(
                    "UPDATE agent_messages SET read_at = ?1 WHERE id = ?2 AND to_session_id = ?3 AND read_at IS NULL",
                    params![at, id, to],
                )
                .map_err(|e| format!("mark read: {e}"))?;
            if n > 0 {
                delivered.push(id);
                self.insert_mail_event(id, &at, "delivered", route.map(DeliveryRoute::db_text))?;
            }
            let found: Option<(String, bool)> = tx
                .query_row(
                    "SELECT body, sender_checked = ?3 FROM agent_messages WHERE id = ?1 AND to_session_id = ?2",
                    params![id, to, WRITTEN_BY_PERSON],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            let Some((body, from_person)) = found else { continue };
            // A digest shows the person's message whole, and of another its subject: that may be all it says.
            if full_body || (n > 0 && (from_person || subject(&body) == body.trim())) {
                tx.execute(
                    "INSERT INTO mail_events (message_id, at, kind, detail)
                     SELECT ?1, ?2, 'opened', ?3
                     WHERE NOT EXISTS (SELECT 1 FROM mail_events WHERE message_id = ?1 AND kind = 'opened')",
                    params![id, at, route.map(DeliveryRoute::db_text)],
                )
                .map_err(|e| format!("note read: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("mark read: {e}"))?;
        Ok(delivered)
    }

    /// Notes that these of `to`'s unread messages are held for `reason` (`why`: more detail, when there is any),
    /// unless that reason was already noted for a message since its last delivery or return. Returns how many notes
    /// were written.
    pub fn note_held(
        &self,
        to: &str,
        ids: &[i64],
        reason: &str,
        why: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<usize, String> {
        let mut written = 0;
        for &id in ids {
            written += self
                .conn
                .execute(
                    &format!(
                        "INSERT INTO mail_events (message_id, at, kind, detail, note)
                         SELECT m.id, ?2, 'held', ?3, ?5 FROM agent_messages m
                         WHERE m.id = ?1 AND m.to_session_id = ?4 AND m.read_at IS NULL AND {NOT_NOTED}"
                    ),
                    params![id, now.to_rfc3339(), reason, to.trim(), why],
                )
                .map_err(|e| format!("note held: {e}"))?;
        }
        Ok(written)
    }

    /// How many messages are unread and the newest of them: what changes when unread mail comes or goes.
    pub fn unread_high_water(&self) -> Result<(i64, i64), String> {
        self.conn
            .query_row("SELECT COUNT(*), COALESCE(MAX(id), 0) FROM agent_messages WHERE read_at IS NULL", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|e| format!("unread mail: {e}"))
    }

    /// [`HearthDb::note_held`] for every unread message (the waker switched off holds them all).
    pub fn note_all_unread_held(&self, reason: &str, now: DateTime<Utc>) -> Result<usize, String> {
        self.conn
            .execute(
                &format!(
                    "INSERT INTO mail_events (message_id, at, kind, detail)
                     SELECT m.id, ?1, 'held', ?3 FROM agent_messages m WHERE m.read_at IS NULL AND {NOT_NOTED}"
                ),
                // ?2 goes unused: NOT_NOTED names the reason ?3.
                params![now.to_rfc3339(), Option::<i64>::None, reason],
            )
            .map_err(|e| format!("note held: {e}"))
    }

    /// Puts delivered messages back in the inbox and records why (`reason`, as a hold, and `why` in words): what
    /// was to deliver them never ran, so they were neither delivered nor read.
    pub fn return_messages(&self, ids: &[i64], reason: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<(), String> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
            .map_err(|e| format!("return mail: {e}"))?;
        self.return_messages_within(ids, reason, why, now)?;
        tx.commit().map_err(|e| format!("return mail: {e}"))
    }

    /// [`HearthDb::return_messages`] inside a transaction the caller holds (and commits with its own writes).
    pub(super) fn return_messages_within(
        &self,
        ids: &[i64],
        reason: &str,
        why: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        self.mark_messages_unread(ids)?;
        let at = now.to_rfc3339();
        for &id in ids {
            self.conn
                .execute("DELETE FROM mail_events WHERE message_id = ?1 AND kind = 'opened'", params![id])
                .map_err(|e| format!("mail event: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO mail_events (message_id, at, kind, detail, note) VALUES (?1, ?2, 'returned', ?3, ?4)",
                    params![id, at, reason, why],
                )
                .map_err(|e| format!("mail event: {e}"))?;
        }
        Ok(())
    }

    /// Notes on these messages' records something that held nothing back (`reason`, `why` in words): a woken
    /// turn that ran to its end beside another process holding the session. All of them or none, so a caller that
    /// tries again after an error never notes a message twice.
    pub fn note_mail(&self, ids: &[i64], reason: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<(), String> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
            .map_err(|e| format!("note mail: {e}"))?;
        let at = now.to_rfc3339();
        for &id in ids {
            tx.execute(
                "INSERT INTO mail_events (message_id, at, kind, detail, note) VALUES (?1, ?2, 'noted', ?3, ?4)",
                params![id, at, reason, why],
            )
            .map_err(|e| format!("mail event: {e}"))?;
        }
        tx.commit().map_err(|e| format!("note mail: {e}"))
    }

    /// Of these messages, the ones a woken turn delivered and nothing has since: read, and their last delivery
    /// by the wake route. What an abandoned turn puts back.
    pub fn delivered_by_wake(&self, ids: &[i64]) -> Result<Vec<i64>, String> {
        let mut out = Vec::new();
        for &id in ids {
            let route: Option<Option<String>> = self
                .conn
                .query_row(
                    "SELECT e.detail FROM mail_events e JOIN agent_messages m ON m.id = e.message_id
                     WHERE e.message_id = ?1 AND m.read_at IS NOT NULL AND e.kind IN ('delivered', 'returned')
                     ORDER BY e.id DESC LIMIT 1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| format!("mail events: {e}"))?;
            if route.flatten().as_deref() == Some(DeliveryRoute::Wake.db_text()) {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn insert_mail_event(&self, id: i64, at: &str, kind: &str, detail: Option<&str>) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO mail_events (message_id, at, kind, detail) VALUES (?1, ?2, ?3, ?4)",
                params![id, at, kind, detail],
            )
            .map(drop)
            .map_err(|e| format!("mail event: {e}"))
    }

    /// Removes the records of messages that are gone (pruned with their message).
    pub(crate) fn prune_orphan_mail_events(&self) -> Result<usize, String> {
        self.conn
            .execute("DELETE FROM mail_events WHERE message_id NOT IN (SELECT id FROM agent_messages)", [])
            .map_err(|e| format!("prune mail events: {e}"))
    }

    /// One record per message, newest first.
    pub fn delivery_records(&self, filter: &DeliveryFilter) -> Result<Vec<DeliveryRecord>, String> {
        let mut sql = format!("SELECT {COLUMNS} FROM agent_messages WHERE 1 = 1");
        let mut args: Vec<String> = Vec::new();
        if let Some(since) = filter.since {
            args.push(since.to_rfc3339());
            sql.push_str(&format!(" AND created_at >= ?{}", args.len()));
        }
        if let Some(session) = filter.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            args.push(session.to_string());
            sql.push_str(&format!(" AND (to_session_id = ?{0} OR from_session_id = ?{0})", args.len()));
        }
        sql.push_str(&format!(" ORDER BY id DESC LIMIT {}", filter.limit.max(1)));
        let messages: Vec<AgentMessage> = {
            let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("delivery records: {e}"))?;
            let rows = stmt.query_map(params_from_iter(args.iter()), row_to_message).map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };
        let events = self.mail_events_between(
            messages.iter().map(|m| m.id).min().unwrap_or(0),
            messages.iter().map(|m| m.id).max().unwrap_or(-1),
        )?;
        messages
            .into_iter()
            .map(|m| {
                let mine = events.get(&m.id).map(Vec::as_slice).unwrap_or_default();
                let mut record = summarize(&m, mine);
                if let (Some(from), Some(delivered)) = (m.from_session_id.as_deref(), record.delivered_at) {
                    if let Some((id, at)) = self.answer_to(m.id, &m.to_session_id, from, delivered)? {
                        record.answer_id = Some(id);
                        record.answered_at = Some(at);
                        record.state = DeliveryState::Answered;
                    }
                }
                Ok(record)
            })
            .collect()
    }

    /// Whether this database keeps the records.
    pub(super) fn has_mail_events(&self) -> Result<bool, String> {
        self.conn
            .query_row("SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'mail_events'", [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("mail events: {e}"))
    }

    /// The events of messages `low..=high`, oldest first, by message.
    fn mail_events_between(&self, low: i64, high: i64) -> Result<HashMap<i64, Vec<Event>>, String> {
        let mut out: HashMap<i64, Vec<Event>> = HashMap::new();
        // A database a read-only viewer opens may predate the records (v7): its mail then has none.
        if high < low || !self.has_mail_events()? {
            return Ok(out);
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT message_id, at, kind, detail, note FROM mail_events
                 WHERE message_id BETWEEN ?1 AND ?2 ORDER BY id",
            )
            .map_err(|e| format!("mail events: {e}"))?;
        let rows = stmt
            .query_map(params![low, high], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(|e| e.to_string())?;
        for (id, at, kind, detail, note) in rows.flatten() {
            let Some(at) = parse_time(Some(at)) else { continue };
            out.entry(id).or_default().push(Event { at, kind, detail, note });
        }
        Ok(out)
    }

    /// The first message `recipient` sent back to `sender` after message `id` was delivered at `delivered`, within
    /// the reply window.
    fn answer_to(
        &self,
        id: i64,
        recipient: &str,
        sender: &str,
        delivered: DateTime<Utc>,
    ) -> Result<Option<(i64, DateTime<Utc>)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, created_at FROM agent_messages
                 WHERE from_session_id = ?1 AND to_session_id = ?2 AND id > ?3 ORDER BY id LIMIT 50",
            )
            .map_err(|e| format!("answers: {e}"))?;
        let rows = stmt
            .query_map(params![recipient, sender, id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let window = Duration::seconds(REPLY_WINDOW_SECS);
        for (answer, created) in rows.flatten() {
            let Some(created) = parse_time(Some(created)) else { continue };
            if created < delivered {
                continue;
            }
            return Ok((created - delivered <= window).then_some((answer, created)));
        }
        Ok(None)
    }
}

struct Event {
    at: DateTime<Utc>,
    kind: String,
    detail: Option<String>,
    note: Option<String>,
}

/// A message's record from its row and its events (answers are found by the caller).
fn summarize(m: &AgentMessage, events: &[Event]) -> DeliveryRecord {
    let (mut delivered, mut route, mut read) = (None, None, None);
    let (mut held, mut notes): (Vec<HeldNote>, Vec<HeldNote>) = (Vec::new(), Vec::new());
    let note = |reason: &str, at: DateTime<Utc>, why: &Option<String>| HeldNote { reason: reason.to_string(), at, why: why.clone() };
    for e in events {
        match e.kind.as_str() {
            "delivered" if delivered.is_none() => {
                delivered = Some(e.at);
                route = e.detail.as_deref().and_then(DeliveryRoute::from_db_text);
            }
            "opened" if read.is_none() => read = Some(e.at),
            // A hold reason is told once however often it was noted...
            "held" => {
                let reason = e.detail.as_deref().unwrap_or("?");
                if !held.iter().any(|h| h.reason == reason) {
                    held.push(note(reason, e.at, &e.note));
                }
            }
            // ...but each time mail was put back is its own event, never folded into an older hold.
            "returned" => {
                (delivered, route, read) = (None, None, None);
                held.push(note(e.detail.as_deref().unwrap_or(HELD_WAKE_FAILED), e.at, &e.note));
            }
            "noted" => notes.push(note(e.detail.as_deref().unwrap_or("?"), e.at, &e.note)),
            _ => {}
        }
    }
    // The row is the truth on whether it is delivered now; a row read before records were kept has no route.
    if m.read_at.is_none() {
        (delivered, route) = (None, None);
    } else if delivered.is_none() {
        delivered = m.read_at;
    }
    let state = match (delivered, read, held.is_empty()) {
        (Some(_), Some(_), _) => DeliveryState::Read,
        (Some(_), None, _) => DeliveryState::Delivered,
        (None, _, false) => DeliveryState::Held,
        (None, _, true) => DeliveryState::Waiting,
    };
    DeliveryRecord {
        id: m.id,
        from: m.from_session_id.clone(),
        from_provider: m.from_provider,
        to: m.to_name().to_string(),
        to_provider: m.to_provider,
        needs_action: m.needs_action,
        depth: m.depth,
        sent_at: m.created_at,
        delivered_at: delivered,
        route,
        read_at: read.filter(|_| delivered.is_some()),
        answered_at: None,
        answer_id: None,
        held,
        notes,
        state,
    }
}

/// One line per record, as `hearth mail log` shows it:
/// `#12 claude-9→neon-123 sent 09:00 · tool hook +45s · read +2m 03s · answered +5m 00s (#14)`.
pub fn format_record(r: &DeliveryRecord, now: DateTime<Utc>) -> String {
    let short = |s: &str| s.chars().take(8).collect::<String>();
    let local = r.sent_at.with_timezone(&Local);
    let sent = if now - r.sent_at < Duration::hours(20) {
        local.format("%H:%M").to_string()
    } else {
        local.format("%m-%d %H:%M").to_string()
    };
    let after = |t: DateTime<Utc>| format!("+{}", format_duration((t - r.sent_at).num_seconds().max(0) as f64));
    let tag = r.needs_action.tag();
    let mut parts = vec![format!(
        "#{} {}→{}{}{} sent {sent}",
        r.id,
        r.from.as_deref().map_or("?".to_string(), short),
        short(&r.to),
        if tag.is_empty() { String::new() } else { format!(" {tag}") },
        if r.depth > 0 { format!(" d{}", r.depth) } else { String::new() },
    )];
    let told = |notes: &[HeldNote]| {
        notes
            .iter()
            .map(|h| match h.why.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
                Some(why) => format!("{} ({})", held_label(&h.reason), crate::model::truncate_clean(why, 80)),
                None => held_label(&h.reason),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let reasons = told(&r.held);
    match r.delivered_at {
        Some(d) => {
            parts.push(format!("{} {}", r.route.map_or("delivered", DeliveryRoute::label), after(d)));
            if let Some(t) = r.read_at {
                parts.push(format!("read {}", after(t)));
            }
            if let (Some(t), Some(id)) = (r.answered_at, r.answer_id) {
                parts.push(format!("answered {} (#{id})", after(t)));
            }
            if !reasons.is_empty() {
                parts.push(format!("waited: {reasons}"));
            }
            if !r.notes.is_empty() {
                parts.push(format!("note: {}", told(&r.notes)));
            }
        }
        None if reasons.is_empty() => parts.push(format!("waiting {}", after(now))),
        None => parts.push(format!("held: {reasons} ({})", after(now))),
    }
    parts.join(" · ")
}

/// `--since`: an age back from `now` (`90s`, `30m`, `2h`, `1d`, `1w`), a date (`2026-12-20`, local midnight) or
/// an RFC 3339 time.
pub fn parse_since(text: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let t = text.trim();
    let bad = || format!("--since {t:?}: give an age (90s, 30m, 2h, 1d, 1w), a date (2026-12-20) or an RFC 3339 time");
    if let Ok(at) = DateTime::parse_from_rfc3339(t) {
        return Ok(at.with_timezone(&Utc));
    }
    if let Ok(day) = NaiveDate::parse_from_str(t, "%Y-%m-%d") {
        let midnight = day.and_hms_opt(0, 0, 0).ok_or_else(bad)?;
        return Local.from_local_datetime(&midnight).earliest().map(|d| d.with_timezone(&Utc)).ok_or_else(bad);
    }
    let split = t.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (n, unit) = t.split_at(split);
    let n: i64 = n.parse().map_err(|_| bad())?;
    let secs = match unit.trim() {
        "s" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 604_800,
        _ => return Err(bad()),
    };
    n.checked_mul(secs)
        .and_then(Duration::try_seconds)
        .and_then(|d| now.checked_sub_signed(d))
        .ok_or_else(bad)
}

#[cfg(test)]
#[path = "delivery_log_tests.rs"]
mod tests;
