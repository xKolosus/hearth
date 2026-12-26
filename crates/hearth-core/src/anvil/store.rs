//! Anvil's tables in hearth.db (schema v2; the night flags came with v5): slots and learned weights. Every state, kind and disk load is written
//! through its enum's one text form. `hearth serve` is the only writer; the desktop and the tray read.

use super::budget::Budget;
use super::learned::LearnedWeight;
use super::scheduler::{BudgetSummary, Policy, Scheduler};
use super::slot::{Slot, SlotId, SlotState};
use super::weight::{DiskLoad, JobKind, Weight};
use crate::db::HearthDb;
use crate::model::Provider;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

pub(crate) fn migrate_v2(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_slots (
             id INTEGER PRIMARY KEY,
             holder TEXT NOT NULL,
             provider TEXT,
             repo TEXT NOT NULL,
             command TEXT NOT NULL,
             kind TEXT NOT NULL,
             cores INTEGER NOT NULL,
             ram_mb INTEGER NOT NULL,
             disk TEXT NOT NULL,
             exclusive INTEGER NOT NULL,
             pid INTEGER NOT NULL,
             expected_secs INTEGER,
             state TEXT NOT NULL,
             lease_expires_at TEXT NOT NULL,
             created_at TEXT NOT NULL,
             started_at TEXT,
             ended_at TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_anvil_slots_state ON anvil_slots(state);

         CREATE TABLE IF NOT EXISTS anvil_learned_weights (
             cmd_key TEXT PRIMARY KEY,
             avg_cores REAL NOT NULL,
             avg_ram_mb REAL NOT NULL,
             avg_disk_mb REAL NOT NULL,
             avg_secs REAL NOT NULL,
             samples INTEGER NOT NULL,
             updated_at TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("sqlite migrate anvil: {e}"))?;
    super::release_secrets::migrate(conn)?;
    super::order::migrate(conn)?;
    super::backfill::migrate(conn)?;
    super::focus::migrate(conn)
}

/// v9 (22 Dec 2026): why a slot's command failed (NULL for one that did not) and the session that asked for it (NULL
/// when unknown). Both NULL for every row from before.
pub(crate) fn migrate_v9(conn: &Connection) -> Result<(), String> {
    add_column(conn, "failed", "TEXT")?;
    add_column(conn, "session", "TEXT")
}

/// v10 (22 Dec 2026): what a slot is for, in the asker's words (NULL when not said, and for every row from before).
pub(crate) fn migrate_v10(conn: &Connection) -> Result<(), String> {
    add_column(conn, "name", "TEXT")
}

/// v5 (20 Dec 2026): the night window's two flags on each slot. Rows from before read 0, so jobs already queued keep
/// their place.
pub(crate) fn migrate_v5(conn: &Connection) -> Result<(), String> {
    for column in ["night_only", "night_skip"] {
        add_column(conn, column, "INTEGER NOT NULL DEFAULT 0")?;
    }
    Ok(())
}

/// Adds a column to `anvil_slots` unless it is there already.
fn add_column(conn: &Connection, column: &str, kind: &str) -> Result<(), String> {
    let has: bool = conn
        .query_row("SELECT COUNT(*) FROM pragma_table_info('anvil_slots') WHERE name = ?1", params![column], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| format!("sqlite anvil_slots columns: {e}"))?
        > 0;
    if !has {
        conn.execute(&format!("ALTER TABLE anvil_slots ADD COLUMN {column} {kind}"), [])
            .map_err(|e| format!("sqlite add anvil_slots.{column}: {e}"))?;
    }
    Ok(())
}

const SLOT_COLUMNS: &str = "id, holder, provider, repo, command, kind, cores, ram_mb, disk, exclusive, pid, \
     expected_secs, state, lease_expires_at, created_at, started_at, ended_at, night_only, night_skip, failed, session, \
     name";

/// How many finished slots `list_anvil_slots` shows after the live ones.
pub const RECENT_FINISHED: u32 = 20;

/// Jobs that ran and ended, and how many of them did not end well.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FinishedCount {
    pub ended: u32,
    pub failed: u32,
}

