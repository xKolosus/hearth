use crate::agy::{export_agy_sync_meta, scan_agy_sessions, seed_agy_cache};
use crate::claude::{
    compute_claude_usage_buckets, export_claude_sync_meta, scan_claude_sessions, seed_claude_cache,
};
use crate::db::HearthDb;
use crate::gallery::collect_gallery;
use crate::ledger::{detect_overlaps, Ledger};
use crate::model::{Provider, RepoGroup, SessionRecord, TokenUsage, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::repo::discover_repos;
use chrono::Utc;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

fn seeded_dbs() -> &'static Mutex<HashSet<PathBuf>> {
    static SEEDED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SEEDED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Instant cold-start read (< 20 ms) from the embedded SQLite WAL index (`~/.hearth/hearth.db`),
/// returning the last indexed `WorkspaceSnapshot` before any transcript JSONL files are touched.
pub fn load_fast_snapshot(paths: &HearthPaths) -> Option<WorkspaceSnapshot> {
    let db = HearthDb::open(paths).ok()?;
    db.load_fast_snapshot(paths).ok().flatten()
}

/// Build a full zero-token snapshot of both providers (Google Antigravity & Anthropic Claude),
/// grouped by project repository, along with claims, overlaps, build lock, cached quota,
/// ledger runs, and Nano Banana gallery images.
///
/// On cold start, seeds the `(file_len, mtime_ns)` parser cache from SQLite so unchanged
/// JSONL files are skipped with zero disk reads, then atomically syncs the delta back.
pub fn build_snapshot(paths: &HearthPaths) -> WorkspaceSnapshot {
    let now = Utc::now();
    let mut db_opt = HearthDb::open(paths).ok();
    if let Some(ref db) = db_opt {
        let db_path = paths.db_path();
        let should_seed = seeded_dbs()
            .lock()
            .map(|mut set| set.insert(db_path))
            .unwrap_or(false);
        if should_seed {
            let cached = db.load_session_file_cache();
            if !cached.is_empty() {
                seed_agy_cache(&cached);
                seed_claude_cache(&cached);
            }
        }
    }

    let known_repos = discover_repos(&paths.code_roots);
    let ledger = Ledger::new(paths.clone());

    let mut all_sessions: Vec<SessionRecord> = Vec::new();
    all_sessions.extend(scan_agy_sessions(&paths.agy_brain_dir, &known_repos, now));
    all_sessions.extend(scan_claude_sessions(
        &paths.claude_projects_dir,
        &known_repos,
        now,
    ));

    // Overlay user-owned relational metadata (pinned, archived, notes) from SQLite.
    if let Some(ref db) = db_opt {
        let prefs = db.load_user_session_prefs();
        for s in &mut all_sessions {
            if let Some(p) = prefs.get(&s.id) {
                s.archived = p.archived;
                s.pinned = p.pinned;
                s.notes = p.notes.clone();
            }
        }
    }

    // Pinned first, then active, then non-archived before archived, then most recently updated.
    all_sessions.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.status.is_active().cmp(&a.status.is_active()))
            .then_with(|| a.is_archived_or_old(now).cmp(&b.is_archived_or_old(now)))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });

    let claims = ledger.list_claims();
    let overlaps = detect_overlaps(&claims);
    let build_lock = ledger.read_build_lock();
    let ledger_runs = ledger.list_runs();
    let mut quota = ledger.read_cached_quota();
    if !quota.iter().any(|b| b.provider == Provider::Anthropic) {
        quota.extend(compute_claude_usage_buckets(
            &all_sessions,
            now,
            &paths.hearth_state_dir,
        ));
    }
    let gallery = collect_gallery(&all_sessions, &ledger_runs);

    let mut by_repo: BTreeMap<String, RepoGroup> = BTreeMap::new();
    for r in &known_repos {
        by_repo.insert(
            r.name.clone(),
            RepoGroup {
                name: r.name.clone(),
                path: Some(r.path.clone()),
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

    for c in &claims {
        if let Some(group) = by_repo.get_mut(&c.repo) {
            group.claims.push(c.clone());
        }
    }

    let mut repos: Vec<RepoGroup> = by_repo.into_values().collect();
    // Sort repos with active work first, then by session count, then alphabetically
    repos.sort_by(|a, b| {
        (b.active_google + b.active_anthropic)
            .cmp(&(a.active_google + a.active_anthropic))
            .then_with(|| b.total_sessions().cmp(&a.total_sessions()))
            .then_with(|| a.name.cmp(&b.name))
    });

    let snap = WorkspaceSnapshot {
        generated_at: now,
        repos,
        all_sessions,
        quota,
        claims,
        overlaps,
        build_lock,
        ledger_runs,
        gallery,
    };

    if let Some(ref mut db) = db_opt {
        let mut meta_by_path = export_agy_sync_meta();
        meta_by_path.extend(export_claude_sync_meta());
        let _ = db.sync_snapshot(&snap, &meta_by_path);
    }

    snap
}
