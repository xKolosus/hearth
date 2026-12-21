//! Delegation links in hearth.db (`delegations`, schema v4): which session handed work to which. The lead tree
//! (`delegation.rs`) reads them as a `child -> parent` map. Mail is pruned once read, so links live here.

use super::HearthDb;
use chrono::{DateTime, Utc};
use rusqlite::params;
use std::collections::{HashMap, HashSet};

/// How a link came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelegationSource {
    /// `hearth msg --needs write|build`.
    Mail,
    /// A Hearth handoff into a new session.
    Handoff,
    /// A run started from Hearth for another session.
    Run,
    /// `hearth delegate`.
    Manual,
}

impl DelegationSource {
    pub const ALL: [DelegationSource; 4] =
        [DelegationSource::Mail, DelegationSource::Handoff, DelegationSource::Run, DelegationSource::Manual];

    /// The source's text in hearth.db.
    pub fn db_text(self) -> &'static str {
        match self {
            DelegationSource::Mail => "mail",
            DelegationSource::Handoff => "handoff",
            DelegationSource::Run => "run",
            DelegationSource::Manual => "manual",
        }
    }

    /// The inverse of [`DelegationSource::db_text`], ignoring case and spaces; `None` for anything else.
    pub fn from_db_text(s: &str) -> Option<DelegationSource> {
        let s = s.trim().to_ascii_lowercase();
        DelegationSource::ALL.into_iter().find(|d| d.db_text() == s)
    }
}

pub(crate) fn migrate_v4(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS delegations (
             child_id TEXT NOT NULL,
             parent_id TEXT NOT NULL,
             source TEXT NOT NULL,
             created_at TEXT NOT NULL,
             ended_at TEXT,
             mission_id TEXT,
             PRIMARY KEY (child_id, parent_id)
         );",
    )
    .map_err(|e| format!("sqlite migrate delegations: {e}"))
}

impl HearthDb {
    /// Hangs `child` under `parent`. Re-delegating refreshes the time and reopens an ended link. Returns false,
    /// writing nothing, for a link to itself or one that would make a loop (`parent` already hangs under `child`).
    pub fn record_delegation(
        &self,
        child: &str,
        parent: &str,
        source: DelegationSource,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        let (child, parent) = (child.trim(), parent.trim());
        if child.is_empty() || parent.is_empty() || child == parent {
            return Ok(false);
        }
        // Walk up from the parent through open links: reaching the child would close a loop.
        let open = self.open_edges()?;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack = vec![parent];
        while let Some(node) = stack.pop() {
            if node == child {
                return Ok(false);
            }
            if !seen.insert(node) {
                continue;
            }
            if let Some(ups) = open.get(node) {
                stack.extend(ups.iter().map(|(p, _)| p.as_str()));
            }
        }
        self.conn
            .execute(
                "INSERT INTO delegations (child_id, parent_id, source, created_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, NULL)
                 ON CONFLICT(child_id, parent_id) DO UPDATE SET
                     source = excluded.source, created_at = excluded.created_at, ended_at = NULL",
                params![child, parent, source.db_text(), now.to_rfc3339()],
            )
            .map_err(|e| format!("record delegation: {e}"))?;
        Ok(true)
    }

    /// Ends the open link(s) of `child`: the one to `parent`, or all. Returns how many were open.
    pub fn end_delegation(&self, child: &str, parent: Option<&str>, now: DateTime<Utc>) -> Result<usize, String> {
        let at = now.to_rfc3339();
        let child = child.trim();
        let n = match parent.map(str::trim) {
            Some(p) => self.conn.execute(
                "UPDATE delegations SET ended_at = ?1 WHERE child_id = ?2 AND parent_id = ?3 AND ended_at IS NULL",
                params![at, child, p],
            ),
            None => self.conn.execute(
                "UPDATE delegations SET ended_at = ?1 WHERE child_id = ?2 AND ended_at IS NULL",
                params![at, child],
            ),
        };
        n.map_err(|e| format!("end delegation: {e}"))
    }

    /// Each child's parent by its newest open link.
    pub fn open_delegations(&self) -> Result<HashMap<String, String>, String> {
        let mut map = HashMap::new();
        for (child, ups) in self.open_edges()? {
            if let Some((parent, _)) = ups.into_iter().max_by(|a, b| a.1.cmp(&b.1)) {
                map.insert(child, parent);
            }
        }
        Ok(map)
    }