impl HearthDb {
    /// Writes a slot as it stands (insert or update by id).
    pub fn save_anvil_slot(&self, s: &Slot) -> Result<(), String> {
        self.conn
            .execute(
                &format!(
                    "INSERT INTO anvil_slots ({SLOT_COLUMNS}) VALUES
                     (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
                     ON CONFLICT(id) DO UPDATE SET
                       holder = excluded.holder, provider = excluded.provider, repo = excluded.repo,
                       command = excluded.command, kind = excluded.kind, cores = excluded.cores,
                       ram_mb = excluded.ram_mb, disk = excluded.disk, exclusive = excluded.exclusive,
                       pid = excluded.pid, expected_secs = excluded.expected_secs, state = excluded.state,
                       lease_expires_at = excluded.lease_expires_at, created_at = excluded.created_at,
                       started_at = excluded.started_at, ended_at = excluded.ended_at,
                       night_only = excluded.night_only, night_skip = excluded.night_skip,
                       failed = excluded.failed, session = excluded.session, name = excluded.name"
                ),
                params![
                    s.id as i64,
                    s.holder,
                    s.provider.map(Provider::db_text),
                    s.repo,
                    s.command,
                    s.kind.as_str(),
                    s.weight.cores,
                    s.weight.ram_mb,
                    s.weight.disk.as_str(),
                    s.weight.exclusive,
                    s.pid,
                    s.expected_secs,
                    s.state.as_str(),
                    s.lease_expires_at.to_rfc3339(),
                    s.created_at.to_rfc3339(),
                    s.started_at.map(|t| t.to_rfc3339()),
                    s.ended_at.map(|t| t.to_rfc3339()),
                    s.night_only,
                    s.night_skip,
                    s.failed,
                    s.session,
                    s.name,
                ],
            )
            .map(|_| ())
            .map_err(|e| format!("save anvil slot {}: {e}", s.id))
    }

    /// One slot by id, live or finished.
    pub fn load_anvil_slot(&self, id: SlotId) -> Result<Option<Slot>, String> {
        let sql = format!("SELECT {SLOT_COLUMNS} FROM anvil_slots WHERE id = ?1");
        self.conn
            .query_row(&sql, params![id as i64], row_to_slot)
            .optional()
            .map_err(|e| format!("load anvil slot {id}: {e}"))
            .map(Option::flatten)
    }

    /// Queued and running slots, oldest first: what `hearth serve` rebuilds its scheduler from.
    pub fn load_live_anvil_slots(&self) -> Result<Vec<Slot>, String> {
        let sql = format!(
            "SELECT {SLOT_COLUMNS} FROM anvil_slots WHERE state IN ('{}', '{}') ORDER BY id",
            SlotState::Queued.as_str(),
            SlotState::Running.as_str()
        );
        self.query_slots(&sql, params![])
    }

    /// The highest slot id ever written, so a restarted serve never reuses one.
    pub fn max_anvil_slot_id(&self) -> SlotId {
        self.conn
            .query_row("SELECT MAX(id) FROM anvil_slots", [], |r| r.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
            .map_or(0, |v| v.max(0) as SlotId)
    }

    /// Live slots, then the last [`RECENT_FINISHED`] finished ones, newest first: for the desktop, tray and CLI.
    pub fn list_anvil_slots(&self) -> Result<Vec<Slot>, String> {
        let mut out = self.load_live_anvil_slots()?;
        let sql = format!(
            "SELECT {SLOT_COLUMNS} FROM anvil_slots WHERE state NOT IN ('{}', '{}') ORDER BY id DESC LIMIT ?1",
            SlotState::Queued.as_str(),
            SlotState::Running.as_str()
        );
        out.extend(self.query_slots(&sql, params![RECENT_FINISHED])?);
        Ok(out)
    }

    /// The jobs that ended since `since`: those that ran, and those whose program closed while they waited. One that was
    /// withdrawn before it started is not counted, nor is a lock file someone held.
    pub fn count_finished_anvil_slots(&self, since: DateTime<Utc>) -> Result<FinishedCount, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(failed IS NOT NULL OR state <> ?2), 0) FROM anvil_slots
                 WHERE (started_at IS NOT NULL OR state = ?6) AND ended_at >= ?1 AND state NOT IN (?3, ?4, ?5)
                   AND holder NOT LIKE '%(build.lock)'",
                params![
                    since.to_rfc3339(),
                    SlotState::Done.as_str(),
                    SlotState::Queued.as_str(),
                    SlotState::Running.as_str(),
                    SlotState::Cancelled.as_str(),
                    SlotState::Expired.as_str(),
                ],
                |r| Ok(FinishedCount { ended: r.get(0)?, failed: r.get(1)? }),
            )
            .map_err(|e| format!("count finished anvil slots: {e}"))
    }

    /// The machine at a glance from the stored slots, for readers that do not talk to `hearth serve`.
    pub fn anvil_budget_summary(&self, budget: Budget) -> Result<BudgetSummary, String> {
        let live = self.load_live_anvil_slots()?;
        Ok(Scheduler::from_slots(budget, Policy::default(), live).summary())
    }

    pub fn load_learned_weight(&self, cmd_key: &str) -> Result<Option<LearnedWeight>, String> {
        self.conn
            .query_row(
                "SELECT cmd_key, avg_cores, avg_ram_mb, avg_disk_mb, avg_secs, samples, updated_at
                 FROM anvil_learned_weights WHERE cmd_key = ?1",
                params![cmd_key],
                |r| {
                    Ok(LearnedWeight {
                        cmd_key: r.get(0)?,
                        avg_cores: r.get(1)?,
                        avg_ram_mb: r.get(2)?,
                        avg_disk_mb: r.get(3)?,
                        avg_secs: r.get(4)?,
                        samples: r.get::<_, i64>(5)?.clamp(0, i64::from(u32::MAX)) as u32,
                        updated_at: parse_time(&r.get::<_, String>(6)?).unwrap_or_default(),
                    })
                },
            )
            .optional()
            .map_err(|e| format!("load learned weight {cmd_key}: {e}"))
    }

    pub fn save_learned_weight(&self, l: &LearnedWeight) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_learned_weights
                   (cmd_key, avg_cores, avg_ram_mb, avg_disk_mb, avg_secs, samples, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(cmd_key) DO UPDATE SET
                   avg_cores = excluded.avg_cores, avg_ram_mb = excluded.avg_ram_mb,
                   avg_disk_mb = excluded.avg_disk_mb, avg_secs = excluded.avg_secs,
                   samples = excluded.samples, updated_at = excluded.updated_at",
                params![
                    l.cmd_key,
                    l.avg_cores,
                    l.avg_ram_mb,
                    l.avg_disk_mb,
                    l.avg_secs,
                    l.samples,
                    l.updated_at.to_rfc3339()
                ],
            )
            .map(|_| ())
            .map_err(|e| format!("save learned weight {}: {e}", l.cmd_key))
    }

    fn query_slots(&self, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Slot>, String> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| format!("anvil query: {e}"))?;
        let rows = stmt.query_map(args, row_to_slot).map_err(|e| format!("anvil query: {e}"))?;
        // A row whose state, kind or disk text is unknown (written by a newer Hearth) is skipped, not guessed.
        Ok(rows.filter_map(|r| r.ok().flatten()).collect())
    }
}

