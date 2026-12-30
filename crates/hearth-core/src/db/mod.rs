//! Embedded SQLite relational store (`~/.hearth/hearth.db`, WAL mode) for Hearth.
//!
//! Responsibilities:
//! - Instant cold startup (< 20 ms) by serving the last indexed `WorkspaceSnapshot` before
//!   background delta sync touches any JSONL transcript on disk.
//! - Persistent incremental `(source_path, file_len, mtime_ns)` cache across restarts so only
//!   transcripts that actually changed on disk are re-parsed.
//! - Relational persistence for user-owned metadata: `archived`, `pinned`, per-session `notes`,
//!   `queued_messages` (surviving restarts for both Antigravity & Claude), `quota_snapshots`,
//!   `artifacts`, and `remote_devices` (for upcoming mobile remote control).
//! - Security: 100% parameterized SQL, WAL + `busy_timeout` for safe multi-process sharing
//!   (`hearth-desktop`, `hearth`, `hearth-mcp`), user-only directory ACLs, zero plaintext secrets,
//!   and full transcript bodies kept out of SQLite (streamed on-demand by `history.rs`).

mod artifacts;
mod delegations;
mod projects;
mod queue;
mod sessions;
mod worktrees;

pub use artifacts::{
    ApplyCounts, ArtifactChanges, ArtifactQuery, ArtifactRow, ArtifactStamp, IndexedArtifact, Reprojected, SessionFiles,
    LAST_SEEN_STEP_SECS,
    MISSING_KEEP_SECS,
};
pub use delegations::DelegationSource;
pub use projects::ProjectRow;
pub use worktrees::{TrackedWorktree, WorktreeStatus};

#[cfg(test)]
mod tests;

use crate::model::{
    hide_console_window, LiveState, MessagePreview, Provider, QuestionPrompt, SessionRecord, SessionStatus,
    TokenUsage,
};
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// v2 (13 Dec 2026) adds Anvil's slots and learned weights and the agent mailbox; v1 tables are unchanged.
/// v3 (14 Dec 2026) adds the mailbox's reply depth, needs_action flag and auto_turns table; earlier tables are unchanged.
/// v4 (19 Dec 2026) adds the `delegations` table (the lead tree's links); earlier tables are unchanged.
/// v5 (20 Dec 2026) adds `night_only` and `night_skip` to Anvil's slots (the night window); earlier columns are unchanged.
/// v6 adds the gateway's pairing codes and device tokens.
/// v7 (20 Dec 2026) adds `artifact_index`, the local artifacts index across providers; earlier tables are unchanged.
/// v8 (20 Dec 2026) adds `mail_events`, the mailbox's delivery records (routes, reads, holds); earlier tables are
/// unchanged.
/// v9 (22 Dec 2026) adds `failed` and `session` to Anvil's slots: why a job's command did not succeed, and who asked for it.
/// v10 (22 Dec 2026) adds `name` to Anvil's slots: what a job is for, in the asker's words.
/// v11 (23 Dec 2026) adds the gateway's log, each phone's level and the wrong tries on a pairing code.
/// v12 (30 Dec 2026) adds nothing: `focus`'s tables and the session list's indexes came under v11, and `open` no longer looks
/// for what is missing in a database of the current version. So each new table, column or index needs a new version.
pub(super) const SCHEMA_VERSION: i64 = 12;

#[derive(Debug, Clone, Default)]
pub struct SessionUserPrefs {
    pub archived: bool,
    pub pinned: bool,
    pub notes: String,
    pub custom_title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DbCachedSession {
    pub source_path: PathBuf,
    pub file_len: u64,
    pub mtime_ns: i64,
    pub record: SessionRecord,
    pub last_meta_json: String,
}

#[derive(Debug, Clone)]
pub struct SessionSyncMeta {
    pub file_len: u64,
    pub mtime_ns: i64,
    pub last_meta_json: String,
}

pub struct HearthDb {
    pub(crate) conn: Connection,
}

/// Whether a store error says another writer held `hearth.db` past the wait (SQLite's "database is locked").
pub fn is_busy(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.contains("database is locked") || e.contains("database is busy")
}

impl HearthDb {
    /// Opens (and initializes/migrates) `~/.hearth/hearth.db` with WAL concurrency and private ACLs.
    pub fn open(paths: &HearthPaths) -> Result<Self, String> {
        let dir = &paths.hearth_state_dir;
        let newly_created = !dir.exists();
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("create state dir {}: {e}", dir.display()))?;
        if newly_created {
            restrict_private_dir(dir);
        }
        Self::open_path(&paths.db_path())
    }

