//! Read-only reader of OpenCode's own session store (`~/.local/share/opencode/opencode.db`, OpenCode 1.19+).
//!
//! OpenCode keeps sessions in SQLite: `session` (one row per session: directory, title, model JSON, token totals,
//! times in ms), `message` (JSON `data` with the role), and `part` (JSON `data`: text, reasoning, tool calls...).
//! Hearth reads those three tables and nothing else.
//!
//! SECURITY and safety:
//! - The database is opened with `SQLITE_OPEN_READ_ONLY` and `query_only`: no writes, no migrations, and OpenCode
//!   may be running. Only `session`, `message` and `part` are ever queried; the tables that hold accounts,
//!   credentials or share secrets are never read, and neither is `auth.json` nor `snapshot/` or `repos/`.
//! - The store is in WAL mode. A read-only SQLite connection to a WAL database still creates the `-wal` and `-shm`
//!   files beside it when they are missing (SQLite needs the shared-memory index to read); the main `.db` file is
//!   never written. OpenCode reuses those files.
//! - One read waits at most [`READ_BUDGET`] in total for OpenCode's locks, and stops at the first busy error with
//!   [`ReadError::Busy`]; callers then keep the last good data. Any other SQLite error (a missing table or column,
//!   a malformed row) means "no data" for that piece, never an error that reaches the rest of Hearth. The schema is
//!   discovered at run time from `sqlite_master`.
//! - Of tool calls, only the file paths that write/edit tools wrote are taken, never their contents.

use crate::config::HearthConfig;
use crate::model::{clean_session_title, truncate_clean, MessagePreview, Provider, SessionRecord, SessionStatus, TokenUsage};
use crate::paths::HearthPaths;
use crate::repo::{resolve_repo_name, KnownRepo};
use crate::work::{PlanStep, Work};
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{params, Connection, ErrorCode, OpenFlags, Params};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The newest sessions read per pass.
const MAX_SESSIONS: usize = 300;
/// Text parts kept per session for its preview (and for `artifact_scan`'s path extraction).
const RECENT_TEXT_PARTS: usize = 8;
/// Tool parts looked at per session when collecting written files.
const MAX_TOOL_PARTS: usize = 2000;
/// Distinct written files kept per session.
const MAX_WRITTEN_FILES: usize = 200;
/// The longest one whole read waits for OpenCode's locks, across all its statements.
pub const READ_BUDGET: Duration = Duration::from_secs(2);
/// The tools whose completed calls wrote a file.
const WRITING_TOOLS: &[&str] = &["write", "edit", "multiedit", "patch", "apply_patch"];

/// Why a read gave no answer. Only a busy store is an error; everything else is "no data".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// OpenCode held its lock past [`READ_BUDGET`].
    Busy,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the OpenCode store is busy")
    }
}

/// One OpenCode session and the files its tools wrote or edited (paths only, newest first).
#[derive(Debug, Clone)]
pub struct OpenCodeSession {
    pub record: SessionRecord,
    pub written_files: Vec<PathBuf>,
}

fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

/// A busy error stops the read; any other error is "no data" (`T::default()`).
fn soft<T: Default>(r: rusqlite::Result<T>) -> Result<T, ReadError> {
    match r {
        Ok(v) => Ok(v),
        Err(e) if is_busy(&e) => Err(ReadError::Busy),
        Err(_) => Ok(T::default()),
    }
}

/// How long one wait for OpenCode's lock sleeps before SQLite tries again.
const BUSY_STEP: Duration = Duration::from_millis(25);