fn row_to_slot(r: &Row<'_>) -> rusqlite::Result<Option<Slot>> {
    let (Some(kind), Some(disk), Some(state)) = (
        JobKind::parse(&r.get::<_, String>(5)?),
        DiskLoad::parse(&r.get::<_, String>(8)?),
        SlotState::parse(&r.get::<_, String>(12)?),
    ) else {
        return Ok(None);
    };
    let Some(lease_expires_at) = parse_time(&r.get::<_, String>(13)?) else {
        return Ok(None);
    };
    let Some(created_at) = parse_time(&r.get::<_, String>(14)?) else {
        return Ok(None);
    };
    Ok(Some(Slot {
        id: r.get::<_, i64>(0)?.max(0) as SlotId,
        holder: r.get(1)?,
        provider: r.get::<_, Option<String>>(2)?.as_deref().and_then(Provider::from_db_text),
        repo: r.get(3)?,
        command: r.get(4)?,
        kind,
        weight: Weight { cores: r.get(6)?, ram_mb: r.get(7)?, disk, exclusive: r.get(9)? },
        pid: r.get(10)?,
        expected_secs: r.get(11)?,
        state,
        lease_expires_at,
        created_at,
        started_at: r.get::<_, Option<String>>(15)?.as_deref().and_then(parse_time),
        ended_at: r.get::<_, Option<String>>(16)?.as_deref().and_then(parse_time),
        night_only: r.get(17)?,
        night_skip: r.get(18)?,
        failed: r.get(19)?,
        session: r.get(20)?,
        name: r.get(21)?,
    }))
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::super::slot::SlotRequest;
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap() + chrono::Duration::seconds(secs)
    }

    struct AllAlive;
    impl super::super::scheduler::ProcessProbe for AllAlive {
        fn is_alive(&self, _: u32) -> bool {
            true
        }
    }

    #[test]
    fn why_a_job_failed_is_kept_and_a_v8_database_gains_the_column() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        {
            let db = HearthDb::open_path(&path).unwrap();
            db.conn.execute_batch("ALTER TABLE anvil_slots DROP COLUMN failed; ALTER TABLE anvil_slots DROP COLUMN session; ALTER TABLE anvil_slots DROP COLUMN name;").unwrap();
            db.conn.execute("UPDATE schema_meta SET value = '8' WHERE key = 'schema_version'", []).unwrap();
        }
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
        let mut s = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
        let id = s.request(
            SlotRequest {
                holder: "lore".into(),
                provider: None,
                repo: "lore".into(),
                command: "forge check".into(),
                kind: JobKind::Test,
                weight: JobKind::Test.default_weight(),
                pid: 1,
                expected_secs: None,
            },
            t(0),
        );
        s.tick(t(1), &AllAlive, None);
        s.set_session(id, Some("abc-1".into()));
        s.set_name(id, Some("Check Lore"));
        s.fail(id, "could not start forge", t(2)).unwrap();
        db.save_anvil_slot(s.get(id).unwrap()).unwrap();
        let back = db.load_anvil_slot(id).unwrap().unwrap();
        assert_eq!((back.failed.as_deref(), back.state_word()), (Some("could not start forge"), "failed"));
        assert_eq!((back.session.as_deref(), back.name.as_deref()), (Some("abc-1"), Some("Check Lore")));
        assert_eq!(db.count_finished_anvil_slots(t(0)).unwrap(), FinishedCount { ended: 1, failed: 1 });
        assert_eq!(db.count_finished_anvil_slots(t(3)).unwrap(), FinishedCount::default());
        // One whose program closed while it waited counts, one that was withdrawn does not.
        for (id, state) in [(id + 1, SlotState::Expired), (id + 2, SlotState::Cancelled)] {
            db.save_anvil_slot(&crate::anvil::Slot { id, state, started_at: None, ended_at: Some(t(4)), failed: None, ..back.clone() }).unwrap();
        }
        assert_eq!(db.count_finished_anvil_slots(t(3)).unwrap(), FinishedCount { ended: 1, failed: 1 });
    }

    #[test]
    fn slots_round_trip_and_the_store_rebuilds_the_scheduler() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let budget = Budget::for_machine(6, 16 * 1024);
        let mut s = Scheduler::new(budget, Policy::default());
        let mut req = SlotRequest {
            holder: "hearth-claude".into(),
            provider: Some(Provider::Anthropic),
            repo: "hearth".into(),
            command: "cargo test -p hearth-core".into(),
            kind: JobKind::Test,
            weight: JobKind::Test.default_weight(),
            pid: 4242,
            expected_secs: Some(600),
        };
        let a = s.request(req.clone(), t(0));
        req.holder = "props".into();
        req.provider = None;
        let b = s.request(req, t(1));
        s.tick(t(2), &AllAlive, None);
        s.release(a, t(30)).unwrap();
        for slot in s.slots() {
            db.save_anvil_slot(slot).unwrap();
        }
        s.tick(t(31), &AllAlive, None);
        db.save_anvil_slot(s.get(b).unwrap()).unwrap();

        let listed = db.list_anvil_slots().unwrap();
        assert_eq!(listed.iter().map(|x| x.id).collect::<Vec<_>>(), vec![b, a], "live first, then finished");
        assert_eq!(&listed[1], s.get(a).unwrap());
        assert_eq!(&listed[0], s.get(b).unwrap());
        assert_eq!(db.max_anvil_slot_id(), b);

        let back = Scheduler::from_slots(budget, Policy::default(), db.load_live_anvil_slots().unwrap());
        assert_eq!(back.running().map(|x| x.id).collect::<Vec<_>>(), vec![b]);
        let sum = db.anvil_budget_summary(budget).unwrap();
        assert_eq!((sum.in_use.running, sum.in_use.cores, sum.queued), (1, 4, 0));
    }

    #[test]
    fn learned_weights_persist_and_unknown_rows_are_skipped() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        assert_eq!(db.load_learned_weight("hearth:cargo test").unwrap(), None);
        let usage = crate::anvil::Usage { peak_cores: 3.5, peak_ram_mb: 2100.0, disk_mb: 900.0, secs: 312.0 };
        let mut l = LearnedWeight::first("hearth:cargo test", usage, t(0));
        db.save_learned_weight(&l).unwrap();
        l.observe(usage, t(60));
        db.save_learned_weight(&l).unwrap();
        assert_eq!(db.load_learned_weight("hearth:cargo test").unwrap(), Some(l));

        db.conn
            .execute(
                "INSERT INTO anvil_slots (id, holder, repo, command, kind, cores, ram_mb, disk, exclusive, pid,
                   state, lease_expires_at, created_at)
                 VALUES (7, 'future', 'x', 'y', 'render', 1, 1, 'light', 0, 0, 'queued', ?1, ?1)",
                params![t(0).to_rfc3339()],
            )
            .unwrap();
        assert!(db.load_live_anvil_slots().unwrap().is_empty(), "an unknown kind is not guessed");
    }

    #[test]
    fn reopening_a_v2_database_keeps_its_rows() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        let l = LearnedWeight::first(
            "k",
            crate::anvil::Usage { peak_cores: 1.0, peak_ram_mb: 1.0, disk_mb: 0.0, secs: 1.0 },
            t(0),
        );
        HearthDb::open_path(&path).unwrap().save_learned_weight(&l).unwrap();
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
        assert_eq!(db.load_learned_weight("k").unwrap(), Some(l));
    }
}