    /// Opens an existing `hearth.db` read-only: it never creates `hearth.db` or its folder, runs no migration and
    /// the connection is `query_only` (SQLite may still create the `-wal` / `-shm` side files of a WAL database). For
    /// viewers that must never write (the desktop Inspector reading the artifacts index). Fails when `hearth.db` does
    /// not exist.
    pub fn open_read_only(paths: &HearthPaths) -> Result<Self, String> {
        let db_path = paths.db_path();
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&db_path, flags)
            .map_err(|e| format!("open sqlite read-only {}: {e}", db_path.display()))?;
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 2000;")
            .map_err(|e| format!("sqlite pragmas: {e}"))?;
        Ok(Self { conn })
    }

    /// Opens an existing `hearth.db` for a write that may be skipped (a hook's note): SQLite waits at most
    /// `busy_ms` for another writer, where [`HearthDb::open`] waits seconds. Fails when `hearth.db` does not exist
    /// (it is not created) and, like every other call on it, when the store stays busy past that time; see
    /// [`is_busy`].
    pub fn open_brief(paths: &HearthPaths, busy_ms: u32) -> Result<Self, String> {
        let db_path = paths.db_path();
        if !db_path.is_file() {
            return Err(format!("no {}", db_path.display()));
        }
        Self::open_path_with(&db_path, busy_ms)
    }

    pub fn open_path(db_path: &Path) -> Result<Self, String> {
        Self::open_path_with(db_path, 5000)
    }

    fn open_path_with(db_path: &Path, busy_ms: u32) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("open sqlite {}: {e}", db_path.display()))?;
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = {busy_ms};
             PRAGMA temp_store = MEMORY;"
        ))
        .map_err(|e| format!("sqlite pragmas: {e}"))?;

        let mut db = Self { conn };
        if !db.is_schema_current() {
            db.migrate()?;
        }
        Ok(db)
    }

    /// True when `schema_meta` already records at least [`SCHEMA_VERSION`], so `open` skips re-running all DDL
    /// migrations and needs no SQLite write lock during startup.
    fn is_schema_current(&self) -> bool {
        self.conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|v| v >= SCHEMA_VERSION)
    }

    fn migrate(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_meta (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS repos (
                     name TEXT PRIMARY KEY,
                     path TEXT,
                     remote TEXT,
                     updated_at TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS sessions (
                     id TEXT PRIMARY KEY,
                     provider TEXT NOT NULL,
                     model TEXT NOT NULL,
                     title TEXT NOT NULL,
                     repo_name TEXT NOT NULL,
                     cwd TEXT,
                     branch TEXT,
                     status_json TEXT NOT NULL,
                     last_role TEXT NOT NULL,
                     last_message TEXT NOT NULL,
                     recent_messages_json TEXT NOT NULL,
                     started_at TEXT,
                     updated_at TEXT,
                     last_turn_secs REAL,
                     active_secs REAL NOT NULL DEFAULT 0.0,
                     turn_count INTEGER NOT NULL DEFAULT 0,
                     tokens_json TEXT NOT NULL,
                     images_json TEXT NOT NULL,
                     source_path TEXT,
                     source_len INTEGER NOT NULL DEFAULT 0,
                     source_mtime_ns INTEGER NOT NULL DEFAULT 0,
                     is_subagent INTEGER NOT NULL DEFAULT 0,
                     parent_session_id TEXT,
                     last_meta_json TEXT NOT NULL DEFAULT '{}',
                     archived INTEGER NOT NULL DEFAULT 0,
                     pinned INTEGER NOT NULL DEFAULT 0,
                     notes TEXT NOT NULL DEFAULT '',
                     pending_questions_json TEXT NOT NULL DEFAULT '[]',
                     custom_title TEXT NOT NULL DEFAULT ''
                 );
                 CREATE INDEX IF NOT EXISTS idx_sessions_source_path ON sessions(source_path);
                 CREATE INDEX IF NOT EXISTS idx_sessions_repo ON sessions(repo_name);
                 CREATE INDEX IF NOT EXISTS idx_sessions_provider_updated ON sessions(provider, updated_at DESC);

                 CREATE TABLE IF NOT EXISTS artifacts (
                     path TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     repo_name TEXT NOT NULL,
                     provider TEXT NOT NULL,
                     session_id TEXT NOT NULL,
                     prompt TEXT NOT NULL,
                     modified_at TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_artifacts_repo ON artifacts(repo_name);

                 CREATE TABLE IF NOT EXISTS queued_messages (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     provider TEXT NOT NULL,
                     session_id TEXT,
                     repo_name TEXT NOT NULL,
                     cwd TEXT,
                     prompt TEXT NOT NULL,
                     attachments_json TEXT NOT NULL,
                     created_at TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS quota_snapshots (
                     provider TEXT NOT NULL,
                     bucket_id TEXT NOT NULL,
                     group_name TEXT NOT NULL,
                     name TEXT NOT NULL,
                     window TEXT NOT NULL,
                     remaining_fraction REAL NOT NULL,
                     reset_time TEXT,
                     description TEXT,
                     captured_at TEXT NOT NULL,
                     PRIMARY KEY (provider, bucket_id)
                 );

                 CREATE TABLE IF NOT EXISTS remote_devices (
                     device_id TEXT PRIMARY KEY,
                     label TEXT NOT NULL,
                     public_key_b64 TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     last_seen_at TEXT,
                     revoked INTEGER NOT NULL DEFAULT 0
                 );

                 CREATE TABLE IF NOT EXISTS worktrees (
                     path TEXT PRIMARY KEY,
                     repo_name TEXT NOT NULL,
                     repo_root TEXT NOT NULL,
                     branch TEXT NOT NULL,
                     slug TEXT NOT NULL,
                     session_id TEXT,
                     provider TEXT,
                     status TEXT NOT NULL DEFAULT 'active',
                     created_at TEXT NOT NULL,
                     cleaned_at TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_worktrees_status ON worktrees(status);",
            )
            .map_err(|e| format!("sqlite migrate: {e}"))?;
        // Backwards-compatible upgrade for existing v1/v2/v3 databases (no rows lost).
        let _ = self
            .conn
            .execute("ALTER TABLE sessions ADD COLUMN custom_title TEXT NOT NULL DEFAULT ''", []);
        // The live registry's view of each session (JSON of `LiveState`), written by serve; NULL when none runs.
        let _ = self.conn.execute("ALTER TABLE sessions ADD COLUMN live_json TEXT", []);
        // The session's plan and current step (JSON of `Work`).
        let _ = self.conn.execute("ALTER TABLE sessions ADD COLUMN work_json TEXT NOT NULL DEFAULT '{}'", []);
        // The list is read again for each change, and its rows are large: without these every read walks all of them.
        self.conn
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_list ON sessions(pinned DESC, (live_json IS NOT NULL) DESC, updated_at DESC, id);
                 CREATE INDEX IF NOT EXISTS idx_sessions_talks ON sessions(updated_at DESC, id) WHERE is_subagent = 0 AND turn_count > 1;",
            )
            .map_err(|e| format!("sqlite index sessions: {e}"))?;
        // v2: additive only, every statement idempotent.
        crate::anvil::store::migrate_v2(&self.conn)?;
        crate::mailbox::migrate_v2(&self.conn)?;
        crate::session_prefs::migrate_v2(&self.conn)?;
        // v3: additive too (the mailbox's depth, flag and auto_turns).
        crate::mailbox::migrate_v3(&self.conn)?;
        // v4: additive (the delegations table).
        delegations::migrate_v4(&self.conn)?;
        // v5: additive (two columns on anvil_slots, default 0).
        crate::anvil::store::migrate_v5(&self.conn)?;
        // v6: additive (the gateway's pairing codes and device tokens).
        crate::gateway::migrate_v6(&self.conn)?;
        // v7: additive (the artifacts index; the v1 `artifacts` table stays the gallery's).
        artifacts::migrate_v7(&self.conn)?;
        // v8: additive (the mailbox's delivery records).
        crate::mailbox::migrate_v8(&self.conn)?;
        // v9: additive (one column on anvil_slots, NULL).
        crate::anvil::store::migrate_v9(&self.conn)?;
        // v10: additive (one more column on anvil_slots, NULL).
        crate::anvil::store::migrate_v10(&self.conn)?;
        // v11: additive (the gateway's log, a phone's level, wrong tries on a code).
        crate::gateway::migrate_v11(&self.conn)?;

        self.conn
            .execute(
                "INSERT INTO schema_meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value
                 WHERE schema_meta.value IS NOT excluded.value",
                params![SCHEMA_VERSION.to_string()],
            )
            .map_err(|e| format!("sqlite schema_meta: {e}"))?;
        Ok(())
    }

    pub fn schema_version(&self) -> i64 {
        self.conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    }
}

pub fn system_time_to_ns(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub fn ns_to_system_time(ns: i64) -> SystemTime {
    if ns <= 0 {
        UNIX_EPOCH
    } else {
        UNIX_EPOCH + std::time::Duration::from_nanos(ns as u64)
    }
}

pub(super) fn parse_provider(s: &str) -> Provider {
    Provider::from_db_text(s)
        .or_else(|| Provider::parse_cli(s))
        .unwrap_or(Provider::Google)
}

pub(super) fn provider_to_str(provider: Provider) -> &'static str {
    provider.db_text()
}

pub(super) fn row_to_session_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    let provider = parse_provider(&row.get::<_, String>(1)?);
    let cwd = row.get::<_, Option<String>>(5)?.map(PathBuf::from);
    let status: SessionStatus =
        serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or(SessionStatus::Idle);
    let recent_messages: Vec<MessagePreview> =
        serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or_default();
    let started_at = row
        .get::<_, Option<String>>(11)?
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let updated_at = row
        .get::<_, Option<String>>(12)?
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let tokens: TokenUsage = serde_json::from_str(&row.get::<_, String>(16)?).unwrap_or_default();
    let images: Vec<PathBuf> = serde_json::from_str(&row.get::<_, String>(17)?).unwrap_or_default();
    let source_path = row.get::<_, Option<String>>(18)?.map(PathBuf::from);
    let pending_questions: Vec<QuestionPrompt> =
        serde_json::from_str(&row.get::<_, String>(27)?).unwrap_or_default();
    let custom_title = row
        .get::<_, Option<String>>(28)?
        .and_then(|s| {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        });
    // Column 29 is selected only where the live state matters (`load_fast_snapshot`); elsewhere it is absent.
    let live = row
        .get::<_, Option<String>>(29)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<LiveState>(&s).ok());

    Ok(SessionRecord {
        id: row.get(0)?,
        provider,
        model: row.get(2)?,
        title: row.get(3)?,
        repo: row.get(4)?,
        cwd,
        // Claude Code's word for no branch, kept by older versions.
        branch: row.get::<_, Option<String>>(6)?.filter(|b| b != "HEAD"),
        status,
        last_role: row.get(8)?,
        last_message: row.get(9)?,
        recent_messages,
        started_at,
        updated_at,
        last_turn_secs: row.get(13)?,
        active_secs: row.get(14)?,
        turn_count: row.get::<_, i64>(15)?.max(0) as usize,
        tokens,
        images,
        source_path,
        is_subagent: row.get::<_, i64>(21)? != 0,
        parent_session_id: row.get(22)?,
        archived: row.get::<_, i64>(24)? != 0,
        pinned: row.get::<_, i64>(25)? != 0,
        notes: row.get(26)?,
        pending_questions,
        custom_title,
        live,
        // Absent from the queries that do not need it.
        work: row.get::<_, String>("work_json").ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
    })
}

