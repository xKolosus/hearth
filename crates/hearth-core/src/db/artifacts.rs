//! The local artifacts index in hearth.db (`artifact_index`, schema v7): plans, docs, HTML previews, data files,
//! images and diagrams any agent session produced, across providers. Files stay where they are and are never
//! uploaded; a row holds the path, what it is, which session made it, and the project it belongs to.
//!
//! The table is `artifact_index`, not `artifacts`: `artifacts` has held the image gallery's cache since v1 with other
//! columns, and Hearth builds from before v7 still write that shape, so v7 only adds a table (as every migration
//! since v2 did).
//!
//! Rows whose file vanished stay, flagged `missing`, for [`MISSING_KEEP_SECS`], then go.

use super::HearthDb;
use crate::model::SessionRecord;
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// A vanished file's row is kept this long (7 days) before it is deleted.
pub const MISSING_KEEP_SECS: i64 = 7 * 24 * 60 * 60;
/// `last_seen` moves only when it is at least this old, so a quiet pass writes (almost) nothing.
pub const LAST_SEEN_STEP_SECS: i64 = 60 * 60;
const LAST_PASS_KEY: &str = "artifact_index_last_pass";

pub(crate) fn migrate_v7(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS artifact_index (
             path TEXT PRIMARY KEY,
             display_path TEXT NOT NULL,
             kind TEXT NOT NULL,
             title TEXT NOT NULL,
             provider TEXT NOT NULL,
             session_id TEXT NOT NULL,
             session_cwd TEXT,
             project TEXT,
             private INTEGER NOT NULL DEFAULT 0,
             size INTEGER NOT NULL DEFAULT 0,
             mtime INTEGER NOT NULL DEFAULT 0,
             first_seen INTEGER NOT NULL,
             last_seen INTEGER NOT NULL,
             sha256 TEXT,
             missing INTEGER NOT NULL DEFAULT 0,
             missing_since INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_artifact_index_session ON artifact_index(session_id);
         CREATE INDEX IF NOT EXISTS idx_artifact_index_project ON artifact_index(project);
         CREATE INDEX IF NOT EXISTS idx_artifact_index_mtime ON artifact_index(mtime DESC);",
    )
    .map_err(|e| format!("sqlite migrate artifact_index: {e}"))
}

/// One file as the indexer found it, ready to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRow {
    /// Normalised key (`artifact_scan::normalize_path_key`).
    pub key: String,
    /// The path as found on disk, to open it.
    pub path: String,
    pub kind: String,
    pub title: String,
    pub provider: String,
    pub session_id: String,
    /// The producing session's folder (canonical), so later passes can place the row in a project again.
    pub session_cwd: Option<String>,
    pub project: Option<String>,
    pub private: bool,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
    pub sha256: Option<String>,
}

/// What the index already knows of a file, for the incremental check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactStamp {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub last_seen: i64,
    pub missing: bool,
    pub session_cwd: Option<String>,
    pub project: Option<String>,
    pub private: bool,
    pub title: String,
}

/// A row placed in another project (or none) by the current config, with the title it now shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reprojected {
    pub key: String,
    pub project: Option<String>,
    pub private: bool,
    pub title: String,
}

/// Everything one pass changes, written in one transaction.
#[derive(Debug, Clone, Default)]
pub struct ArtifactChanges {
    /// New or changed files.
    pub upserts: Vec<ArtifactRow>,
    /// Unchanged files seen again (keys).
    pub seen: Vec<String>,
    /// Files no longer on disk (keys).
    pub vanished: Vec<String>,
    /// Rows to drop at once: the path now matches an exclusion.
    pub dropped: Vec<String>,
    /// Rows whose project or private flag changed with the config.
    pub reprojected: Vec<Reprojected>,
}

/// What a pass wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ApplyCounts {
    pub upserted: usize,
    pub touched: usize,
    pub marked_missing: usize,
    pub deleted: usize,
    pub reprojected: usize,
}

