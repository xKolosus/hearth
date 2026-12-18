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

use crate::ledger::{detect_overlaps, Ledger};
use crate::model::{
    hide_console_window, GalleryImage, MessagePreview, PersistedQueuedMessage, Provider,
    QuestionPrompt, QuotaBucket, RepoGroup, SessionRecord, SessionStatus, TokenUsage,
    WorkspaceSnapshot,
};
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// v2 (13 Dec 2026) adds Anvil's slots and learned weights and the agent mailbox; v1 tables are unchanged.
/// v3 (14 Dec 2026) adds the mailbox's reply depth, needs_action flag and auto_turns table; earlier tables are unchanged.
const SCHEMA_VERSION: i64 = 3;

#[derive(Debug, Clone, Default)]
pub struct SessionUserPrefs {
    pub archived: bool,
    pub pinned: bool,
    pub notes: String,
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

/// The `sessions` upsert: each column the scanner refreshes, with the value it takes. The same list makes the SET
/// and the WHERE, so a row is rewritten only when one of them really changed: an idle front end then writes nothing.
const SESSION_REFRESH: &[(&str, &str)] = &[
    ("provider", "excluded.provider"),
    ("model", "excluded.model"),
    ("title", "excluded.title"),
    ("repo_name", "excluded.repo_name"),
    ("cwd", "COALESCE(excluded.cwd, sessions.cwd)"),
    ("branch", "COALESCE(excluded.branch, sessions.branch)"),
    ("status_json", "excluded.status_json"),
    ("last_role", "excluded.last_role"),
    ("last_message", "excluded.last_message"),
    ("recent_messages_json", "excluded.recent_messages_json"),
    ("started_at", "COALESCE(excluded.started_at, sessions.started_at)"),
    ("updated_at", "excluded.updated_at"),
    ("last_turn_secs", "excluded.last_turn_secs"),
    ("active_secs", "excluded.active_secs"),
    ("turn_count", "excluded.turn_count"),
    ("tokens_json", "excluded.tokens_json"),
    ("images_json", "excluded.images_json"),
    ("source_path", "COALESCE(excluded.source_path, sessions.source_path)"),
    ("source_len", "CASE WHEN excluded.source_len > 0 THEN excluded.source_len ELSE sessions.source_len END"),
    ("source_mtime_ns", "CASE WHEN excluded.source_mtime_ns != 0 THEN excluded.source_mtime_ns ELSE sessions.source_mtime_ns END"),
    ("is_subagent", "excluded.is_subagent"),
    ("parent_session_id", "COALESCE(excluded.parent_session_id, sessions.parent_session_id)"),
    ("last_meta_json", "CASE WHEN excluded.last_meta_json != '{}' THEN excluded.last_meta_json ELSE sessions.last_meta_json END"),
    ("pending_questions_json", "excluded.pending_questions_json"),
];

fn session_upsert_sql() -> String {
    let set: Vec<String> = SESSION_REFRESH.iter().map(|(c, e)| format!("{c} = {e}")).collect();
    let changed: Vec<String> = SESSION_REFRESH.iter().map(|(c, e)| format!("sessions.{c} IS NOT ({e})")).collect();
    format!(
        "INSERT INTO sessions ( id, provider, model, title, repo_name, cwd, branch, status_json, last_role, last_message, recent_messages_json, started_at, updated_at, last_turn_secs, active_secs, turn_count, tokens_json, images_json, source_path, source_len, source_mtime_ns, is_subagent, parent_session_id, last_meta_json, archived, pinned, notes, pending_questions_json ) VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28 ) ON CONFLICT(id) DO UPDATE SET {} WHERE {}",
        set.join(", "),
        changed.join(" OR ")
    )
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

    pub fn open_path(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("open sqlite {}: {e}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA temp_store = MEMORY;",
        )
        .map_err(|e| format!("sqlite pragmas: {e}"))?;

        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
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
                     pending_questions_json TEXT NOT NULL DEFAULT '[]'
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
                 );",
            )
            .map_err(|e| format!("sqlite migrate: {e}"))?;
        // v2: additive only, every statement idempotent.
        crate::anvil::store::migrate_v2(&self.conn)?;
        crate::mailbox::migrate_v2(&self.conn)?;
        crate::session_prefs::migrate_v2(&self.conn)?;
        // v3: additive too (the mailbox's depth, flag and auto_turns).
        crate::mailbox::migrate_v3(&self.conn)?;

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

