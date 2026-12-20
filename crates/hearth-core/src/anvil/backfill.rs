//! Short-job backfill, opt-in (`anvil.json`'s `backfill`, off by default): a short job queued behind a head that
//! cannot start yet may start now, when that cannot delay the head. A slot's declared cap (`--max-minutes`) and
//! whether it was backfilled live in `anvil_slot_cap`, beside its row (added without a schema bump, like
//! `anvil_slot_order`), so front ends that build `Slot`s keep building.

use super::slot::{SlotId, SlotState};
use crate::db::HearthDb;
use rusqlite::{params, Connection};
use std::collections::HashMap;

/// A job whose cap is at most this many minutes counts as short, when anvil.json does not say.
pub const DEFAULT_SHORT_JOB_MINUTES: u32 = 10;
/// The most anvil.json may set `short_job_minutes` to: a longer "short" job could hold a head too long.
pub const MAX_SHORT_JOB_MINUTES: u32 = 15;
/// On an idle machine, a head expected to run longer than this may let one short job go first.
pub const LONG_HEAD_MINUTES: u32 = 30;
/// ...but only while the head has waited less than this, so a long job is never starved.
pub const HEAD_AGING_MINUTES: i64 = 15;

/// Whether backfill is on, and what counts as short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackfillRule {
    pub enabled: bool,
    /// A job may be backfilled only if its declared `--max-minutes` is at most this.
    pub short_minutes: u32,
}

impl Default for BackfillRule {
    fn default() -> Self {
        Self { enabled: false, short_minutes: DEFAULT_SHORT_JOB_MINUTES }
    }
}

impl BackfillRule {
    /// The rule anvil.json describes; the threshold is held to 1..=[`MAX_SHORT_JOB_MINUTES`].
    pub fn new(enabled: bool, short_minutes: u32) -> Self {
        Self { enabled, short_minutes: short_minutes.clamp(1, MAX_SHORT_JOB_MINUTES) }
    }

    /// Backfill on, short meaning a cap of at most `short_minutes` (held to 1..=15).
    pub fn on(short_minutes: u32) -> Self {
        Self::new(true, short_minutes)
    }

    /// Short: a declared cap, at most the threshold (held to 1..=15 whatever was set). A job with no cap is never
    /// short.
    pub fn is_short(&self, max_minutes: Option<u32>) -> bool {
        let limit = self.short_minutes.clamp(1, MAX_SHORT_JOB_MINUTES);
        max_minutes.is_some_and(|m| m <= limit)
    }
}

/// What a slot declared about its length, and whether it started by backfill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlotCap {
    /// `hearth run --max-minutes`: past it the job is stopped, so it is a sure bound on its end.
    pub max_minutes: Option<u32>,
    /// Started ahead of the head of the queue by the backfill rule.
    pub backfilled: bool,
}

impl SlotCap {
    pub fn is_default(&self) -> bool {
        *self == SlotCap::default()
    }
}

pub(crate) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_slot_cap (
             slot_id INTEGER PRIMARY KEY,
             max_minutes INTEGER,
             backfilled INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|e| format!("sqlite migrate anvil_slot_cap: {e}"))
}

fn row_to_cap(r: &rusqlite::Row<'_>) -> rusqlite::Result<(SlotId, SlotCap)> {
    let cap = SlotCap {
        max_minutes: r.get::<_, Option<i64>>(1)?.map(|m| m.clamp(0, i64::from(u32::MAX)) as u32),
        backfilled: r.get(2)?,
    };
    Ok((r.get::<_, i64>(0)?.max(0) as SlotId, cap))
}