/// One row as the list, the CLI's `--json` and the MCP tool show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexedArtifact {
    pub path: String,
    pub kind: String,
    pub title: String,
    pub provider: String,
    pub session_id: String,
    pub project: Option<String>,
    pub private: bool,
    pub size: u64,
    pub mtime: Option<String>,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub sha256: Option<String>,
    pub missing: bool,
}

/// One session's non-image rows for a viewer: the newest `rows` (up to the limit asked) and how many there are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SessionFiles {
    pub rows: Vec<IndexedArtifact>,
    /// Present non-image rows of the session, including those past the limit.
    pub total: usize,
}

/// Filters for [`HearthDb::query_artifacts`]; all optional, combined with AND. Newest file first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtifactQuery {
    pub session: Option<String>,
    pub project: Option<String>,
    /// Text searched (case-insensitive for ASCII) in the title and the path.
    pub search: Option<String>,
    /// 0 means the default (200); capped at 1000.
    pub limit: usize,
    pub include_missing: bool,
    /// Leave rows of private projects out (the MCP tool always does).
    pub exclude_private: bool,
}

fn iso(secs: i64) -> Option<String> {
    (secs > 0).then(|| Utc.timestamp_opt(secs, 0).single()).flatten().map(|t: DateTime<Utc>| t.to_rfc3339())
}

/// `%`, `_` and `\` taken literally in a `LIKE ... ESCAPE '\'` pattern.
fn like_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// A row of the `SELECT display_path, kind, title, provider, session_id, project, private, size, mtime,
/// first_seen, last_seen, sha256, missing` the queries share.
fn indexed_artifact(r: &rusqlite::Row<'_>) -> rusqlite::Result<IndexedArtifact> {
    Ok(IndexedArtifact {
        path: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        provider: r.get(3)?,
        session_id: r.get(4)?,
        project: r.get(5)?,
        private: r.get::<_, i64>(6)? != 0,
        size: r.get::<_, i64>(7)?.max(0) as u64,
        mtime: iso(r.get(8)?),
        first_seen: iso(r.get(9)?),
        last_seen: iso(r.get(10)?),
        sha256: r.get(11)?,
        missing: r.get::<_, i64>(12)? != 0,
    })
}

