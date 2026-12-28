use super::{
    parse_provider, provider_to_str, row_to_session_record, DbCachedSession, HearthDb,
    SessionSyncMeta, SessionUserPrefs,
};
use crate::ledger::{detect_overlaps, Ledger};
use crate::model::{
    GalleryImage, LiveState, LiveStatus, Provider, QuotaBucket, RepoGroup, SessionRecord, SessionStatus, TokenUsage,
    WorkspaceSnapshot,
};
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use rusqlite::params;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// The `sessions` upsert: each column the scanner refreshes, with the value it takes. The same list makes the SET
/// and the WHERE, so a row is rewritten only when one of them really changed: an idle front end then writes nothing.
/// When serve last read the live registry (`schema_meta`); live states older than [`LIVE_FRESH_SECS`] are ignored,
/// so a serve that died leaves no session shown busy for good.
const LIVE_CHECKED_KEY: &str = "live_checked_at";
pub const LIVE_FRESH_SECS: i64 = 30;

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
    ("work_json", "excluded.work_json"),
];

/// A session that moved to another folder has two transcripts: what the older one says never replaces the newer.
const OLDER_COPY: &str = "COALESCE(excluded.source_path <> sessions.source_path AND excluded.updated_at < sessions.updated_at, 0)";

fn session_upsert_sql() -> String {
    let set: Vec<String> = SESSION_REFRESH.iter().map(|(c, e)| format!("{c} = {e}")).collect();
    let changed: Vec<String> = SESSION_REFRESH.iter().map(|(c, e)| format!("sessions.{c} IS NOT ({e})")).collect();
    format!(
        "INSERT INTO sessions ( id, provider, model, title, repo_name, cwd, branch, status_json, last_role, last_message, recent_messages_json, started_at, updated_at, last_turn_secs, active_secs, turn_count, tokens_json, images_json, source_path, source_len, source_mtime_ns, is_subagent, parent_session_id, last_meta_json, archived, pinned, notes, pending_questions_json, custom_title, work_json ) VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30 ) ON CONFLICT(id) DO UPDATE SET {} WHERE ({}) AND NOT {OLDER_COPY}",
        set.join(", "),
        changed.join(" OR ")
    )
}

impl HearthDb {
    #[cfg(test)]
    pub(crate) fn stored_quota(&self) -> Vec<(String, Option<f64>)> {
        let mut rows = self.conn.prepare("SELECT bucket_id, remaining_fraction FROM quota_snapshots ORDER BY bucket_id").unwrap();
        let rows = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(Result::unwrap).collect()
    }

