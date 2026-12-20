//! `auto_turns` (hearth.db v3): every turn serve's waker started, and every change in why it held a session's mail,
//! so what ran by itself is visible (`hearth mail log`). An open turn also tells the store how deep a reply sent
//! from that session is.

use super::delivery_policy::Decision;
use super::store::parse_time;
use crate::db::HearthDb;
use crate::model::Provider;
use crate::run_control::RunOutcome;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, Row, Transaction, TransactionBehavior};
use serde::Serialize;

/// A running turn older than this is not trusted to stand for its session any more (serve may have died under
/// it): its session's replies start a fresh chain.
pub const OPEN_TURN_SECS: i64 = 3600;

pub(crate) fn migrate_v3(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS auto_turns (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             session_id TEXT NOT NULL,
             provider TEXT NOT NULL,
             message_ids TEXT NOT NULL DEFAULT '[]',
             depth INTEGER NOT NULL DEFAULT 0,
             started_at TEXT NOT NULL,
             ended_at TEXT,
             outcome TEXT NOT NULL,
             tokens INTEGER NOT NULL DEFAULT 0,
             reason TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_auto_turns_session ON auto_turns(session_id, started_at);",
    )
    .map_err(|e| format!("sqlite migrate auto_turns: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnOutcome {
    Running,
    Completed,
    Failed,
    Stopped,
    /// Not a turn: the policy held the mail (the reason says why).
    Held,
    /// Still running when serve started again: it never reported its end.
    Abandoned,
}

impl TurnOutcome {
    pub const ALL: [TurnOutcome; 6] = [
        TurnOutcome::Running,
        TurnOutcome::Completed,
        TurnOutcome::Failed,
        TurnOutcome::Stopped,
        TurnOutcome::Held,
        TurnOutcome::Abandoned,
    ];

    pub fn db_text(self) -> &'static str {
        match self {
            TurnOutcome::Running => "running",
            TurnOutcome::Completed => "completed",
            TurnOutcome::Failed => "failed",
            TurnOutcome::Stopped => "stopped",
            TurnOutcome::Held => "held",
            TurnOutcome::Abandoned => "abandoned",
        }
    }

    pub fn from_db_text(s: &str) -> Option<TurnOutcome> {
        TurnOutcome::ALL.into_iter().find(|o| o.db_text() == s.trim())
    }

    /// How a finished run maps onto the log.
    pub fn of_run(outcome: RunOutcome) -> TurnOutcome {
        match outcome {
            RunOutcome::Completed => TurnOutcome::Completed,
            RunOutcome::Failed { .. } => TurnOutcome::Failed,
            RunOutcome::StoppedByUser => TurnOutcome::Stopped,
        }
    }
}

/// A row to write: a started turn or a hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAutoTurn {
    pub session_id: String,
    pub provider: Provider,
    pub message_ids: Vec<i64>,
    /// The deepest message the turn answers: its replies go one deeper.
    pub depth: u32,
    pub decision: Decision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoTurn {
    pub id: i64,
    pub session_id: String,
    pub provider: Option<Provider>,
    pub message_ids: Vec<i64>,
    pub depth: u32,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// `None` for a word this build does not know.
    pub outcome: Option<TurnOutcome>,
    pub tokens: u64,
    pub decision: Option<Decision>,
}

const COLUMNS: &str = "id, session_id, provider, message_ids, depth, started_at, ended_at, outcome, tokens, reason";

impl HearthDb {
    /// Records a turn the waker is starting; returns its id.
    pub fn start_auto_turn(&self, t: &NewAutoTurn, now: DateTime<Utc>) -> Result<i64, String> {
        self.insert_auto_turn(t, TurnOutcome::Running, None, now)
    }

    /// Records that the policy held a session's mail, and why.
    pub fn record_held_turn(&self, t: &NewAutoTurn, now: DateTime<Utc>) -> Result<i64, String> {
        self.insert_auto_turn(t, TurnOutcome::Held, Some(now), now)
    }

    fn insert_auto_turn(
        &self,
        t: &NewAutoTurn,
        outcome: TurnOutcome,
        ended_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<i64, String> {
        let ids = serde_json::to_string(&t.message_ids).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO auto_turns (session_id, provider, message_ids, depth, started_at, ended_at, outcome, reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    t.session_id.trim(),
                    t.provider.db_text(),
                    ids,
                    i64::from(t.depth),
                    now.to_rfc3339(),
                    ended_at.map(|e| e.to_rfc3339()),
                    outcome.db_text(),
                    t.decision.db_text(),
                ],
            )
            .map_err(|e| format!("record auto turn: {e}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Ends a running turn with how it went and what it cost.
    pub fn finish_auto_turn(&self, id: i64, outcome: TurnOutcome, tokens: u64, now: DateTime<Utc>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE auto_turns SET ended_at = ?1, outcome = ?2, tokens = ?3 WHERE id = ?4 AND outcome = 'running'",
                params![now.to_rfc3339(), outcome.db_text(), i64::try_from(tokens).unwrap_or(i64::MAX), id],
            )
            .map(|_| ())
            .map_err(|e| format!("finish auto turn: {e}"))
    }

    /// Turns that really ran for a session since `since` (holds are not turns), for the per-hour limit.
    pub fn auto_turns_since(&self, session_id: &str, since: DateTime<Utc>) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM auto_turns WHERE session_id = ?1 AND outcome != 'held' AND started_at >= ?2",
                params![session_id.trim(), since.to_rfc3339()],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| u32::try_from(n.max(0)).unwrap_or(u32::MAX))
            .map_err(|e| format!("count auto turns: {e}"))
    }

    /// The depth of the turn running for `session_id` now, if one is: a message it sends goes one deeper.
    pub fn open_auto_turn_depth(&self, session_id: &str, now: DateTime<Utc>) -> Result<Option<u32>, String> {
        let since = now - Duration::seconds(OPEN_TURN_SECS);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT depth FROM auto_turns WHERE session_id = ?1 AND outcome = 'running' AND started_at >= ?2
                 ORDER BY id DESC LIMIT 1",
            )
            .map_err(|e| format!("open auto turn: {e}"))?;
        let mut rows = stmt
            .query_map(params![session_id.trim(), since.to_rfc3339()], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("open auto turn: {e}"))?;
        let depth = match rows.next() {
            Some(d) => Some(d.map_err(|e| e.to_string())?),
            None => None,
        };
        Ok(depth.map(|d| u32::try_from(d.max(0)).unwrap_or(u32::MAX)))
    }

    /// Marks turns still "running" that nothing runs any more (an earlier serve's, or one whose end could not be
    /// written) as abandoned, and puts their mail back in the inbox: whether the turn ever showed it cannot be told,
    /// and mail twice beats mail lost. Only mail whose last delivery was that wake goes back. Returns how many turns.
    /// Each turn's mail goes back and the turn is marked in one transaction: a sweep cut short leaves each turn
    /// either swept whole or untouched, so running it again never returns mail a second time.
    pub fn abandon_open_auto_turns(&self, now: DateTime<Utc>) -> Result<usize, String> {
        let open: Vec<(i64, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, message_ids FROM auto_turns WHERE outcome = 'running'")
                .map_err(|e| format!("abandon auto turns: {e}"))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| format!("abandon auto turns: {e}"))?;
            rows.collect::<Result<_, _>>().map_err(|e| format!("abandon auto turns: {e}"))?
        };
        for (id, ids) in &open {
            self.abandon_auto_turn(*id, ids, now)?;
        }
        Ok(open.len())
    }

    /// One turn of [`HearthDb::abandon_open_auto_turns`]: its mail back and its row marked, together or not at all.
    fn abandon_auto_turn(&self, id: i64, message_ids: &str, now: DateTime<Utc>) -> Result<(), String> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
            .map_err(|e| format!("abandon auto turn: {e}"))?;
        let swept: usize = self
            .conn
            .execute(
                "UPDATE auto_turns SET outcome = 'abandoned', ended_at = ?1 WHERE id = ?2 AND outcome = 'running'",
                params![now.to_rfc3339(), id],
            )
            .map_err(|e| format!("abandon auto turns: {e}"))?;
        // Ended meanwhile (its thread wrote its end after the select): its mail is its own to settle.
        if swept == 1 {
            let ids: Vec<i64> = serde_json::from_str(message_ids).unwrap_or_default();
            let back = self.delivered_by_wake(&ids)?;
            if !back.is_empty() {
                self.return_messages_within(&back, super::HELD_WAKE_FAILED, Some("its woken turn never finished"), now)?;
            }
        }
        tx.commit().map_err(|e| format!("abandon auto turn: {e}"))
    }

    /// The newest turns and holds first, at most `limit`.
    pub fn recent_auto_turns(&self, limit: u32) -> Result<Vec<AutoTurn>, String> {
        self.auto_turns_where(None, None, limit)
    }

    /// [`HearthDb::recent_auto_turns`] of one session only, and only those started at or after `since`, when given.
    pub fn auto_turns_where(
        &self,
        session: Option<&str>,
        since: Option<DateTime<Utc>>,
        limit: u32,
    ) -> Result<Vec<AutoTurn>, String> {
        let sql = format!(
            "SELECT {COLUMNS} FROM auto_turns
             WHERE (?1 IS NULL OR session_id = ?1) AND (?2 IS NULL OR started_at >= ?2)
             ORDER BY id DESC LIMIT ?3"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("auto turns: {e}"))?;
        let session = session.map(str::trim).filter(|s| !s.is_empty());
        let rows = stmt
            .query_map(params![session, since.map(|t| t.to_rfc3339()), i64::from(limit.max(1))], row_to_turn)
            .map_err(|e| format!("auto turns: {e}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}

fn row_to_turn(r: &Row<'_>) -> rusqlite::Result<AutoTurn> {
    let provider: String = r.get(2)?;
    let ids: String = r.get(3)?;
    let depth: i64 = r.get(4)?;
    let outcome: String = r.get(7)?;
    let tokens: i64 = r.get(8)?;
    let reason: String = r.get(9)?;
    Ok(AutoTurn {
        id: r.get(0)?,
        session_id: r.get(1)?,
        provider: Provider::from_db_text(&provider),
        message_ids: serde_json::from_str(&ids).unwrap_or_default(),
        depth: u32::try_from(depth.max(0)).unwrap_or(u32::MAX),
        started_at: parse_time(r.get(5)?).unwrap_or_default(),
        ended_at: parse_time(r.get(6)?),
        outcome: TurnOutcome::from_db_text(&outcome),
        tokens: u64::try_from(tokens.max(0)).unwrap_or(0),
        decision: Decision::from_db_text(&reason),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::{HoldReason, NeedsAction, NewMessage, TurnMode};
    use chrono::TimeZone;
    use tempfile::TempDir;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap() + Duration::seconds(secs)
    }

    fn turn(session: &str, depth: u32, decision: Decision) -> NewAutoTurn {
        NewAutoTurn {
            session_id: session.into(),
            provider: Provider::Google,
            message_ids: vec![4, 7],
            depth,
            decision,
        }
    }

    fn note(from: &str, to: &str) -> NewMessage {
        NewMessage {
            from_provider: None,
            from_session_id: Some(from.into()),
            to_provider: None,
            to_session_id: to.into(),
            repo: None,
            body: "hi".into(),
            needs_action: NeedsAction::None,
        }
    }

    const ANSWER: Decision = Decision::Deliver { mode: TurnMode::AnswerOnly };

    #[test]
    fn every_outcome_round_trips_and_runs_map_onto_the_log() {
        for o in TurnOutcome::ALL {
            assert_eq!(TurnOutcome::from_db_text(o.db_text()), Some(o));
        }
        assert_eq!(TurnOutcome::from_db_text("skipped"), None);
        assert_eq!(TurnOutcome::of_run(RunOutcome::Completed), TurnOutcome::Completed);
        assert_eq!(TurnOutcome::of_run(RunOutcome::Failed { exit_code: Some(1) }), TurnOutcome::Failed);
        assert_eq!(TurnOutcome::of_run(RunOutcome::StoppedByUser), TurnOutcome::Stopped);
    }

    #[test]
    fn a_turn_is_recorded_started_then_finished_and_holds_are_not_counted_as_turns() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let id = db.start_auto_turn(&turn("neon-1", 1, ANSWER), t(0)).unwrap();
        db.record_held_turn(&turn("neon-1", 0, Decision::Hold(HoldReason::SessionOpen)), t(10)).unwrap();
        assert_eq!(db.auto_turns_since("neon-1", t(-1)).unwrap(), 1, "the hold is not a turn");
        assert_eq!(db.auto_turns_since("neon-1", t(1)).unwrap(), 0, "started before");
        db.finish_auto_turn(id, TurnOutcome::Completed, 1234, t(60)).unwrap();

        let log = db.recent_auto_turns(10).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].outcome, Some(TurnOutcome::Held));
        assert_eq!(log[0].decision, Some(Decision::Hold(HoldReason::SessionOpen)));
        assert_eq!(log[0].ended_at, Some(t(10)));
        let done = &log[1];
        assert_eq!((done.id, done.outcome, done.tokens, done.ended_at), (id, Some(TurnOutcome::Completed), 1234, Some(t(60))));
        assert_eq!((done.message_ids.clone(), done.depth, done.decision), (vec![4, 7], 1, Some(ANSWER)));
        assert_eq!(done.provider, Some(Provider::Google));
        db.finish_auto_turn(id, TurnOutcome::Failed, 0, t(70)).unwrap();
        assert_eq!(db.recent_auto_turns(10).unwrap()[1].outcome, Some(TurnOutcome::Completed), "ends once");
    }

    #[test]
    fn a_reply_sent_during_a_woken_turn_goes_one_deeper_and_others_start_at_zero() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let first = db.send_agent_message(note("claude-1", "neon-1"), t(0)).unwrap();
        assert_eq!(db.agent_message(first, false, t(0)).unwrap().unwrap().depth, 0, "a working session's mail");

        let id = db.start_auto_turn(&turn("neon-1", 2, ANSWER), t(10)).unwrap();
        let reply = db.send_agent_message(note("neon-1", "claude-1"), t(20)).unwrap();
        assert_eq!(db.agent_message(reply, false, t(20)).unwrap().unwrap().depth, 3);
        let other = db.send_agent_message(note("claude-1", "neon-1"), t(21)).unwrap();
        assert_eq!(db.agent_message(other, false, t(21)).unwrap().unwrap().depth, 0, "not the woken session");

        db.finish_auto_turn(id, TurnOutcome::Completed, 10, t(30)).unwrap();
        let later = db.send_agent_message(note("neon-1", "claude-1"), t(40)).unwrap();
        assert_eq!(db.agent_message(later, false, t(40)).unwrap().unwrap().depth, 0, "the turn ended");
    }

    #[test]
    fn a_turn_left_running_by_an_earlier_serve_is_abandoned_and_stops_counting_as_open() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        db.start_auto_turn(&turn("neon-1", 1, ANSWER), t(0)).unwrap();
        assert_eq!(db.open_auto_turn_depth("neon-1", t(5)).unwrap(), Some(1));
        assert_eq!(db.open_auto_turn_depth("neon-1", t(OPEN_TURN_SECS + 1)).unwrap(), None, "too old to trust");
        assert_eq!(db.abandon_open_auto_turns(t(10)).unwrap(), 1);
        assert_eq!(db.open_auto_turn_depth("neon-1", t(11)).unwrap(), None);
        assert_eq!(db.recent_auto_turns(1).unwrap()[0].outcome, Some(TurnOutcome::Abandoned));
        assert_eq!(db.auto_turns_since("neon-1", t(-1)).unwrap(), 1, "it did start");
    }
}