impl HearthDb {
    /// Every row's stamp, keyed by normalised path.
    pub fn artifact_stamps(&self) -> Result<HashMap<String, ArtifactStamp>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path, display_path, size, mtime, last_seen, missing, session_cwd, project, private, title
                 FROM artifact_index",
            )
            .map_err(|e| format!("query artifact stamps: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    ArtifactStamp {
                        path: r.get(1)?,
                        size: r.get::<_, i64>(2)?.max(0) as u64,
                        mtime: r.get(3)?,
                        last_seen: r.get(4)?,
                        missing: r.get::<_, i64>(5)? != 0,
                        session_cwd: r.get(6)?,
                        project: r.get(7)?,
                        private: r.get::<_, i64>(8)? != 0,
                        title: r.get(9)?,
                    },
                ))
            })
            .map_err(|e| format!("map artifact stamps: {e}"))?;
        Ok(rows.flatten().collect())
    }

    /// Writes one pass's changes in one transaction and drops rows missing for longer than [`MISSING_KEEP_SECS`].
    /// A new row's session is the first one found to produce the file; later sessions do not take it over.
    /// `complete`: the pass looked at everything it meant to, so the last-pass time moves (an incomplete pass leaves
    /// it, and the next pass starts from the same point).
    pub fn apply_artifact_changes(&mut self, changes: &ArtifactChanges, now: i64, complete: bool) -> Result<ApplyCounts, String> {
        let tx = self.conn.transaction().map_err(|e| format!("sqlite tx begin: {e}"))?;
        let mut counts = ApplyCounts::default();
        {
            let mut up = tx
                .prepare(
                    "INSERT INTO artifact_index (path, display_path, kind, title, provider, session_id, project, private,
                        size, mtime, first_seen, last_seen, sha256, missing, missing_since, session_cwd)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, 0, NULL, ?13)
                     ON CONFLICT(path) DO UPDATE SET
                        display_path = excluded.display_path,
                        kind = excluded.kind,
                        title = excluded.title,
                        project = excluded.project,
                        private = excluded.private,
                        size = excluded.size,
                        mtime = excluded.mtime,
                        last_seen = excluded.last_seen,
                        sha256 = excluded.sha256,
                        missing = 0,
                        missing_since = NULL,
                        session_cwd = COALESCE(artifact_index.session_cwd, excluded.session_cwd)",
                )
                .map_err(|e| format!("prepare artifact upsert: {e}"))?;
            for r in &changes.upserts {
                counts.upserted += up
                    .execute(params![
                        r.key,
                        r.path,
                        r.kind,
                        r.title,
                        r.provider,
                        r.session_id,
                        r.project,
                        r.private as i64,
                        r.size.min(i64::MAX as u64) as i64,
                        r.mtime,
                        now,
                        r.sha256,
                        r.session_cwd,
                    ])
                    .map_err(|e| format!("upsert artifact: {e}"))?;
            }
            let mut touch = tx
                .prepare(
                    "UPDATE artifact_index SET last_seen = ?2, missing = 0, missing_since = NULL
                     WHERE path = ?1 AND (missing != 0 OR last_seen <= ?2 - ?3)",
                )
                .map_err(|e| format!("prepare artifact touch: {e}"))?;
            for key in &changes.seen {
                counts.touched +=
                    touch.execute(params![key, now, LAST_SEEN_STEP_SECS]).map_err(|e| format!("touch artifact: {e}"))?;
            }
            let mut gone = tx
                .prepare("UPDATE artifact_index SET missing = 1, missing_since = ?2 WHERE path = ?1 AND missing = 0")
                .map_err(|e| format!("prepare artifact missing: {e}"))?;
            for key in &changes.vanished {
                counts.marked_missing += gone.execute(params![key, now]).map_err(|e| format!("mark missing: {e}"))?;
            }
            let mut del = tx
                .prepare("DELETE FROM artifact_index WHERE path = ?1")
                .map_err(|e| format!("prepare artifact delete: {e}"))?;
            for key in &changes.dropped {
                counts.deleted += del.execute(params![key]).map_err(|e| format!("delete artifact: {e}"))?;
            }
            let mut place = tx
                .prepare("UPDATE artifact_index SET project = ?2, private = ?3, title = ?4 WHERE path = ?1")
                .map_err(|e| format!("prepare artifact project: {e}"))?;
            for r in &changes.reprojected {
                counts.reprojected += place
                    .execute(params![r.key, r.project, r.private as i64, r.title])
                    .map_err(|e| format!("place artifact: {e}"))?;
            }
        }
        counts.deleted += tx
            .execute(
                "DELETE FROM artifact_index WHERE missing != 0 AND missing_since IS NOT NULL AND missing_since < ?1",
                params![now - MISSING_KEEP_SECS],
            )
            .map_err(|e| format!("purge missing artifacts: {e}"))?;
        if complete {
            tx.execute(
                "INSERT INTO schema_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![LAST_PASS_KEY, now.to_string()],
            )
            .map_err(|e| format!("artifact pass time: {e}"))?;
        }
        tx.commit().map_err(|e| format!("sqlite tx commit: {e}"))?;
        Ok(counts)
    }

    /// When the last pass finished (unix seconds), if one ever did.
    pub fn artifact_index_last_pass(&self) -> Option<i64> {
        self.conn
            .query_row("SELECT value FROM schema_meta WHERE key = ?1", params![LAST_PASS_KEY], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
    }

    /// Rows matching `q`, newest file first.
    pub fn query_artifacts(&self, q: &ArtifactQuery) -> Result<Vec<IndexedArtifact>, String> {
        let mut clauses: Vec<&str> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        if !q.include_missing {
            clauses.push("missing = 0");
        }
        if q.exclude_private {
            clauses.push("private = 0");
        }
        if let Some(s) = q.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            clauses.push("session_id = ?");
            args.push(s.to_string());
        }
        if let Some(p) = q.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            clauses.push("project = ? COLLATE NOCASE");
            args.push(p.to_string());
        }
        if let Some(t) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            clauses.push("(title LIKE ? ESCAPE '\\' OR display_path LIKE ? ESCAPE '\\')");
            let pat = like_pattern(t);
            args.push(pat.clone());
            args.push(pat);
        }
        let limit = match q.limit {
            0 => 200,
            n => n.min(1000),
        };
        let filter = if clauses.is_empty() { String::new() } else { format!("WHERE {}", clauses.join(" AND ")) };
        let sql = format!(
            "SELECT display_path, kind, title, provider, session_id, project, private, size, mtime, first_seen,
                    last_seen, sha256, missing
             FROM artifact_index {filter}
             ORDER BY mtime DESC, display_path
             LIMIT {limit}"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("query artifacts: {e}"))?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), indexed_artifact)
            .map_err(|e| format!("map artifacts: {e}"))?;
        Ok(rows.flatten().collect())
    }

    /// One session's present rows that are not images (those show as thumbnails), newest file first, at most
    /// `limit` (at least 1, capped at 1000), with the total. The kind is filtered in SQL, so a session with many
    /// newer screenshots still shows its plans and docs.
    pub fn session_files(&self, session_id: &str, limit: usize) -> Result<SessionFiles, String> {
        const WHERE: &str = "WHERE session_id = ?1 AND missing = 0 AND kind != 'image'";
        let total: i64 = self
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM artifact_index {WHERE}"), params![session_id], |r| r.get(0))
            .map_err(|e| format!("count session artifacts: {e}"))?;
        let sql = format!(
            "SELECT display_path, kind, title, provider, session_id, project, private, size, mtime, first_seen,
                    last_seen, sha256, missing
             FROM artifact_index {WHERE}
             ORDER BY mtime DESC, display_path
             LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| format!("query session artifacts: {e}"))?;
        let limit = limit.clamp(1, 1000) as i64;
        let rows = stmt
            .query_map(params![session_id, limit], indexed_artifact)
            .map_err(|e| format!("map session artifacts: {e}"))?;
        Ok(SessionFiles { rows: rows.flatten().collect(), total: total.max(0) as usize })
    }

    pub fn artifacts_by_session(&self, session_id: &str) -> Result<Vec<IndexedArtifact>, String> {
        self.query_artifacts(&ArtifactQuery { session: Some(session_id.to_string()), ..ArtifactQuery::default() })
    }

    pub fn artifacts_by_project(&self, project: &str) -> Result<Vec<IndexedArtifact>, String> {
        self.query_artifacts(&ArtifactQuery { project: Some(project.to_string()), ..ArtifactQuery::default() })
    }

    pub fn recent_artifacts(&self, limit: usize) -> Result<Vec<IndexedArtifact>, String> {
        self.query_artifacts(&ArtifactQuery { limit: limit.max(1), ..ArtifactQuery::default() })
    }

    pub fn search_artifacts(&self, text: &str) -> Result<Vec<IndexedArtifact>, String> {
        self.query_artifacts(&ArtifactQuery { search: Some(text.to_string()), ..ArtifactQuery::default() })
    }

    /// Rows whose file is present, per provider.
    pub fn artifact_counts_by_provider(&self) -> Result<BTreeMap<String, usize>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT provider, COUNT(*) FROM artifact_index WHERE missing = 0 GROUP BY provider")
            .map_err(|e| format!("count artifacts: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize)))
            .map_err(|e| format!("count artifacts: {e}"))?;
        Ok(rows.flatten().collect())
    }

    /// The most recently updated sessions as stored by the last snapshot sync, for the indexer.
    pub fn recent_session_records(&self, limit: usize) -> Vec<SessionRecord> {
        let Ok(mut stmt) = self.conn.prepare(&format!(
            "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                    last_role, last_message, recent_messages_json, started_at, updated_at,
                    last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                    source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                    last_meta_json, archived, pinned, notes, pending_questions_json, custom_title
             FROM sessions ORDER BY updated_at DESC LIMIT {}",
            limit.max(1)
        )) else {
            return Vec::new();
        };
        let records: Vec<SessionRecord> =
            stmt.query_map([], super::row_to_session_record).map(|rows| rows.flatten().collect()).unwrap_or_default();
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn row(key: &str, title: &str, session: &str, project: Option<&str>, mtime: i64) -> ArtifactRow {
        ArtifactRow {
            key: key.to_lowercase(),
            path: key.to_string(),
            kind: "plan".into(),
            title: title.into(),
            provider: "anthropic".into(),
            session_id: session.into(),
            project: project.map(str::to_string),
            private: project == Some("secret-proj"),
            size: 10,
            mtime,
            sha256: None,
            session_cwd: None,
        }
    }

    fn open() -> (TempDir, HearthDb) {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn a_v6_database_gains_the_index_and_keeps_the_gallery_table() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hearth.db");
        {
            // A v6 file: no artifact_index, the version stamp at 6, one gallery row in the v1 `artifacts` table.
            let db = HearthDb::open_path(&path).unwrap();
            db.conn.execute_batch("DROP TABLE artifact_index;").unwrap();
            db.conn.execute("UPDATE schema_meta SET value = '6' WHERE key = 'schema_version'", []).unwrap();
            db.conn
                .execute(
                    "INSERT INTO artifacts (path, name, repo_name, provider, session_id, prompt, modified_at)
                     VALUES ('D:/img.png', 'img.png', 'hearth', 'google', 's', 'p', NULL)",
                    [],
                )
                .unwrap();
            assert_eq!(db.schema_version(), 6);
        }
        let mut db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.schema_version(), crate::db::SCHEMA_VERSION);
        let gallery: i64 = db.conn.query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0)).unwrap();
        assert_eq!(gallery, 1);
        let changes = ArtifactChanges { upserts: vec![row("D:/a/p.md", "P", "s", None, 1)], ..Default::default() };
        db.apply_artifact_changes(&changes, 10, true).unwrap();
        let indexes: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'artifact_index'
                   AND name IN ('idx_artifact_index_session', 'idx_artifact_index_project', 'idx_artifact_index_mtime')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 3);
        // Opening again changes nothing.
        let db = HearthDb::open_path(&path).unwrap();
        assert_eq!(db.recent_artifacts(5).unwrap().len(), 1);
    }

    #[test]
    fn queries_filter_by_session_project_and_text_newest_first() {
        let (_d, mut db) = open();
        let changes = ArtifactChanges {
            upserts: vec![
                row("D:/a/plan.md", "Rollout plan", "s1", Some("hearth"), 100),
                row("D:/a/spec.html", "Gateway spec", "s1", Some("hearth"), 300),
                row("D:/b/100%_done.md", "Notes", "s2", Some("secret-proj"), 200),
            ],
            ..ArtifactChanges::default()
        };
        assert_eq!(db.apply_artifact_changes(&changes, 1_000, true).unwrap().upserted, 3);

        let titles = |v: Vec<IndexedArtifact>| v.into_iter().map(|a| a.title).collect::<Vec<_>>();
        assert_eq!(titles(db.recent_artifacts(10).unwrap()), ["Gateway spec", "Notes", "Rollout plan"]);
        assert_eq!(titles(db.artifacts_by_session("s1").unwrap()), ["Gateway spec", "Rollout plan"]);
        assert_eq!(titles(db.artifacts_by_project("HEARTH").unwrap()), ["Gateway spec", "Rollout plan"]);
        assert_eq!(titles(db.search_artifacts("rollout").unwrap()), ["Rollout plan"]);
        assert_eq!(titles(db.search_artifacts("spec.html").unwrap()), ["Gateway spec"]);
        // `%` and `_` are literal.
        assert_eq!(titles(db.search_artifacts("100%_").unwrap()), ["Notes"]);
        assert!(db.search_artifacts("1_0").unwrap().is_empty(), "an unescaped _ would match 100");
        assert!(db.search_artifacts("a%z").unwrap().is_empty());
        let private = db.artifacts_by_project("secret-proj").unwrap();
        assert!(private[0].private);
        assert_eq!(private[0].first_seen.as_deref(), iso(1_000).as_deref());
        assert_eq!(db.artifact_index_last_pass(), Some(1_000));

        // The MCP view leaves private rows out; the default view keeps them.
        let public = db.query_artifacts(&ArtifactQuery { exclude_private: true, ..Default::default() }).unwrap();
        assert_eq!(titles(public), ["Gateway spec", "Rollout plan"]);

        // An incomplete pass writes its rows but leaves the last-pass time.
        db.apply_artifact_changes(&ArtifactChanges::default(), 2_000, false).unwrap();
        assert_eq!(db.artifact_index_last_pass(), Some(1_000));

        // A row placed in another project by the config.
        let moved = Reprojected { key: "d:/a/plan.md".into(), project: Some("secret-proj".into()), private: true, title: "plan.md".into() };
        let n = db.apply_artifact_changes(&ArtifactChanges { reprojected: vec![moved], ..Default::default() }, 3_000, true).unwrap();
        assert_eq!(n.reprojected, 1);
        let p = &db.artifacts_by_project("secret-proj").unwrap();
        assert!(p.iter().any(|a| a.title == "plan.md" && a.private));
    }

    #[test]
    fn vanished_rows_are_flagged_kept_seven_days_then_deleted() {
        let (_d, mut db) = open();
        let now = 2_000_000;
        db.apply_artifact_changes(
            &ArtifactChanges { upserts: vec![row("D:/a/x.md", "X", "s", None, 1)], ..ArtifactChanges::default() },
            now,
            true,
        )
        .unwrap();
        let gone = ArtifactChanges { vanished: vec!["d:/a/x.md".into()], ..ArtifactChanges::default() };
        assert_eq!(db.apply_artifact_changes(&gone, now + 10, true).unwrap().marked_missing, 1);
        assert!(db.recent_artifacts(10).unwrap().is_empty(), "missing rows are hidden by default");
        let all = db.query_artifacts(&ArtifactQuery { include_missing: true, ..ArtifactQuery::default() }).unwrap();
        assert!(all[0].missing);

        // Six days later it is still there; past seven it goes.
        let quiet = ArtifactChanges::default();
        assert_eq!(db.apply_artifact_changes(&quiet, now + 6 * 86_400, true).unwrap().deleted, 0);
        assert_eq!(db.apply_artifact_changes(&quiet, now + 10 + MISSING_KEEP_SECS + 1, true).unwrap().deleted, 1);
        assert!(db.artifact_stamps().unwrap().is_empty());
    }

    #[test]
    fn a_file_seen_again_comes_back_and_keeps_its_first_session() {
        let (_d, mut db) = open();
        db.apply_artifact_changes(
            &ArtifactChanges { upserts: vec![row("D:/a/x.md", "X", "first", None, 1)], ..ArtifactChanges::default() },
            100,
            true,
        )
        .unwrap();
        db.apply_artifact_changes(&ArtifactChanges { vanished: vec!["d:/a/x.md".into()], ..Default::default() }, 200, true)
            .unwrap();
        let back = ArtifactChanges { seen: vec!["d:/a/x.md".into()], ..ArtifactChanges::default() };
        assert_eq!(db.apply_artifact_changes(&back, 300, true).unwrap().touched, 1);
        // A quiet pass soon after writes nothing for it.
        assert_eq!(db.apply_artifact_changes(&back, 301, true).unwrap().touched, 0);
        let mut changed = row("D:/a/x.md", "X2", "second", None, 5);
        changed.size = 99;
        db.apply_artifact_changes(&ArtifactChanges { upserts: vec![changed], ..Default::default() }, 400, true).unwrap();
        let a = &db.recent_artifacts(5).unwrap()[0];
        assert_eq!((a.title.as_str(), a.session_id.as_str(), a.size, a.missing), ("X2", "first", 99, false));
        assert_eq!(a.first_seen, iso(100));
    }
}
