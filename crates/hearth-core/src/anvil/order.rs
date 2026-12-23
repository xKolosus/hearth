//! How a queued slot asked to be ordered, kept beside its row in `anvil_slot_order` (added to schema v2 without a
//! bump, so older Hearths simply ignore it). Only `strict` acts today: a strict slot is never bypassed. `priority`
//! and `after` are stored and not acted on: what goes first is the person's to say, with a focus (`focus`).

use super::slot::{SlotId, SlotState};
use crate::db::HearthDb;
use rusqlite::{params, Connection};
use std::collections::HashMap;

pub(crate) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_slot_order (
             slot_id INTEGER PRIMARY KEY,
             priority INTEGER NOT NULL DEFAULT 0,
             after_id INTEGER,
             strict INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|e| format!("sqlite migrate anvil_slot_order: {e}"))
}

/// A slot's place-in-line wishes. The default (normal, after nobody, bypassable) is what every older slot has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Order {
    /// -1 low, 0 normal, 1 high (stored, not yet acted on).
    pub priority: i8,
    /// Start only after this slot (stored, not yet acted on).
    pub after: Option<SlotId>,
    /// Never bypassed: lighter jobs queued behind it wait (`hearth run --build-lock`).
    pub strict: bool,
}

impl Order {
    pub fn is_default(&self) -> bool {
        *self == Order::default()
    }
}

impl HearthDb {
    pub fn save_anvil_order(&self, id: SlotId, o: &Order) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_slot_order (slot_id, priority, after_id, strict) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(slot_id) DO UPDATE SET
                   priority = excluded.priority, after_id = excluded.after_id, strict = excluded.strict",
                params![id as i64, i64::from(o.priority), o.after.map(|a| a as i64), o.strict],
            )
            .map(|_| ())
            .map_err(|e| format!("save anvil order {id}: {e}"))
    }

    /// The orders of queued and running slots: what a restarted serve gives its scheduler back.
    pub fn load_live_anvil_orders(&self) -> Result<HashMap<SlotId, Order>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT o.slot_id, o.priority, o.after_id, o.strict FROM anvil_slot_order o
                 JOIN anvil_slots s ON s.id = o.slot_id WHERE s.state IN (?1, ?2)",
            )
            .map_err(|e| format!("anvil orders: {e}"))?;
        let rows = stmt
            .query_map(params![SlotState::Queued.as_str(), SlotState::Running.as_str()], |r| {
                let order = Order {
                    priority: r.get::<_, i64>(1)?.clamp(-1, 1) as i8,
                    after: r.get::<_, Option<i64>>(2)?.map(|a| a.max(0) as SlotId),
                    strict: r.get(3)?,
                };
                Ok((r.get::<_, i64>(0)?.max(0) as SlotId, order))
            })
            .map_err(|e| format!("anvil orders: {e}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Forgets the orders of slots that are no longer queued or running. Returns how many went.
    pub fn prune_anvil_orders(&self) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM anvil_slot_order WHERE slot_id NOT IN
                   (SELECT id FROM anvil_slots WHERE state IN (?1, ?2))",
                params![SlotState::Queued.as_str(), SlotState::Running.as_str()],
            )
            .map_err(|e| format!("prune anvil orders: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_migration_runs_twice_and_orders_of_ended_slots_are_pruned() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        migrate(&db.conn).unwrap();
        let strict = Order { strict: true, priority: 1, after: Some(3) };
        db.save_anvil_order(7, &strict).unwrap();
        assert!(db.load_live_anvil_orders().unwrap().is_empty(), "slot 7 is not a live row");
        assert_eq!(db.prune_anvil_orders().unwrap(), 1);
    }

    #[test]
    fn a_live_slots_order_round_trips() {
        use crate::anvil::{Budget, JobKind, Policy, Scheduler, SlotRequest};
        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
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
        let id = s.request(req, chrono::Utc::now());
        db.save_anvil_slot(s.get(id).unwrap()).unwrap();
        let order = Order { priority: -1, after: Some(2), strict: true };
        db.save_anvil_order(id, &order).unwrap();
        assert_eq!(db.load_live_anvil_orders().unwrap().get(&id), Some(&order));
        let changed = Order { priority: 1, after: None, strict: false };
        db.save_anvil_order(id, &changed).unwrap();
        assert_eq!(db.load_live_anvil_orders().unwrap().get(&id), Some(&changed), "saved again, not duplicated");
        assert_eq!(db.prune_anvil_orders().unwrap(), 0, "a live slot keeps its order");
    }
}