/// Best-effort user-only permissions on `~/.hearth` so local session indexes and queued
/// messages aren't world-readable on shared machines.
fn restrict_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(windows)]
    {
        if let Ok(user) = std::env::var("USERNAME") {
            let trimmed = user.trim();
            if !trimmed.is_empty() && !trimmed.contains(['"', '&', '|', ';']) {
                let mut cmd = std::process::Command::new("icacls.exe");
                cmd.arg(dir)
                    .arg("/inheritance:r")
                    .arg("/grant:r")
                    .arg(format!("{trimmed}:(OI)(CI)F"));
                hide_console_window(&mut cmd);
                let _ = cmd.output();
            }
        }
    }
}

#[cfg(test)]
mod brief_tests {
    use super::*;

    #[test]
    fn a_brief_open_gives_up_on_a_busy_store_and_creates_none() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        assert!(HearthDb::open_brief(&paths, 200).is_err());
        assert!(!paths.db_path().exists(), "not created");
        let db = HearthDb::open(&paths).unwrap();
        let brief = HearthDb::open_brief(&paths, 200).unwrap();
        // Another writer holds the store.
        db.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let started = std::time::Instant::now();
        let err = brief.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| e.to_string()).unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
        db.conn.execute_batch("COMMIT;").unwrap();
    }

    #[test]
    fn current_schema_opens_without_taking_a_write_lock_and_older_versions_still_migrate() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let writer = HearthDb::open(&paths).unwrap();
        // Hold the single SQLite write lock; another reader opening an already-current DB must not block on DDL.
        writer.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let reader = HearthDb::open_brief(&paths, 100).expect("current schema skips DDL and needs no write lock");
        drop(reader);
        writer.conn.execute_batch("COMMIT;").unwrap();

        // One of an early v11 has not all of v11's tables.
        writer
            .conn
            .execute_batch("DROP TABLE anvil_focus; DROP TABLE anvil_slot_project; UPDATE schema_meta SET value = '11' WHERE key = 'schema_version';")
            .unwrap();
        assert!(HearthDb::open(&paths).unwrap().load_anvil_focus().is_ok());

        // Simulate an older schema_version and ensure `open` still runs migrations and bumps it back.
        writer
            .conn
            .execute("UPDATE schema_meta SET value = '1' WHERE key = 'schema_version'", [])
            .unwrap();
        drop(writer);
        let upgraded = HearthDb::open(&paths).unwrap();
        let ver: String = upgraded
            .conn
            .query_row("SELECT value FROM schema_meta WHERE key = 'schema_version'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, SCHEMA_VERSION.to_string());
    }
}