    /// Loads cached `(source_path -> DbCachedSession)` entries for persistent incremental parsing.
    pub fn load_session_file_cache(&self) -> HashMap<PathBuf, DbCachedSession> {
        let mut out = HashMap::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                    last_role, last_message, recent_messages_json, started_at, updated_at,
                    last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                    source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                    last_meta_json, archived, pinned, notes, pending_questions_json, custom_title, work_json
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

        for (rec, file_len, mtime_ns, last_meta_json) in rows.flatten() {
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

    /// Loads user-owned flags (`archived`, `pinned`, `notes`, `custom_title`) keyed by `session_id`.
    pub fn load_user_session_prefs(&self) -> HashMap<String, SessionUserPrefs> {
        let mut out = HashMap::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, archived, pinned, notes, custom_title FROM sessions
             WHERE archived != 0 OR pinned != 0 OR notes != '' OR custom_title != ''",
        ) else {
            return out;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            let custom_title = row.get::<_, Option<String>>(4)?.and_then(|s| {
                let t = s.trim();
                if t.is_empty() { None } else { Some(t.to_string()) }
            });
            Ok((
                row.get::<_, String>(0)?,
                SessionUserPrefs {
                    archived: row.get::<_, i64>(1)? != 0,
                    pinned: row.get::<_, i64>(2)? != 0,
                    notes: row.get::<_, String>(3)?,
                    custom_title,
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

    pub fn set_session_title(&self, session_id: &str, title: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE sessions SET custom_title = ?1 WHERE id = ?2",
                params![title.trim(), session_id],
            )
            .map_err(|e| format!("set_session_title: {e}"))?;
        Ok(())
    }

    /// Records which sessions have a live process and what it does (`live`: session id and state) and clears the
    /// state of every other session. Only rows whose state really changed are written; returns how many were.
    pub fn set_live_sessions(&mut self, live: &[(String, LiveState)]) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|e| format!("sqlite tx begin: {e}"))?;
        let mut changed = 0;
        {
            let mut set = tx
                .prepare("UPDATE sessions SET live_json = ?2 WHERE id = ?1 AND live_json IS NOT ?2")
                .map_err(|e| format!("prepare live: {e}"))?;
            for (id, state) in live {
                let json = serde_json::to_string(state).map_err(|e| format!("live state: {e}"))?;
                changed += set.execute(params![id, json]).map_err(|e| format!("set live {id}: {e}"))?;
            }
            let mut held = tx
                .prepare("SELECT id FROM sessions WHERE live_json IS NOT NULL")
                .map_err(|e| format!("query live: {e}"))?;
            let gone: Vec<String> = held
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("map live: {e}"))?
                .flatten()
                .filter(|id| !live.iter().any(|(l, _)| l == id))
                .collect();
            for id in gone {
                changed += tx
                    .execute("UPDATE sessions SET live_json = NULL WHERE id = ?1", params![id])
                    .map_err(|e| format!("clear live {id}: {e}"))?;
            }
        }
        tx.execute(
            "INSERT INTO schema_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![LIVE_CHECKED_KEY, Utc::now().to_rfc3339()],
        )
        .map_err(|e| format!("live checked: {e}"))?;
        tx.commit().map_err(|e| format!("sqlite tx commit: {e}"))?;
        Ok(changed)
    }

    /// Another pair whenever something was written to hearth.db, by this connection or any other. `None` when it cannot be told.
    pub(crate) fn written(&self) -> Option<(i64, i64)> {
        let others = self.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).ok()?;
        Some((others, self.conn.query_row("SELECT total_changes()", [], |r| r.get(0)).ok()?))
    }

    /// When serve last read the live registry, if it ever did.
    fn live_checked_at(&self) -> Option<DateTime<Utc>> {
        let text: String = self
            .conn
            .query_row("SELECT value FROM schema_meta WHERE key = ?1", params![LIVE_CHECKED_KEY], |r| r.get(0))
            .ok()?;
        DateTime::parse_from_rfc3339(&text).ok().map(|t| t.with_timezone(&Utc))
    }

    /// Persists the freshly scanned workspace state into SQLite inside one fast atomic transaction,
    /// preserving all user-owned `archived`, `pinned`, `notes`, and `custom_title` values.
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
                .prepare(&session_upsert_sql())
                .map_err(|e| format!("prepare sessions: {e}"))?;

            for s in &snap.all_sessions {
                let meta = s.source_path.as_ref().and_then(|sp| meta_by_path.get(sp));
                let (src_len, src_mtime_ns, last_meta) = match meta {
                    Some(m) => (m.file_len as i64, m.mtime_ns, m.last_meta_json.as_str()),
                    None => (0i64, 0i64, "{}"),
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
                let src_path_str = s.source_path.as_ref().map(|p| p.to_string_lossy().to_string());
                let pq_json =
                    serde_json::to_string(&s.pending_questions).unwrap_or_else(|_| "[]".into());

                sess_stmt
                    .execute(params![
                        s.id,
                        provider_to_str(s.provider),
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
                        s.custom_title.as_deref().unwrap_or(""),
                        serde_json::to_string(&s.work).unwrap_or_else(|_| "{}".into()),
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
                let mod_str = g.modified_at.map(|t| t.to_rfc3339());
                art_stmt
                    .execute(params![
                        g.path.to_string_lossy().to_string(),
                        g.name,
                        g.repo,
                        provider_to_str(g.provider),
                        g.session_id,
                        g.prompt,
                        mod_str,
                    ])
                    .map_err(|e| format!("upsert artifact: {e}"))?;
            }
        }

        // What the scan no longer has is gone: a plan that ended, a window that is over, a provider taken away. A scan
        // with no plan at all could not read them: that takes nothing away.
        if !snap.quota.is_empty() {
            let mut stored = tx.prepare("SELECT provider, bucket_id FROM quota_snapshots").map_err(|e| format!("query quota: {e}"))?;
            let rows = stored.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| format!("map quota: {e}"))?;
            for (provider, id) in rows.flatten().collect::<Vec<_>>() {
                if !snap.quota.iter().any(|b| b.id == id && provider_to_str(b.provider) == provider) {
                    tx.execute("DELETE FROM quota_snapshots WHERE provider = ?1 AND bucket_id = ?2", params![provider, id])
                        .map_err(|e| format!("delete quota: {e}"))?;
                }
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
                     WHERE quota_snapshots.group_name IS NOT excluded.group_name
                        OR quota_snapshots.name IS NOT excluded.name
                        OR quota_snapshots.window IS NOT excluded.window
                        OR quota_snapshots.remaining_fraction IS NOT excluded.remaining_fraction
                        OR quota_snapshots.description IS NOT excluded.description
                        OR (IFNULL(excluded.description, '') NOT LIKE '%(est.)%' AND quota_snapshots.reset_time IS NOT excluded.reset_time)",
                )
                .map_err(|e| format!("prepare quota: {e}"))?;
            for b in &snap.quota {
                let reset_str = b.reset_time.map(|t| t.to_rfc3339());
                q_stmt
                    .execute(params![
                        provider_to_str(b.provider),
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

    /// Every conversation kept, the newest first, for a search or the archive: the list itself leaves the older ones out.
    pub fn all_conversations(&self) -> Result<Vec<SessionRecord>, String> {
        let old = Utc::now() - chrono::Duration::days(1);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                        last_role, last_message, recent_messages_json, started_at, updated_at,
                        last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                        source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                        last_meta_json, archived, pinned, notes, pending_questions_json, custom_title,
                        NULL AS live_json, work_json
                 FROM sessions WHERE is_subagent = 0 ORDER BY updated_at DESC LIMIT 3000",
            )
            .map_err(|e| format!("query conversations: {e}"))?;
        let rows = stmt.query_map([], row_to_session_record).map_err(|e| format!("map conversations: {e}"))?;
        Ok(rows
            .flatten()
            .map(|mut s| {
                // What was going on, or was asked, when it was last read is long over.
                if s.updated_at.is_none_or(|at| at < old) {
                    s.pending_questions.clear();
                    if s.status.is_active() {
                        s.status = SessionStatus::Idle;
                    }
                }
                s
            })
            .collect())
    }

    /// Reads the last indexed `WorkspaceSnapshot` straight out of SQLite in < 15 ms for instant
    /// cold startup (zero transcript parsing on startup!).
    pub fn load_fast_snapshot(&self, paths: &HearthPaths) -> Result<Option<WorkspaceSnapshot>, String> {
        let now = Utc::now();
        let live_fresh = self.live_checked_at().is_some_and(|t| (now - t).num_seconds() < LIVE_FRESH_SECS);
        let mut all_sessions: Vec<SessionRecord> = Vec::new();
        // The newest rows of any kind, and besides them every conversation of the last days: a busy day of subagents
        // and one-off runs would otherwise push those out of the list.
        let days = crate::config::HearthConfig::load(paths).archive_after_days.clamp(1, 365);
        let recent = (now - chrono::Duration::days(i64::from(days))).to_rfc3339();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, provider, model, title, repo_name, cwd, branch, status_json,
                            last_role, last_message, recent_messages_json, started_at, updated_at,
                            last_turn_secs, active_secs, turn_count, tokens_json, images_json,
                            source_path, source_len, source_mtime_ns, is_subagent, parent_session_id,
                            last_meta_json, archived, pinned, notes, pending_questions_json, custom_title,
                            live_json, work_json
                     FROM sessions
                     WHERE id IN (SELECT id FROM sessions
                                  ORDER BY pinned DESC, (live_json IS NOT NULL) DESC, updated_at DESC LIMIT 200)
                        OR id IN (SELECT id FROM sessions
                                  WHERE is_subagent = 0 AND turn_count > 1 AND updated_at >= ?1
                                  ORDER BY updated_at DESC LIMIT 300)
                     ORDER BY pinned DESC, (live_json IS NOT NULL) DESC, updated_at DESC",
                )
                .map_err(|e| format!("query sessions: {e}"))?;
            let rows = stmt
                .query_map([&recent], row_to_session_record)
                .map_err(|e| format!("map sessions: {e}"))?;
            for mut s in rows.flatten() {
                if !live_fresh {
                    s.live = None;
                }
                // A quiet transcript whose process says it is busy is in a long tool call, not idle.
                let busy = s.live.as_ref().is_some_and(|l| l.status == LiveStatus::Busy);
                if s.live.as_ref().is_some_and(|l| l.asks) {
                    s.status = SessionStatus::Waiting;
                } else if busy && s.status == SessionStatus::Idle {
                    s.status = SessionStatus::Answering;
                }
                if s.status.is_active() && !busy {
                    let age_secs = s
                        .updated_at
                        .map(|t| (now - t).num_seconds().max(0))
                        .unwrap_or(9999);
                    // Its program says that the turn is over, whatever the last line was.
                    let over = s.live.as_ref().and_then(|l| l.since).is_some_and(|at| s.updated_at.is_none_or(|u| at >= u));
                    let quiet_max = if s.provider == Provider::Google { crate::agy::state::QUIET_TURN_SECS } else { 45 };
                    if (over || age_secs > quiet_max) && !matches!(s.status, SessionStatus::Waiting) {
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
                        other_sessions: Vec::new(),
                        claims: Vec::new(),
                        google_tokens: TokenUsage::default(),
                        anthropic_tokens: TokenUsage::default(),
                        other_tokens: TokenUsage::default(),
                        active_google: 0,
                        active_anthropic: 0,
                        active_other: 0,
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
                other_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: TokenUsage::default(),
                anthropic_tokens: TokenUsage::default(),
                other_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
                active_other: 0,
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
                Provider::OpenCode
                | Provider::OpenRouter
                | Provider::Mistral
                | Provider::Groq
                | Provider::GoogleApi
                | Provider::Vercel
                | Provider::Added(_) => {
                    if s.status.is_active() {
                        entry.active_other += 1;
                    }
                    entry.other_tokens.add(s.tokens);
                    entry.other_sessions.push(s.clone());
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
            b.active_count()
                .cmp(&a.active_count())
                .then_with(|| b.total_sessions().cmp(&a.total_sessions()))
                .then_with(|| a.name.cmp(&b.name))
        });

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
            gallery.extend(rows.flatten());
        }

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
            quota.extend(rows.flatten());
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
}