    /// Loads cached `(source_path -> DbCachedSession)` entries for persistent incremental parsing.
    pub fn load_session_file_cache(&self) -> HashMap<PathBuf, DbCachedSession> {
        let mut out = HashMap::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                    last_role, last_message, recent_messages_json, started_at, updated_at,
                    last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                    source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                    last_meta_json, archived, pinned, notes, pending_questions_json
             FROM sessions
             WHERE source_path IS NOT NULL AND source_len > 0",
        ) else {
            return out;
        };

        let Ok(rows) = stmt.query_map([], |row| {
            let rec = row_to_session_record(row)?;
            let src_len: i64 = row.get(19)?;
            let src_mtime_ns: i64 = row.get(20)?;
            let last_meta_json: String = row.get(23)?;
            Ok((rec, src_len.max(0) as u64, src_mtime_ns, last_meta_json))
        }) else {
            return out;
        };

        for item in rows.flatten() {
            let (rec, file_len, mtime_ns, last_meta_json) = item;
            if let Some(sp) = rec.source_path.clone() {
                out.insert(
                    sp.clone(),
                    DbCachedSession {
                        source_path: sp,
                        file_len,
                        mtime_ns,
                        record: rec,
                        last_meta_json,
                    },
                );
            }
        }
        out
    }

    /// Loads user-owned flags (`archived`, `pinned`, `notes`) keyed by `session_id`.
    pub fn load_user_session_prefs(&self) -> HashMap<String, SessionUserPrefs> {
        let mut out = HashMap::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, archived, pinned, notes FROM sessions
             WHERE archived != 0 OR pinned != 0 OR notes != ''",
        ) else {
            return out;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                SessionUserPrefs {
                    archived: row.get::<_, i64>(1)? != 0,
                    pinned: row.get::<_, i64>(2)? != 0,
                    notes: row.get::<_, String>(3)?,
                },
            ))
        }) else {
            return out;
        };
        for (id, prefs) in rows.flatten() {
            out.insert(id, prefs);
        }
        out
    }

    pub fn set_session_archived(&self, session_id: &str, archived: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE sessions SET archived = ?1 WHERE id = ?2",
                params![if archived { 1i64 } else { 0i64 }, session_id],
            )
            .map_err(|e| format!("set_session_archived: {e}"))?;
        Ok(())
    }

    pub fn set_session_pinned(&self, session_id: &str, pinned: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE sessions SET pinned = ?1 WHERE id = ?2",
                params![if pinned { 1i64 } else { 0i64 }, session_id],
            )
            .map_err(|e| format!("set_session_pinned: {e}"))?;
        Ok(())
    }

    pub fn set_session_notes(&self, session_id: &str, notes: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE sessions SET notes = ?1 WHERE id = ?2",
                params![notes, session_id],
            )
            .map_err(|e| format!("set_session_notes: {e}"))?;
        Ok(())
    }

    /// Persists the freshly scanned workspace state into SQLite inside one fast atomic transaction,
    /// preserving all user-owned `archived`, `pinned`, and `notes` values.
    pub fn sync_snapshot(
        &mut self,
        snap: &WorkspaceSnapshot,
        meta_by_path: &HashMap<PathBuf, SessionSyncMeta>,
    ) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("sqlite tx begin: {e}"))?;
        let now_str = snap.generated_at.to_rfc3339();

        {
            let mut repo_stmt = tx
                .prepare(
                    "INSERT INTO repos (name, path, remote, updated_at)
                     VALUES (?1, ?2, NULL, ?3)
                     ON CONFLICT(name) DO UPDATE SET
                       path = COALESCE(excluded.path, repos.path),
                       updated_at = excluded.updated_at
                     WHERE repos.path IS NOT COALESCE(excluded.path, repos.path)",
                )
                .map_err(|e| format!("prepare repos: {e}"))?;
            for r in &snap.repos {
                let path_str = r.path.as_ref().map(|p| p.to_string_lossy().to_string());
                repo_stmt
                    .execute(params![r.name, path_str, now_str])
                    .map_err(|e| format!("upsert repo {}: {e}", r.name))?;
            }
        }

        {
            let mut sess_stmt = tx
                .prepare(
                    &session_upsert_sql()
                )
                .map_err(|e| format!("prepare sessions: {e}"))?;

            for s in &snap.all_sessions {
                let meta = s
                    .source_path
                    .as_ref()
                    .and_then(|sp| meta_by_path.get(sp));
                let (src_len, src_mtime_ns, last_meta) = match meta {
                    Some(m) => (m.file_len as i64, m.mtime_ns, m.last_meta_json.as_str()),
                    None => (0i64, 0i64, "{}"),
                };
                let prov_str = match s.provider {
                    Provider::Google => "google",
                    Provider::Anthropic => "anthropic",
                };
                let cwd_str = s.cwd.as_ref().map(|p| p.to_string_lossy().to_string());
                let status_json =
                    serde_json::to_string(&s.status).unwrap_or_else(|_| "\"Idle\"".into());
                let recent_json =
                    serde_json::to_string(&s.recent_messages).unwrap_or_else(|_| "[]".into());
                let started_str = s.started_at.map(|t| t.to_rfc3339());
                let updated_str = s.updated_at.map(|t| t.to_rfc3339());
                let tokens_json =
                    serde_json::to_string(&s.tokens).unwrap_or_else(|_| "{}".into());
                let images_json =
                    serde_json::to_string(&s.images).unwrap_or_else(|_| "[]".into());
                let src_path_str = s
                    .source_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string());
                let pq_json =
                    serde_json::to_string(&s.pending_questions).unwrap_or_else(|_| "[]".into());

                sess_stmt
                    .execute(params![
                        s.id,
                        prov_str,
                        s.model,
                        s.title,
                        s.repo,
                        cwd_str,
                        s.branch,
                        status_json,
                        s.last_role,
                        s.last_message,
                        recent_json,
                        started_str,
                        updated_str,
                        s.last_turn_secs,
                        s.active_secs,
                        s.turn_count as i64,
                        tokens_json,
                        images_json,
                        src_path_str,
                        src_len,
                        src_mtime_ns,
                        if s.is_subagent { 1i64 } else { 0i64 },
                        s.parent_session_id,
                        last_meta,
                        if s.archived { 1i64 } else { 0i64 },
                        if s.pinned { 1i64 } else { 0i64 },
                        s.notes,
                        pq_json,
                    ])
                    .map_err(|e| format!("upsert session {}: {e}", s.id))?;
            }
        }

        {
            let mut art_stmt = tx
                .prepare(
                    "INSERT INTO artifacts (path, name, repo_name, provider, session_id, prompt, modified_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(path) DO UPDATE SET
                       name = excluded.name,
                       repo_name = excluded.repo_name,
                       provider = excluded.provider,
                       session_id = excluded.session_id,
                       prompt = excluded.prompt,
                       modified_at = excluded.modified_at
                     WHERE artifacts.name IS NOT excluded.name
                        OR artifacts.repo_name IS NOT excluded.repo_name
                        OR artifacts.provider IS NOT excluded.provider
                        OR artifacts.session_id IS NOT excluded.session_id
                        OR artifacts.prompt IS NOT excluded.prompt
                        OR artifacts.modified_at IS NOT excluded.modified_at",
                )
                .map_err(|e| format!("prepare artifacts: {e}"))?;
            for g in snap.gallery.iter().take(120) {
                let prov_str = match g.provider {
                    Provider::Google => "google",
                    Provider::Anthropic => "anthropic",
                };
                let mod_str = g.modified_at.map(|t| t.to_rfc3339());
                art_stmt
                    .execute(params![
                        g.path.to_string_lossy().to_string(),
                        g.name,
                        g.repo,
                        prov_str,
                        g.session_id,
                        g.prompt,
                        mod_str,
                    ])
                    .map_err(|e| format!("upsert artifact: {e}"))?;
            }
        }

        if !snap.quota.is_empty() {
            let mut q_stmt = tx
                .prepare(
                    "INSERT INTO quota_snapshots (
                        provider, bucket_id, group_name, name, window,
                        remaining_fraction, reset_time, description, captured_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(provider, bucket_id) DO UPDATE SET
                        group_name = excluded.group_name,
                        name = excluded.name,
                        window = excluded.window,
                        remaining_fraction = excluded.remaining_fraction,
                        reset_time = excluded.reset_time,
                        description = excluded.description,
                        captured_at = excluded.captured_at
                     -- Only a real change is written. The capture time, and the Anthropic estimate's reset time
                     -- (always now + 7 days), move on every scan and are not one.
                     WHERE quota_snapshots.group_name IS NOT excluded.group_name
                        OR quota_snapshots.name IS NOT excluded.name
                        OR quota_snapshots.window IS NOT excluded.window
                        OR quota_snapshots.remaining_fraction IS NOT excluded.remaining_fraction
                        OR quota_snapshots.description IS NOT excluded.description
                        OR (quota_snapshots.provider <> 'anthropic' AND quota_snapshots.reset_time IS NOT excluded.reset_time)",
                )
                .map_err(|e| format!("prepare quota: {e}"))?;
            for b in &snap.quota {
                let prov_str = match b.provider {
                    Provider::Google => "google",
                    Provider::Anthropic => "anthropic",
                };
                let reset_str = b.reset_time.map(|t| t.to_rfc3339());
                q_stmt
                    .execute(params![
                        prov_str,
                        b.id,
                        b.group,
                        b.name,
                        b.window,
                        b.remaining_fraction,
                        reset_str,
                        b.description,
                        now_str,
                    ])
                    .map_err(|e| format!("upsert quota: {e}"))?;
            }
        }

        tx.commit().map_err(|e| format!("sqlite tx commit: {e}"))?;
        Ok(())
    }

    /// Reads the last indexed `WorkspaceSnapshot` straight out of SQLite in < 15 ms for instant
    /// cold startup (zero transcript parsing on startup!).
    pub fn load_fast_snapshot(&self, paths: &HearthPaths) -> Result<Option<WorkspaceSnapshot>, String> {
        let now = Utc::now();
        let mut all_sessions: Vec<SessionRecord> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                            last_role, last_message, recent_messages_json, started_at, updated_at,
                            last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                            source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                            last_meta_json, archived, pinned, notes, pending_questions_json
                     FROM sessions
                     ORDER BY pinned DESC, updated_at DESC
                     LIMIT 200",
                )
                .map_err(|e| format!("query sessions: {e}"))?;
            let rows = stmt
                .query_map([], row_to_session_record)
                .map_err(|e| format!("map sessions: {e}"))?;
            for mut s in rows.flatten() {
                // Avoid showing stale "Answering" badge from an old run on instant startup
                if s.status.is_active() {
                    let age_secs = s
                        .updated_at
                        .map(|t| (now - t).num_seconds().max(0))
                        .unwrap_or(9999);
                    if age_secs > 45 && !matches!(s.status, SessionStatus::Waiting) {
                        s.status = SessionStatus::Idle;
                    }
                }
                all_sessions.push(s);
            }
        }

        if all_sessions.is_empty() {
            return Ok(None);
        }

        all_sessions.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.status.is_active().cmp(&a.status.is_active()))
                .then_with(|| a.archived.cmp(&b.archived))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });

        let mut by_repo: BTreeMap<String, RepoGroup> = BTreeMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT name, path FROM repos")
                .map_err(|e| format!("query repos: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| format!("map repos: {e}"))?;
            for (name, path_opt) in rows.flatten() {
                by_repo.insert(
                    name.clone(),
                    RepoGroup {
                        name,
                        path: path_opt.map(PathBuf::from),
                        google_sessions: Vec::new(),
                        anthropic_sessions: Vec::new(),
                        claims: Vec::new(),
                        google_tokens: TokenUsage::default(),
                        anthropic_tokens: TokenUsage::default(),
                        active_google: 0,
                        active_anthropic: 0,
                    },
                );
            }
        }

        for s in &all_sessions {
            let entry = by_repo.entry(s.repo.clone()).or_insert_with(|| RepoGroup {
                name: s.repo.clone(),
                path: s.cwd.clone(),
                google_sessions: Vec::new(),
                anthropic_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: TokenUsage::default(),
                anthropic_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
            });
            match s.provider {
                Provider::Google => {
                    if s.status.is_active() {
                        entry.active_google += 1;
                    }
                    entry.google_tokens.add(s.tokens);
                    entry.google_sessions.push(s.clone());
                }
                Provider::Anthropic => {
                    if s.status.is_active() {
                        entry.active_anthropic += 1;
                    }
                    entry.anthropic_tokens.add(s.tokens);
                    entry.anthropic_sessions.push(s.clone());
                }
            }
        }

        let ledger = Ledger::new(paths.clone());
        let claims = ledger.list_claims();
        let overlaps = detect_overlaps(&claims);
        let build_lock = crate::serve::effective_build_lock(paths, ledger.read_build_lock());
        let ledger_runs = ledger.list_runs();

        for c in &claims {
            if let Some(group) = by_repo.get_mut(&c.repo) {
                group.claims.push(c.clone());
            }
        }

        let mut repos: Vec<RepoGroup> = by_repo.into_values().collect();
        repos.sort_by(|a, b| {
            (b.active_google + b.active_anthropic)
                .cmp(&(a.active_google + a.active_anthropic))
                .then_with(|| b.total_sessions().cmp(&a.total_sessions()))
                .then_with(|| a.name.cmp(&b.name))
        });

        // Artifacts from SQLite
        let mut gallery: Vec<GalleryImage> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT path, name, repo_name, provider, session_id, prompt, modified_at
                     FROM artifacts
                     ORDER BY modified_at DESC
                     LIMIT 80",
                )
                .map_err(|e| format!("query artifacts: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let prov = parse_provider(&row.get::<_, String>(3)?);
                    let mod_at = row
                        .get::<_, Option<String>>(6)?
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|d| d.with_timezone(&Utc));
                    Ok(GalleryImage {
                        path: PathBuf::from(row.get::<_, String>(0)?),
                        name: row.get(1)?,
                        repo: row.get(2)?,
                        provider: prov,
                        session_id: row.get(4)?,
                        prompt: row.get(5)?,
                        modified_at: mod_at,
                    })
                })
                .map_err(|e| format!("map artifacts: {e}"))?;
            for g in rows.flatten() {
                gallery.push(g);
            }
        }

        // Quota snapshots from SQLite (falling back to ledger cache if empty)
        let mut quota: Vec<QuotaBucket> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT provider, bucket_id, group_name, name, window,
                            remaining_fraction, reset_time, description
                     FROM quota_snapshots",
                )
                .map_err(|e| format!("query quota: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let prov = parse_provider(&row.get::<_, String>(0)?);
                    let reset = row
                        .get::<_, Option<String>>(6)?
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|d| d.with_timezone(&Utc));
                    Ok(QuotaBucket {
                        provider: prov,
                        id: row.get(1)?,
                        group: row.get(2)?,
                        name: row.get(3)?,
                        window: row.get(4)?,
                        remaining_fraction: row.get(5)?,
                        reset_time: reset,
                        description: row.get(7)?,
                    })
                })
                .map_err(|e| format!("map quota: {e}"))?;
            for b in rows.flatten() {
                quota.push(b);
            }
        }
        if quota.is_empty() {
            quota = ledger.read_cached_quota();
        }

        Ok(Some(WorkspaceSnapshot {
            generated_at: now,
            repos,
            all_sessions,
            quota,
            claims,
            overlaps,
            build_lock,
            ledger_runs,
            gallery,
        }))
    }

    // -------------------------------------------------------------------------
    // Persisted Message Queue (survives restarts for both Antigravity & Claude)
    // -------------------------------------------------------------------------
    pub fn list_queued_messages(&self) -> Vec<PersistedQueuedMessage> {
        let mut out = Vec::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, provider, session_id, repo_name, cwd, prompt, attachments_json, created_at
             FROM queued_messages
             ORDER BY id ASC",
        ) else {
            return out;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            let prov = parse_provider(&row.get::<_, String>(1)?);
            let cwd = row.get::<_, Option<String>>(4)?.map(PathBuf::from);
            let att_json: String = row.get(6)?;
            let attachments: Vec<PathBuf> =
                serde_json::from_str(&att_json).unwrap_or_default();
            let created_at = row
                .get::<_, String>(7)
                .ok()
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(Utc::now);
            Ok(PersistedQueuedMessage {
                id: row.get(0)?,
                provider: prov,
                session_id: row.get(2)?,
                repo: row.get(3)?,
                cwd,
                prompt: row.get(5)?,
                attachments,
                created_at,
            })
        }) else {
            return out;
        };
        for item in rows.flatten() {
            out.push(item);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_message(
        &self,
        provider: Provider,
        session_id: Option<&str>,
        repo: &str,
        cwd: Option<&Path>,
        prompt: &str,
        attachments: &[PathBuf],
    ) -> Result<PersistedQueuedMessage, String> {
        let now = Utc::now();
        let prov_str = match provider {
            Provider::Google => "google",
            Provider::Anthropic => "anthropic",
        };
        let cwd_str = cwd.map(|p| p.to_string_lossy().to_string());
        let att_json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".into());
        self.conn
            .execute(
                "INSERT INTO queued_messages (provider, session_id, repo_name, cwd, prompt, attachments_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    prov_str,
                    session_id,
                    repo,
                    cwd_str,
                    prompt,
                    att_json,
                    now.to_rfc3339()
                ],
            )
            .map_err(|e| format!("enqueue_message: {e}"))?;
        let id = self.conn.last_insert_rowid();
        Ok(PersistedQueuedMessage {
            id,
            provider,
            session_id: session_id.map(String::from),
            repo: repo.to_string(),
            cwd: cwd.map(Path::to_path_buf),
            prompt: prompt.to_string(),
            attachments: attachments.to_vec(),
            created_at: now,
        })
    }

    pub fn delete_queued_message(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM queued_messages WHERE id = ?1", params![id])
            .map_err(|e| format!("delete_queued_message: {e}"))?;
        Ok(())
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

fn parse_provider(s: &str) -> Provider {
    if s.eq_ignore_ascii_case("anthropic") {
        Provider::Anthropic
    } else {
        Provider::Google
    }
}

fn row_to_session_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    let provider = parse_provider(&row.get::<_, String>(1)?);
    let cwd = row.get::<_, Option<String>>(5)?.map(PathBuf::from);
    let status_json: String = row.get(7)?;
    let status: SessionStatus =
        serde_json::from_str(&status_json).unwrap_or(SessionStatus::Idle);
    let recent_json: String = row.get(10)?;
    let recent_messages: Vec<MessagePreview> =
        serde_json::from_str(&recent_json).unwrap_or_default();
    let started_at = row
        .get::<_, Option<String>>(11)?
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let updated_at = row
        .get::<_, Option<String>>(12)?
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let tokens_json: String = row.get(16)?;
    let tokens: TokenUsage = serde_json::from_str(&tokens_json).unwrap_or_default();
    let images_json: String = row.get(17)?;
    let images: Vec<PathBuf> = serde_json::from_str(&images_json).unwrap_or_default();
    let source_path = row.get::<_, Option<String>>(18)?.map(PathBuf::from);
    let pq_json: String = row.get(27)?;
    let pending_questions: Vec<QuestionPrompt> =
        serde_json::from_str(&pq_json).unwrap_or_default();

    Ok(SessionRecord {
        id: row.get(0)?,
        provider,
        model: row.get(2)?,
        title: row.get(3)?,
        repo: row.get(4)?,
        cwd,
        branch: row.get(6)?,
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
mod tests {
    use super::*;
    use crate::model::SessionLifecycle;
    use tempfile::TempDir;

    fn sample_rec(id: &str, age_days: i64) -> SessionRecord {
        let now = Utc::now();
        SessionRecord {
            id: id.to_string(),
            provider: Provider::Google,
            model: "Gemini 4 Neon".into(),
            title: "Build SQLite store".into(),
            repo: "hearth".into(),
            cwd: Some(PathBuf::from(r"D:\code\hearth")),
            branch: Some("main".into()),
            status: SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: "Done".into(),
            recent_messages: Vec::new(),
            started_at: Some(now - chrono::Duration::days(age_days)),
            updated_at: Some(now - chrono::Duration::days(age_days)),
            last_turn_secs: Some(4.5),
            active_secs: 20.0,
            turn_count: 2,
            tokens: TokenUsage {
                input: 1000,
                output: 400,
                thinking: 0,
                cache_read: 2000,
                cache_creation: 0,
            },
            images: Vec::new(),
            source_path: Some(PathBuf::from(format!(r"D:\tmp\{id}.jsonl"))),
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        }
    }

    #[test]
    fn sqlite_sync_preserves_user_prefs_persists_queue_and_loads_fast_snapshot() {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("hearth"),
            code_roots: Vec::new(),
        };

        let mut db = HearthDb::open(&paths).expect("open sqlite");
        assert_eq!(db.schema_version(), SCHEMA_VERSION);

        let fresh = sample_rec("sess-fresh-001", 0);
        let stale = sample_rec("sess-stale-002", 12);
        let old = sample_rec("sess-old-003", 45);
        let now = Utc::now();
        assert_eq!(fresh.lifecycle(now), SessionLifecycle::Fresh);
        assert_eq!(stale.lifecycle(now), SessionLifecycle::Stale);
        assert_eq!(old.lifecycle(now), SessionLifecycle::Archived);

        let snap = WorkspaceSnapshot {
            generated_at: now,
            repos: vec![RepoGroup {
                name: "hearth".into(),
                path: Some(PathBuf::from(r"D:\code\hearth")),
                google_sessions: vec![fresh.clone(), stale.clone(), old.clone()],
                anthropic_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: fresh.tokens,
                anthropic_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
            }],
            all_sessions: vec![fresh.clone(), stale.clone(), old.clone()],
            quota: Vec::new(),
            claims: Vec::new(),
            overlaps: Vec::new(),
            build_lock: None,
            ledger_runs: Vec::new(),
            gallery: Vec::new(),
        };

        let mut meta = HashMap::new();
        meta.insert(
            fresh.source_path.clone().unwrap(),
            SessionSyncMeta {
                file_len: 4096,
                mtime_ns: 1_700_000_000_000_000_000,
                last_meta_json: r#"{"last_step_type":"PLANNER_RESPONSE"}"#.into(),
            },
        );
        db.sync_snapshot(&snap, &meta).expect("sync 1");

        // User pins, archives, and attaches notes
        db.set_session_pinned("sess-fresh-001", true).unwrap();
        db.set_session_notes("sess-fresh-001", "Check WAL checkpoint speed").unwrap();
        db.set_session_archived("sess-stale-002", true).unwrap();

        // Re-syncing raw scanner data MUST preserve user prefs!
        db.sync_snapshot(&snap, &meta).expect("sync 2");
        let prefs = db.load_user_session_prefs();
        assert!(prefs["sess-fresh-001"].pinned);
        assert_eq!(prefs["sess-fresh-001"].notes, "Check WAL checkpoint speed");
        assert!(prefs["sess-stale-002"].archived);

        // An idle front end rescans every few seconds: an unchanged scan must write no row at all, and a changed
        // session exactly its own.
        let total = |db: &HearthDb| -> i64 { db.conn.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap() };
        let bucket = |provider, id: &str, reset_in_days| QuotaBucket {
            provider,
            group: "g".into(),
            id: id.into(),
            name: id.into(),
            window: "7d".into(),
            remaining_fraction: 0.5,
            reset_time: Some(Utc::now() + chrono::Duration::days(reset_in_days)),
            description: None,
        };
        let mut snap = snap;
        snap.gallery.push(GalleryImage {
            path: PathBuf::from("C:/shots/a.png"),
            name: "a.png".into(),
            repo: "hearth".into(),
            provider: Provider::Google,
            session_id: "sess-fresh-001".into(),
            prompt: "a fox".into(),
            modified_at: None,
        });
        snap.quota = vec![bucket(Provider::Google, "pro", 1), bucket(Provider::Anthropic, "weekly", 7)];
        db.sync_snapshot(&snap, &meta).expect("gallery and quota");
        let before = total(&db);
        // The next scan's Anthropic estimate resets "7 days from now" again: that is no change.
        snap.quota[1].reset_time = Some(Utc::now() + chrono::Duration::days(7) + chrono::Duration::seconds(3));
        db.sync_snapshot(&snap, &meta).expect("unchanged rescan");
        assert_eq!(total(&db) - before, 0, "an unchanged scan rewrites nothing, gallery and quota included");
        snap.quota[0].remaining_fraction = 0.4;
        let before = total(&db);
        db.sync_snapshot(&snap, &meta).expect("quota moved");
        assert_eq!(total(&db) - before, 1, "a real quota change is written");
        let mut moved = snap.clone();
        moved.all_sessions[1].last_message = "a new turn".into();
        let before = total(&db);
        db.sync_snapshot(&moved, &meta).expect("one session moved");
        assert_eq!(total(&db) - before, 1, "only the session that changed is written");
        db.sync_snapshot(&snap, &meta).expect("back to the first scan");

        // Fast snapshot loads straight from SQLite with user prefs intact
        let loaded = db.load_fast_snapshot(&paths).unwrap().expect("fast snap");
        assert_eq!(loaded.all_sessions.len(), 3);
        let s1 = loaded.find_session("sess-fresh-001").unwrap();
        assert!(s1.pinned);
        assert_eq!(s1.notes, "Check WAL checkpoint speed");
        assert_eq!(loaded.all_sessions[0].id, "sess-fresh-001"); // pinned first

        // File cache roundtrip
        let fcache = db.load_session_file_cache();
        let hit = fcache.get(fresh.source_path.as_ref().unwrap()).unwrap();
        assert_eq!(hit.file_len, 4096);

        // Persisted message queue roundtrip across reopen
        let q = db
            .enqueue_message(
                Provider::Anthropic,
                Some("sess-fresh-001"),
                "hearth",
                Some(Path::new(r"D:\code\hearth")),
                "Run clippy after build",
                &[PathBuf::from(r"D:\code\hearth\README.md")],
            )
            .unwrap();
        drop(db);

        let db2 = HearthDb::open(&paths).expect("reopen sqlite");
        let listed = db2.list_queued_messages();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, q.id);
        assert_eq!(listed[0].prompt, "Run clippy after build");
        assert_eq!(listed[0].attachments.len(), 1);
        db2.delete_queued_message(q.id).unwrap();
        assert!(db2.list_queued_messages().is_empty());
    }
}