impl HearthDb {
    pub fn save_anvil_cap(&self, id: SlotId, cap: &SlotCap) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_slot_cap (slot_id, max_minutes, backfilled) VALUES (?1, ?2, ?3)
                 ON CONFLICT(slot_id) DO UPDATE SET
                   max_minutes = excluded.max_minutes, backfilled = excluded.backfilled",
                params![id as i64, cap.max_minutes, cap.backfilled],
            )
            .map(|_| ())
            .map_err(|e| format!("save anvil cap {id}: {e}"))
    }

    /// The caps of queued and running slots: what a restarted serve gives its scheduler back.
    pub fn load_live_anvil_caps(&self) -> Result<HashMap<SlotId, SlotCap>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.slot_id, c.max_minutes, c.backfilled FROM anvil_slot_cap c
                 JOIN anvil_slots s ON s.id = c.slot_id WHERE s.state IN (?1, ?2)",
            )
            .map_err(|e| format!("anvil caps: {e}"))?;
        let rows = stmt
            .query_map(params![SlotState::Queued.as_str(), SlotState::Running.as_str()], row_to_cap)
            .map_err(|e| format!("anvil caps: {e}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Forgets slot `id`'s cap row: a request without a cap leaves none behind.
    pub fn delete_anvil_cap(&self, id: SlotId) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM anvil_slot_cap WHERE slot_id = ?1", params![id as i64])
            .map(|_| ())
            .map_err(|e| format!("delete anvil cap {id}: {e}"))
    }

    /// Forgets the caps of slots that are no longer queued or running (with the orders). Returns how many went.
    pub fn prune_anvil_caps(&self) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM anvil_slot_cap WHERE slot_id NOT IN
                   (SELECT id FROM anvil_slots WHERE state IN (?1, ?2))",
                params![SlotState::Queued.as_str(), SlotState::Running.as_str()],
            )
            .map_err(|e| format!("prune anvil caps: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_means_a_declared_cap_at_most_the_threshold_and_the_rule_is_off_by_default() {
        let rule = BackfillRule::default();
        assert!(!rule.enabled);
        assert_eq!(rule.short_minutes, DEFAULT_SHORT_JOB_MINUTES);
        assert!(rule.is_short(Some(10)) && rule.is_short(Some(1)));
        assert!(!rule.is_short(Some(11)));
        assert!(!rule.is_short(None), "a job with no cap is never short");
        assert!(BackfillRule::on(5).is_short(Some(5)) && !BackfillRule::on(5).is_short(Some(6)));
    }

    #[test]
    fn the_threshold_is_held_to_one_to_fifteen_minutes() {
        assert_eq!(BackfillRule::on(60).short_minutes, MAX_SHORT_JOB_MINUTES);
        assert!(BackfillRule::on(60).is_short(Some(15)) && !BackfillRule::on(60).is_short(Some(16)));
        assert_eq!(BackfillRule::new(true, 0).short_minutes, 1);
        assert!(BackfillRule::on(0).is_short(Some(1)) && !BackfillRule::on(0).is_short(Some(2)));
        // Even a rule built field by field never treats more than 15 minutes as short.
        let raw = BackfillRule { enabled: true, short_minutes: 600 };
        assert!(raw.is_short(Some(15)) && !raw.is_short(Some(16)));
        assert!(BackfillRule { enabled: true, short_minutes: 0 }.is_short(Some(1)));
    }

    #[test]
    fn caps_round_trip_and_only_live_ones_come_back_on_a_restart() {
        use crate::anvil::{Budget, JobKind, Policy, Scheduler, SlotRequest};
        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        migrate(&db.conn).unwrap();
        let mut s = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
        let req = SlotRequest {
            holder: "hearth".into(),
            provider: None,
            repo: "hearth".into(),
            command: "cargo test".into(),
            kind: JobKind::Test,
            weight: JobKind::Test.default_weight(),
            pid: 1,
            expected_secs: None,
        };
        let now = chrono::Utc::now();
        let (a, b) = (s.request(req.clone(), now), s.request(req, now));
        s.release(b, now).unwrap();
        for slot in s.slots() {
            db.save_anvil_slot(slot).unwrap();
        }
        let cap = SlotCap { max_minutes: Some(4), backfilled: true };
        db.save_anvil_cap(a, &cap).unwrap();
        db.save_anvil_cap(b, &SlotCap { max_minutes: Some(60), backfilled: false }).unwrap();
        db.save_anvil_cap(a, &cap).unwrap();
        let live = db.load_live_anvil_caps().unwrap();
        assert_eq!((live.len(), live.get(&a)), (1, Some(&cap)), "saved twice, kept once; the cancelled one left out");
        assert_eq!(db.prune_anvil_caps().unwrap(), 1, "the cancelled slot's row goes");
        assert_eq!(db.prune_anvil_caps().unwrap(), 0);
        db.delete_anvil_cap(a).unwrap();
        assert!(db.load_live_anvil_caps().unwrap().is_empty());
        db.delete_anvil_cap(a).unwrap();
    }
}