#[cfg(test)]
mod night_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn night_flags_round_trip() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let mut s = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
        let req = |holder: &str| super::super::slot::SlotRequest {
            holder: holder.into(),
            provider: None,
            repo: "lore".into(),
            command: "bench".into(),
            kind: JobKind::Bench,
            weight: JobKind::Bench.default_weight(),
            pid: 1,
            expected_secs: None,
        };
        let now = Utc::now();
        let (a, b) = (s.request(req("a"), now), s.request(req("b"), now));
        s.set_night(a, true, false);
        s.set_night(b, false, true);
        for slot in s.slots() {
            db.save_anvil_slot(slot).unwrap();
        }
        let back = db.load_live_anvil_slots().unwrap();
        assert_eq!((back[0].night_only, back[0].night_skip), (true, false));
        assert_eq!((back[1].night_only, back[1].night_skip), (false, true));
    }

    #[test]
    fn a_v4_database_migrates_to_v5_and_its_queued_slots_read_night_only_0() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        {
            // Make a v4 file: the v5 columns gone, the version stamp back at 4, a bench already waiting.
            let db = HearthDb::open_path(&path).unwrap();
            db.conn.execute_batch("ALTER TABLE anvil_slots DROP COLUMN night_only; ALTER TABLE anvil_slots DROP COLUMN night_skip;").unwrap();
            db.conn.execute("UPDATE schema_meta SET value = '4' WHERE key = 'schema_version'", []).unwrap();
            db.conn
                .execute(
                    "INSERT INTO anvil_slots (id, holder, repo, command, kind, cores, ram_mb, disk, exclusive, pid,
                       state, lease_expires_at, created_at)
                     VALUES (3, 'lore', 'lore', 'bench x', 'bench', 0, 0, 'heavy', 1, 0, 'queued', ?1, ?1)",
                    params![Utc::now().to_rfc3339()],
                )
                .unwrap();
            assert_eq!(db.schema_version(), 4);
        }
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
        let queued = db.load_live_anvil_slots().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!((queued[0].id, queued[0].night_only, queued[0].night_skip), (3, false, false));
        // Opening again changes nothing.
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.load_live_anvil_slots().unwrap().len(), 1);
    }
}