    /// The sessions an agent started through Hearth, each with the session that started it. Unlike mail between two
    /// sessions of their own, these belong under their starter in a list.
    pub fn started_sessions(&self) -> Result<HashMap<String, String>, String> {
        let read = || -> rusqlite::Result<HashMap<String, String>> {
            let mut stmt = self.conn.prepare(
                "SELECT child_id, parent_id FROM delegations WHERE ended_at IS NULL AND source = ?1 ORDER BY created_at",
            )?;
            let rows = stmt.query_map([DelegationSource::Run.db_text()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        };
        read().map_err(|e| format!("started sessions: {e}"))
    }

    /// Every open link as `child -> [(parent, created_at)]`.
    fn open_edges(&self) -> Result<HashMap<String, Vec<(String, String)>>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT child_id, parent_id, created_at FROM delegations WHERE ended_at IS NULL ORDER BY rowid")
            .map_err(|e| format!("open delegations: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map_err(|e| format!("open delegations: {e}"))?;
        let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (c, p, t) in rows.flatten() {
            out.entry(c).or_default().push((p, t));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 19, 9, 0, 0).unwrap() + chrono::Duration::seconds(secs)
    }

    fn open(dir: &TempDir) -> HearthDb {
        HearthDb::open_path(&dir.path().join("hearth.db")).unwrap()
    }

    #[test]
    fn only_a_run_counts_as_started_by_its_parent() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        db.record_delegation("mailed", "lead", DelegationSource::Mail, t(0)).unwrap();
        db.record_delegation("run", "lead", DelegationSource::Run, t(1)).unwrap();
        let started = db.started_sessions().unwrap();
        assert_eq!(started, HashMap::from([("run".to_string(), "lead".to_string())]));
    }

    #[test]
    fn source_text_round_trips() {
        for s in DelegationSource::ALL {
            assert_eq!(DelegationSource::from_db_text(s.db_text()), Some(s));
        }
        assert_eq!(DelegationSource::from_db_text(" MAIL "), Some(DelegationSource::Mail));
        assert_eq!(DelegationSource::from_db_text("x"), None);
    }

    #[test]
    fn the_newest_open_link_wins() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        assert!(db.record_delegation("c", "p1", DelegationSource::Mail, t(0)).unwrap());
        assert!(db.record_delegation("c", "p2", DelegationSource::Manual, t(10)).unwrap());
        assert_eq!(db.open_delegations().unwrap().get("c").map(String::as_str), Some("p2"));
        // Re-delegating to the first refreshes it, so it is newest again.
        assert!(db.record_delegation("c", "p1", DelegationSource::Handoff, t(20)).unwrap());
        assert_eq!(db.open_delegations().unwrap().get("c").map(String::as_str), Some("p1"));
    }

    #[test]
    fn ending_closes_one_link_or_all() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        db.record_delegation("c", "p1", DelegationSource::Mail, t(0)).unwrap();
        db.record_delegation("c", "p2", DelegationSource::Mail, t(10)).unwrap();
        assert_eq!(db.end_delegation("c", Some("p2"), t(20)).unwrap(), 1);
        assert_eq!(db.open_delegations().unwrap().get("c").map(String::as_str), Some("p1"));
        assert_eq!(db.end_delegation("c", None, t(30)).unwrap(), 1);
        assert!(db.open_delegations().unwrap().is_empty());
        assert_eq!(db.end_delegation("c", None, t(40)).unwrap(), 0);
    }

    #[test]
    fn a_link_to_itself_is_refused() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        assert!(!db.record_delegation("a", "a", DelegationSource::Manual, t(0)).unwrap());
        assert!(db.open_delegations().unwrap().is_empty());
    }

    #[test]
    fn a_loop_is_refused() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        assert!(db.record_delegation("a", "b", DelegationSource::Manual, t(0)).unwrap());
        assert!(!db.record_delegation("b", "a", DelegationSource::Manual, t(1)).unwrap());
        assert_eq!(db.open_delegations().unwrap().len(), 1);

        // a under b, b under c: c under a would close a three-step loop.
        assert!(db.record_delegation("b", "c", DelegationSource::Manual, t(2)).unwrap());
        assert!(!db.record_delegation("c", "a", DelegationSource::Manual, t(3)).unwrap());
        assert!(!db.open_delegations().unwrap().contains_key("c"));
    }

    #[test]
    fn re_delegating_after_an_end_reopens_the_link() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        db.record_delegation("c", "p", DelegationSource::Mail, t(0)).unwrap();
        db.end_delegation("c", None, t(5)).unwrap();
        assert!(db.open_delegations().unwrap().is_empty());
        assert!(db.record_delegation("c", "p", DelegationSource::Manual, t(10)).unwrap());
        assert_eq!(db.open_delegations().unwrap().get("c").map(String::as_str), Some("p"));
    }

    #[test]
    fn an_ended_link_no_longer_blocks_a_reverse_link() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        db.record_delegation("a", "b", DelegationSource::Manual, t(0)).unwrap();
        db.end_delegation("a", None, t(1)).unwrap();
        assert!(db.record_delegation("b", "a", DelegationSource::Manual, t(2)).unwrap());
    }
}