thread_local! {
    /// The running read's deadline, for [`wait_for_lock`] (SQLite's busy handler cannot carry state). SQLite's own
    /// `busy_timeout` counts the sleeps it asked for, not the time that passed, and on Windows that ran 60% over.
    static READ_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// SQLite's busy handler for a [`Reader`]: wait in short steps until the read's deadline, by the clock.
fn wait_for_lock(_attempt: i32) -> bool {
    let Some(deadline) = READ_DEADLINE.with(|d| d.get()) else { return false };
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    std::thread::sleep(left.min(BUSY_STEP));
    true
}

/// An open store with its schema and the read's deadline.
struct Reader {
    conn: Connection,
    tables: HashMap<String, HashSet<String>>,
    deadline: Instant,
}

impl Reader {
    /// Opens the store read only. `Ok(None)` when the file is absent or cannot be opened: no data.
    fn open(path: &Path) -> Result<Option<Self>, ReadError> {
        if !path.is_file() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = match Connection::open_with_flags(path, flags) {
            Ok(c) => c,
            Err(e) if is_busy(&e) => return Err(ReadError::Busy),
            Err(_) => return Ok(None),
        };
        let deadline = Instant::now() + READ_BUDGET;
        READ_DEADLINE.with(|d| d.set(Some(deadline)));
        let mut reader = Reader { conn, tables: HashMap::new(), deadline };
        let _ = reader.conn.busy_handler(Some(wait_for_lock));
        reader.arm()?;
        soft(reader.conn.execute_batch("PRAGMA query_only = ON;"))?;
        reader.read_schema()?;
        Ok(Some(reader))
    }

    /// Busy once the read's budget is spent (the busy handler waits only until the same deadline).
    fn arm(&self) -> Result<(), ReadError> {
        if self.deadline <= Instant::now() {
            return Err(ReadError::Busy);
        }
        Ok(())
    }

    /// Runs `sql` and maps each row; a busy error anywhere stops the read, other errors drop the rows they hit.
    fn rows<T, P: Params>(
        &self,
        sql: &str,
        args: P,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, ReadError> {
        self.arm()?;
        let mut stmt = match self.conn.prepare(sql) {
            Ok(s) => s,
            Err(e) if is_busy(&e) => return Err(ReadError::Busy),
            Err(_) => return Ok(Vec::new()),
        };
        let iter = match stmt.query_map(args, f) {
            Ok(it) => it,
            Err(e) if is_busy(&e) => return Err(ReadError::Busy),
            Err(_) => return Ok(Vec::new()),
        };
        let mut out = Vec::new();
        for r in iter {
            match r {
                Ok(v) => out.push(v),
                Err(e) if is_busy(&e) => return Err(ReadError::Busy),
                Err(_) => {}
            }
        }
        Ok(out)
    }

    fn read_schema(&mut self) -> Result<(), ReadError> {
        // Only the tables this reader uses are ever inspected.
        for table in ["session", "message", "part", "todo"] {
            let exists = !self
                .rows("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", params![table], |_| Ok(()))?
                .is_empty();
            if !exists {
                continue;
            }
            let cols: HashSet<String> =
                self.rows(&format!("PRAGMA table_info(\"{table}\")"), [], |r| r.get::<_, String>(1))?.into_iter().collect();
            self.tables.insert(table.to_string(), cols);
        }
        Ok(())
    }

    fn has(&self, table: &str, cols: &[&str]) -> bool {
        self.tables.get(table).is_some_and(|have| cols.iter().all(|c| have.contains(*c)))
    }

    /// `col` when the column exists, else `NULL`, so one query fits older and newer files.
    fn col_or_null(&self, table: &str, col: &str) -> String {
        if self.has(table, &[col]) {
            format!("\"{col}\"")
        } else {
            "NULL".to_string()
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        READ_DEADLINE.with(|d| d.set(None));
    }
}

/// The store's files as last seen: size and mtime of the db and of its WAL. A change means new data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStamp {
    db: (u64, Option<SystemTime>),
    wal: (u64, Option<SystemTime>),
}

/// `None` when the store does not exist. Two file checks, no SQLite.
pub fn store_stamp(db: &Path) -> Option<StoreStamp> {
    let meta = std::fs::metadata(db).ok().filter(|m| m.is_file())?;
    let mut wal_path = db.as_os_str().to_owned();
    wal_path.push("-wal");
    let wal = std::fs::metadata(PathBuf::from(wal_path)).map(|m| (m.len(), m.modified().ok())).unwrap_or((0, None));
    Some(StoreStamp { db: (meta.len(), meta.modified().ok()), wal })
}

/// What [`scan_opencode_sessions`] last read successfully from one store.
struct Cached {
    stamp: StoreStamp,
    repos: usize,
    records: Vec<SessionRecord>,
}

/// Per store path (tests read several stores at once).
fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// OpenCode's sessions as Hearth records, behind the `opencode` provider's `enabled` switch. Cached per process
/// while the store's files are unchanged (a full walk that finds nothing new costs two file checks). Only a
/// successful read is cached; while the store is busy the last good records are returned.
pub fn scan_opencode_sessions(paths: &HearthPaths, known_repos: &[KnownRepo], now: DateTime<Utc>) -> Vec<SessionRecord> {
    if !HearthConfig::load(paths).opencode.enabled {
        return Vec::new();
    }
    let db = paths.opencode_db_path();
    let Some(stamp) = store_stamp(&db) else {
        return Vec::new();
    };
    let last_good = |fresh_only: bool| -> Option<Vec<SessionRecord>> {
        let guard = cache().lock().ok()?;
        let c = guard.get(&db)?;
        (!fresh_only || (c.stamp == stamp && c.repos == known_repos.len())).then(|| c.records.clone())
    };
    if let Some(recs) = last_good(true) {
        return recs;
    }
    match read_sessions(&db, known_repos, now) {
        Ok(records) => {
            if let Ok(mut guard) = cache().lock() {
                guard.insert(db.clone(), Cached { stamp: stamp.clone(), repos: known_repos.len(), records: records.clone() });
            }
            records
        }
        Err(ReadError::Busy) => last_good(false).unwrap_or_default(),
    }
}

/// The sessions with the files they wrote, behind the same `enabled` switch (used by the artifacts indexer).
/// `Ok(empty)` when disabled or absent; `Err(Busy)` when the store stayed locked.
pub fn scan_opencode_sessions_with_files(
    paths: &HearthPaths,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Result<Vec<OpenCodeSession>, ReadError> {
    if !HearthConfig::load(paths).opencode.enabled {
        return Ok(Vec::new());
    }
    read_sessions_with_files(&paths.opencode_db_path(), known_repos, now)
}

/// The newest sessions in the store at `db`, as Hearth records. Empty when the file or its tables are missing.
pub fn read_sessions(db: &Path, known_repos: &[KnownRepo], _now: DateTime<Utc>) -> Result<Vec<SessionRecord>, ReadError> {
    let Some(reader) = Reader::open(db)? else { return Ok(Vec::new()) };
    Ok(read_session_rows(&reader, known_repos)?.into_iter().map(|(rec, _)| rec).collect())
}

/// The newest sessions with the files their tools wrote or edited. Empty when the file or its tables are missing.
pub fn read_sessions_with_files(
    db: &Path,
    known_repos: &[KnownRepo],
    _now: DateTime<Utc>,
) -> Result<Vec<OpenCodeSession>, ReadError> {
    let Some(reader) = Reader::open(db)? else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for (record, dir) in read_session_rows(&reader, known_repos)? {
        let written_files = written_files(&reader, &record.id, dir.as_deref())?;
        out.push(OpenCodeSession { record, written_files });
    }
    Ok(out)
}

/// One `session` row, before the per-session queries.
struct Row {
    id: String,
    directory: Option<String>,
    title: Option<String>,
    parent_id: Option<String>,
    model: Option<String>,
    tokens: [Option<i64>; 5],
    created: Option<i64>,
    updated: Option<i64>,
    archived: Option<i64>,
}

fn read_session_rows(reader: &Reader, known_repos: &[KnownRepo]) -> Result<Vec<(SessionRecord, Option<PathBuf>)>, ReadError> {
    if !reader.has("session", &["id"]) {
        return Ok(Vec::new());
    }
    let c = |col: &str| reader.col_or_null("session", col);
    let order = if reader.has("session", &["time_updated"]) { "\"time_updated\" DESC" } else { "rowid DESC" };
    let sql = format!(
        "SELECT \"id\", {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {} FROM \"session\" ORDER BY {order} LIMIT {MAX_SESSIONS}",
        c("directory"),
        c("title"),
        c("parent_id"),
        c("model"),
        c("tokens_input"),
        c("tokens_output"),
        c("tokens_reasoning"),
        c("tokens_cache_read"),
        c("tokens_cache_write"),
        c("time_created"),
        c("time_updated"),
        c("time_archived"),
    );
    let rows = reader.rows(&sql, [], |r| {
        Ok(Row {
            id: r.get(0)?,
            directory: text(r, 1),
            title: text(r, 2),
            parent_id: text(r, 3),
            model: text(r, 4),
            tokens: [int(r, 5), int(r, 6), int(r, 7), int(r, 8), int(r, 9)],
            created: int(r, 10),
            updated: int(r, 11),
            archived: int(r, 12),
        })
    })?;
    let mut out = Vec::new();
    for row in rows.into_iter().filter(|row| !row.id.trim().is_empty()) {
        let cwd = row.directory.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(PathBuf::from);
        let recent = recent_texts(reader, &row.id)?;
        let turn_count = user_turns(reader, &row.id)?;
        let plan = todos(reader, &row.id)?;
        let mut record = to_record(row, cwd.clone(), recent, turn_count, known_repos);
        record.work.plan = plan;
        out.push((record, cwd));
    }
    Ok(out)
}

fn text(r: &rusqlite::Row<'_>, i: usize) -> Option<String> {
    r.get::<_, Option<String>>(i).ok().flatten()
}

fn int(r: &rusqlite::Row<'_>, i: usize) -> Option<i64> {
    r.get::<_, Option<i64>>(i).ok().flatten()
}

/// OpenCode stores times in milliseconds since the epoch.
fn ms_to_time(ms: Option<i64>) -> Option<DateTime<Utc>> {
    ms.filter(|v| *v > 0).and_then(|v| Utc.timestamp_millis_opt(v).single())
}

/// `{"id": "...", "providerID": "..."}` becomes `providerID/id`; plain text is kept as it is.
fn model_name(raw: Option<&str>) -> String {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "opencode".to_string();
    };
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(v) if v.is_object() => {
            let id = v.get("id").or_else(|| v.get("modelID")).and_then(|x| x.as_str()).unwrap_or("");
            let provider = v.get("providerID").and_then(|x| x.as_str()).unwrap_or("");
            match (provider.is_empty(), id.is_empty()) {
                (_, true) => "opencode".to_string(),
                (true, false) => id.to_string(),
                (false, false) => format!("{provider}/{id}"),
            }
        }
        _ => raw.to_string(),
    }
}

fn to_record(
    row: Row,
    cwd: Option<PathBuf>,
    recent: Vec<MessagePreview>,
    turn_count: usize,
    known_repos: &[KnownRepo],
) -> SessionRecord {
    let title = row
        .title
        .as_deref()
        .map(clean_session_title)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Untitled session".to_string());
    let repo = resolve_repo_name(cwd.as_deref(), Some(&title), known_repos);
    let u = |v: Option<i64>| v.unwrap_or(0).max(0) as u64;
    let tokens = TokenUsage {
        input: u(row.tokens[0]),
        output: u(row.tokens[1]),
        thinking: u(row.tokens[2]),
        cache_read: u(row.tokens[3]),
        cache_creation: u(row.tokens[4]),
    };
    let (last_role, last_message) = recent
        .last()
        .map(|m| (m.role.clone(), truncate_clean(&m.text, 240)))
        .unwrap_or_default();
    let parent = row.parent_id.filter(|p| !p.trim().is_empty());
    SessionRecord {
        id: row.id,
        provider: Provider::OpenCode,
        model: model_name(row.model.as_deref()),
        title,
        repo,
        cwd,
        branch: None,
        status: SessionStatus::Idle,
        last_role,
        last_message,
        recent_messages: recent,
        started_at: ms_to_time(row.created),
        updated_at: ms_to_time(row.updated).or_else(|| ms_to_time(row.created)),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count,
        tokens,
        images: Vec::new(),
        // No transcript file: the history reader expects JSONL, and this is OpenCode's database.
        source_path: None,
        is_subagent: parent.is_some(),
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: row.archived.is_some_and(|t| t > 0),
        pinned: false,
        notes: String::new(),
        parent_session_id: parent,
        custom_title: None,
        live: None,
    }
}

/// `CASE` keeps `json_extract` from ever seeing malformed JSON (which would abort the whole query).
fn json_field(col: &str, path: &str) -> String {
    format!("(CASE WHEN json_valid({col}) THEN json_extract({col}, '{path}') END)")
}

/// The session's todo list, in OpenCode's own order.
fn todos(reader: &Reader, session_id: &str) -> Result<Vec<PlanStep>, ReadError> {
    if !reader.has("todo", &["session_id", "content", "status", "position"]) {
        return Ok(Vec::new());
    }
    let sql = "SELECT \"content\", \"status\" FROM \"todo\" WHERE \"session_id\" = ?1 ORDER BY \"position\" LIMIT 40";
    let rows = reader.rows(sql, [session_id], |r| Ok((text(r, 0), text(r, 1))))?;
    let list: Vec<_> = rows
        .into_iter()
        .filter_map(|(content, status)| Some(serde_json::json!({ "content": content?, "status": status.unwrap_or_default() })))
        .collect();
    let mut work = Work::default();
    work.preview_plan(&serde_json::json!({ "todos": list }));
    Ok(work.plan)
}

/// The session's last text parts, oldest first, with the role of the message each belongs to.
fn recent_texts(reader: &Reader, session_id: &str) -> Result<Vec<MessagePreview>, ReadError> {
    if !reader.has("part", &["session_id", "data"]) {
        return Ok(Vec::new());
    }
    let joined = reader.has("part", &["message_id"]) && reader.has("message", &["id", "data"]);
    let role = if joined { json_field("m.\"data\"", "$.role") } else { "NULL".to_string() };
    let join = if joined { "LEFT JOIN \"message\" m ON m.\"id\" = p.\"message_id\"" } else { "" };
    let timed = reader.has("part", &["time_created"]);
    let order = if timed { "p.\"time_created\" DESC, p.rowid DESC" } else { "p.rowid DESC" };
    let created = if timed { "p.\"time_created\"" } else { "NULL" };
    let sql = format!(
        "SELECT {text}, {role}, {created} FROM \"part\" p {join}
         WHERE p.\"session_id\" = ?1 AND {kind} = 'text'
         ORDER BY {order} LIMIT {RECENT_TEXT_PARTS}",
        text = json_field("p.\"data\"", "$.text"),
        kind = json_field("p.\"data\"", "$.type"),
    );
    let rows = reader.rows(&sql, params![session_id], |r| Ok((text(r, 0), text(r, 1), int(r, 2))))?;
    let mut out: Vec<MessagePreview> = rows
        .into_iter()
        .filter_map(|(text, role, at)| {
            let text = text.filter(|t| !t.trim().is_empty())?;
            Some(MessagePreview {
                role: role.filter(|r| !r.is_empty()).unwrap_or_else(|| "assistant".to_string()),
                text: truncate_clean(&text, 300),
                timestamp: ms_to_time(at),
                tool_name: None,
            })
        })
        .collect();
    out.reverse();
    Ok(out)
}

fn user_turns(reader: &Reader, session_id: &str) -> Result<usize, ReadError> {
    if !reader.has("message", &["session_id", "data"]) {
        return Ok(0);
    }
    let sql = format!(
        "SELECT COUNT(*) FROM \"message\" WHERE \"session_id\" = ?1 AND {} = 'user'",
        json_field("\"data\"", "$.role")
    );
    let n = reader.rows(&sql, params![session_id], |r| r.get::<_, i64>(0))?;
    Ok(n.first().copied().unwrap_or(0).max(0) as usize)
}

/// The files the session's completed write/edit/patch tool calls wrote, newest first, deduplicated, relative paths
/// resolved against the session's folder and `..` applied. Paths only: no file content is kept.
fn written_files(reader: &Reader, session_id: &str, cwd: Option<&Path>) -> Result<Vec<PathBuf>, ReadError> {
    if !reader.has("part", &["session_id", "data"]) {
        return Ok(Vec::new());
    }
    let tools: Vec<String> = WRITING_TOOLS.iter().map(|t| format!("'{t}'")).collect();
    let order = if reader.has("part", &["time_created"]) { "\"time_created\" DESC, rowid DESC" } else { "rowid DESC" };
    let sql = format!(
        "SELECT {input_path}, {status}, {patch} FROM \"part\"
         WHERE \"session_id\" = ?1 AND {kind} = 'tool' AND {tool} IN ({list})
         ORDER BY {order} LIMIT {MAX_TOOL_PARTS}",
        input_path = json_field("\"data\"", "$.state.input.filePath"),
        status = json_field("\"data\"", "$.state.status"),
        patch = json_field("\"data\"", "$.state.input.patchText"),
        tool = json_field("\"data\"", "$.tool"),
        kind = json_field("\"data\"", "$.type"),
        list = tools.join(", "),
    );
    let rows = reader.rows(&sql, params![session_id], |r| Ok((text(r, 0), text(r, 1), text(r, 2))))?;

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (file_path, status, patch) in rows {
        // A failed or still running call wrote nothing (yet).
        if status.as_deref() != Some("completed") {
            continue;
        }
        let mut candidates: Vec<String> = file_path.into_iter().collect();
        if let Some(patch) = patch.as_deref() {
            candidates.extend(patch_paths(patch));
        }
        for raw in candidates {
            let Some(path) = resolve(&raw, cwd) else { continue };
            if seen.insert(crate::artifact_scan::normalize_path_key(&path)) {
                out.push(path);
                if out.len() >= MAX_WRITTEN_FILES {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

/// The files an `apply_patch` envelope adds, updates or moves to (deleted files are left out).
fn patch_paths(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            l.strip_prefix("*** Add File:")
                .or_else(|| l.strip_prefix("*** Update File:"))
                .or_else(|| l.strip_prefix("*** Move to:"))
                .map(|p| p.trim().to_string())
        })
        .filter(|p| !p.is_empty())
        .collect()
}

/// An absolute path with `..` applied; relative paths are joined to the session's (absolute) folder first.
fn resolve(raw: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let p = PathBuf::from(raw);
    let abs = if p.is_absolute() { p } else { cwd.filter(|c| c.is_absolute())?.join(p) };
    Some(crate::path_key::lexical_normalize(&abs))
}

/// A store mimicking the real OpenCode 1.19 layout, for this module's tests and the refresh tests.
#[cfg(test)]
pub(crate) mod fixture {
    use rusqlite::{params, Connection};
    use serde_json::{json, Value};
    use std::path::Path;

    /// The tables this reader uses (plus one it must never touch), cut to the columns that matter.
    pub const SCHEMA: &str = r#"
        CREATE TABLE `session` (`id` text PRIMARY KEY, `project_id` text NOT NULL, `parent_id` text, `slug` text NOT NULL,
          `directory` text NOT NULL, `title` text NOT NULL, `version` text NOT NULL, `model` text,
          `tokens_input` integer NOT NULL, `tokens_output` integer NOT NULL, `tokens_reasoning` integer NOT NULL,
          `tokens_cache_read` integer NOT NULL, `tokens_cache_write` integer NOT NULL,
          `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `time_archived` integer);
        CREATE TABLE `message` (`id` text PRIMARY KEY, `session_id` text NOT NULL, `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL, `data` text NOT NULL);
        CREATE TABLE `part` (`id` text PRIMARY KEY, `message_id` text NOT NULL, `session_id` text NOT NULL,
          `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `data` text NOT NULL);
        CREATE TABLE `todo` (`session_id` text NOT NULL, `content` text NOT NULL, `status` text NOT NULL, `priority` text NOT NULL,
          `position` integer NOT NULL, `time_created` integer NOT NULL, `time_updated` integer NOT NULL);
        CREATE TABLE `credential` (`id` text PRIMARY KEY, `value` text NOT NULL);
    "#;

    /// Writes the store at `db`; its sessions work in `root`. `wal`: leave it in WAL mode, as OpenCode does.
    pub fn write(db: &Path, root: &Path, wal: bool) {
        let conn = Connection::open(db).unwrap();
        if wal {
            conn.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
        }
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute("INSERT INTO credential VALUES ('c1', 'never-read')", []).unwrap();
        conn.execute_batch("INSERT INTO todo VALUES ('ses_a', 'Write it', 'in_progress', 'high', 1, 0, 0), ('ses_a', 'Outline', 'completed', 'high', 0, 0, 0);").unwrap();
        let dir = root.to_string_lossy().to_string();
        conn.execute(
            "INSERT INTO session VALUES ('ses_a', 'p1', NULL, 'a', ?1, 'Write the plan', '1.19.0',
               '{\"id\":\"big-pickle\",\"providerID\":\"opencode\",\"variant\":\"default\"}',
               100, 20, 5, 7, 3, 1797000000000, 1797000600000, NULL)",
            params![dir],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session VALUES ('ses_b', 'p1', 'ses_a', 'b', ?1, 'Child', '1.19.0', NULL,
               0, 0, 0, 0, 0, 1796000000000, 1796000000000, 1796000500000)",
            params![dir],
        )
        .unwrap();
        let msg = |id: &str, sid: &str, role: &str, at: i64| {
            conn.execute(
                "INSERT INTO message VALUES (?1, ?2, ?3, ?3, ?4)",
                params![id, sid, at, format!("{{\"role\":\"{role}\",\"time\":{{\"created\":{at}}}}}")],
            )
            .unwrap();
        };
        msg("m1", "ses_a", "user", 1797000000000);
        msg("m2", "ses_a", "assistant", 1797000100000);
        msg("m3", "ses_a", "user", 1797000200000);
        msg("m4", "ses_a", "assistant", 1797000300000);
        let part = |id: &str, mid: &str, at: i64, data: String| {
            conn.execute("INSERT INTO part VALUES (?1, ?2, 'ses_a', ?3, ?3, ?4)", params![id, mid, at, data]).unwrap();
        };
        let tool = |tool: &str, status: &str, input: Value| {
            json!({"type": "tool", "tool": tool, "callID": "x", "state": {"status": status, "input": input}}).to_string()
        };
        let main_rs = root.join("src").join("main.rs").to_string_lossy().to_string();
        part("p1", "m1", 1797000000001, r#"{"type":"text","text":"please write the plan"}"#.into());
        part("p2", "m2", 1797000100001, tool("write", "completed", json!({"filePath": "docs/plan.md", "content": "# Plan"})));
        part("p3", "m2", 1797000100002, tool("edit", "completed", json!({"filePath": main_rs, "oldString": "a", "newString": "b"})));
        part("p4", "m2", 1797000100003, tool("write", "error", json!({"filePath": "failed.md"})));
        part("p5", "m2", 1797000100004, tool("read", "completed", json!({"filePath": "read-only.md"})));
        part(
            "p6",
            "m4",
            1797000300001,
            tool("apply_patch", "completed", json!({"patchText": "*** Begin Patch\n*** Add File: notes/../notes/spec.md\n+x\n*** Delete File: old.md\n*** End Patch"})),
        );
        part("p7", "m4", 1797000300002, tool("write", "completed", json!({"filePath": "docs/plan.md"})));
        part("p8", "m4", 1797000300003, "not json at all".into());
        part("p9", "m4", 1797000300004, r#"{"type":"text","text":"done, the plan is written"}"#.into());
        if wal {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct Fixture {
        _tmp: TempDir,
        db: PathBuf,
        root: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("opencode.db");
        let root = tmp.path().join("proj");
        fixture::write(&db, &root, false);
        Fixture { _tmp: tmp, db, root }
    }

    #[test]
    fn sessions_map_to_hearth_records() {
        let f = fixture();
        let recs = read_sessions(&f.db, &[], Utc::now()).unwrap();
        assert_eq!(recs.len(), 2);
        let a = &recs[0];
        assert_eq!(a.id, "ses_a");
        assert_eq!(a.provider, Provider::OpenCode);
        assert_eq!(a.model, "opencode/big-pickle");
        assert_eq!(a.title, "Write the plan");
        assert_eq!(a.cwd.as_deref(), Some(f.root.as_path()));
        assert_eq!(a.repo, "proj");
        assert_eq!(a.turn_count, 2);
        assert_eq!(a.tokens.total(), 135);
        assert_eq!(a.started_at, Utc.timestamp_millis_opt(1797000000000).single());
        assert_eq!(a.updated_at, Utc.timestamp_millis_opt(1797000600000).single());
        assert_eq!(a.recent_messages.len(), 2);
        assert_eq!(a.recent_messages[0].role, "user");
        assert_eq!(a.last_role, "assistant");
        assert!(a.source_path.is_none());
        assert!(!a.archived && !a.is_subagent);

        let b = &recs[1];
        assert_eq!(b.model, "opencode");
        assert!(b.archived && b.is_subagent);
        assert_eq!(b.parent_session_id.as_deref(), Some("ses_a"));
    }

    #[test]
    fn written_files_come_from_completed_write_tools_only() {
        let f = fixture();
        let all = read_sessions_with_files(&f.db, &[], Utc::now()).unwrap();
        let a = all.iter().find(|s| s.record.id == "ses_a").unwrap();
        let expect: Vec<PathBuf> = [f.root.join("docs/plan.md"), f.root.join("notes/spec.md"), f.root.join("src").join("main.rs")]
            .iter()
            .map(|p| crate::path_key::lexical_normalize(p))
            .collect();
        assert_eq!(a.written_files, expect, "newest first, deduplicated, `..` applied; failed writes, reads and deleted patch files left out");
        assert!(all.iter().find(|s| s.record.id == "ses_b").unwrap().written_files.is_empty());
    }

    #[test]
    fn a_missing_file_table_or_column_means_no_data() {
        let tmp = TempDir::new().unwrap();
        assert!(read_sessions(&tmp.path().join("absent.db"), &[], Utc::now()).unwrap().is_empty());

        // A store without the part and message tables still lists its sessions.
        let db = tmp.path().join("old.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT);
                            INSERT INTO session VALUES ('ses_x', 'Old');")
            .unwrap();
        drop(conn);
        let recs = read_sessions_with_files(&db, &[], Utc::now()).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].record.title, "Old");
        assert_eq!(recs[0].record.turn_count, 0);
        assert!(recs[0].written_files.is_empty());

        // A store without a session table is empty, not an error.
        let empty = tmp.path().join("empty.db");
        Connection::open(&empty).unwrap().execute_batch("CREATE TABLE other (x);").unwrap();
        assert!(read_sessions(&empty, &[], Utc::now()).unwrap().is_empty());

        // Not a database at all.
        let junk = tmp.path().join("junk.db");
        std::fs::write(&junk, b"definitely not sqlite").unwrap();
        assert!(read_sessions_with_files(&junk, &[], Utc::now()).unwrap().is_empty());
    }

    #[test]
    fn the_store_is_never_written() {
        let f = fixture();
        let before = std::fs::read(&f.db).unwrap();
        let reader = Reader::open(&f.db).unwrap().unwrap();
        assert!(reader.conn.execute("DELETE FROM session", []).is_err());
        drop(reader);
        let _ = read_sessions_with_files(&f.db, &[], Utc::now()).unwrap();
        assert_eq!(std::fs::read(&f.db).unwrap(), before);
    }

    #[test]
    fn a_wal_store_keeps_its_main_file_bytes() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("opencode.db");
        fixture::write(&db, &tmp.path().join("proj"), true);
        let before = std::fs::read(&db).unwrap();
        let recs = read_sessions_with_files(&db, &[], Utc::now()).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(std::fs::read(&db).unwrap(), before, "the main db file is never written");
        // Read-only SQLite on a WAL store may leave `-wal`/`-shm` beside it; that is SQLite's, and harmless.
    }

    #[test]
    fn a_busy_store_stops_the_read_and_scans_keep_the_last_good_data() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: home.join(".claude").join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let db = paths.opencode_db_path();
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        fixture::write(&db, &tmp.path().join("proj"), false);
        assert_eq!(scan_opencode_sessions(&paths, &[], Utc::now()).len(), 2);

        // A writer holds an exclusive lock (rollback journal). Another repo list makes the cached read stale.
        let holder = Connection::open(&db).unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
        let started = Instant::now();
        assert!(matches!(read_sessions(&db, &[], Utc::now()), Err(ReadError::Busy)));
        let waited = started.elapsed();
        assert!(waited < READ_BUDGET + Duration::from_millis(500), "bounded wait, took {waited:?}");
        let repos = [KnownRepo { name: "x".into(), path: tmp.path().join("x"), remote: None }];
        assert_eq!(scan_opencode_sessions(&paths, &repos, Utc::now()).len(), 2, "the last good records");
        holder.execute_batch("ROLLBACK;").unwrap();
    }

    #[test]
    fn disabled_provider_lists_nothing() {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join(".claude").join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let mut cfg = HearthConfig::default();
        cfg.opencode.enabled = false;
        cfg.save(&paths).unwrap();
        assert!(scan_opencode_sessions(&paths, &[], Utc::now()).is_empty());
        assert!(scan_opencode_sessions_with_files(&paths, &[], Utc::now()).unwrap().is_empty());
    }

    #[test]
    fn store_sessions_replace_hearths_own_mirror_of_the_same_session_and_keep_its_transcript() {
        let f = fixture();
        let mut recs = read_sessions(&f.db, &[], Utc::now()).unwrap();
        let mut mirror = recs[0].clone();
        mirror.title = "Mirror".into();
        mirror.source_path = Some(PathBuf::from("mirror.jsonl"));
        let mut all = vec![mirror];
        let b = recs.pop().unwrap();
        crate::snapshot::merge_opencode_sessions(&mut all, recs.into_iter().chain([b]).collect());
        assert_eq!(all.len(), 2, "listed once, plus the other session");
        assert_eq!(all[0].title, "Write the plan");
        assert_eq!(all[0].source_path.as_deref(), Some(Path::new("mirror.jsonl")));
        assert_eq!(all[1].id, "ses_b");
    }

    #[test]
    fn patch_envelopes_name_added_updated_and_moved_files() {
        let p = "*** Begin Patch\n*** Update File: a.md\n*** Move to: b.md\n*** Delete File: c.md\n*** Add File: d.html\n*** End Patch";
        assert_eq!(patch_paths(p), vec!["a.md", "b.md", "d.html"]);
    }

    #[test]
    fn model_json_and_text_are_both_understood() {
        assert_eq!(model_name(Some(r#"{"id":"m","providerID":"p"}"#)), "p/m");
        assert_eq!(model_name(Some(r#"{"id":"m"}"#)), "m");
        assert_eq!(model_name(Some("plain-model")), "plain-model");
        assert_eq!(model_name(None), "opencode");
    }

    #[test]
    fn a_sessions_todo_list_is_its_plan_in_order() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("opencode.db");
        fixture::write(&db, tmp.path(), true);
        let recs = read_sessions(&db, &[], Utc::now()).unwrap();
        let plan = &recs.iter().find(|r| r.id == "ses_a").unwrap().work.plan;
        assert_eq!(plan.iter().map(|s| (s.text.as_str(), s.state)).collect::<Vec<_>>(),
            [("Outline", crate::work::StepState::Done), ("Write it", crate::work::StepState::Active)]);
        assert!(recs.iter().find(|r| r.id == "ses_b").unwrap().work.plan.is_empty());
    }
}
