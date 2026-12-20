//! The artifacts indexer: one local index of the plans, docs, HTML previews, data files, images and diagrams any
//! agent produced, so the desktop list, search and later the gateway read one place (`artifact_index` in hearth.db).
//!
//! A pass runs [`crate::artifact_scan`] over the sessions hearth.db last stored (Antigravity, Claude, Codex and the
//! recent messages of every provider) and adds the files OpenCode's write/edit tools wrote (read from OpenCode's own
//! store, see [`crate::opencode_store`]). It is:
//! - local only: files stay where they are; nothing is uploaded, and the gateway does not expose the index;
//! - one file, one row: every path is made canonical (`..` applied, links and junctions followed, case folded on
//!   Windows) before it is keyed, excluded or placed in a project, so an alias can neither duplicate a row nor slip a
//!   private file into a public project;
//! - safe: [`index_excluded`] runs on the canonical path: `artifact_scan`'s exclusions, dot-folders outside the
//!   known artifact roots, and credential file names. Source code is not an artifact. Files a tool wrote count only
//!   as doc, plan, html or diagram;
//! - private-aware: each row's project and `private` flag are recomputed from the current config on every pass (no
//!   file is touched for that), and a private row's title is its file name, never text from inside it;
//! - bounded: at most [`IndexLimits::max_files`] files read (new or changed, after the kind and exclusion filters),
//!   [`IndexLimits::max_stats`] file checks and [`IndexLimits::max_checks`] existence checks of older rows per pass,
//!   files over [`IndexLimits::max_size`] skipped, only files up to [`IndexLimits::hash_max`] hashed, titles read
//!   from the first [`TITLE_PEEK`] bytes;
//! - incremental: only sessions updated since the last complete pass are scanned (unless `full`), an unchanged file
//!   is not read again, and a pass that stops early (budget, an exclusive Anvil job, a busy OpenCode store) leaves
//!   the last-pass time where it was, so the next pass continues from there.

use crate::artifact_scan::{
    is_excluded_artifact_path, normalize_path_key, scan_session_artifacts_with_messages, ArtifactKind,
};
use crate::config::HearthConfig;
use crate::db::{ArtifactChanges, ArtifactQuery, ArtifactRow, HearthDb, IndexedArtifact, Reprojected, SessionFiles};
use crate::machine::MachineProject;
use crate::model::SessionRecord;
use crate::opencode_store::{scan_opencode_sessions_with_files, OpenCodeSession};
use crate::path_key::{canonical_path, canonical_project_parts, is_within, lexical_normalize, path_parts, project_in};
use crate::paths::HearthPaths;
use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Bytes read from the start of a file to find its title.
pub const TITLE_PEEK: usize = 8 * 1024;
const TITLE_MAX_CHARS: usize = 80;
/// Sessions updated this long before the last pass are scanned again, for clocks and late writes.
const INCREMENTAL_MARGIN_SECS: i64 = 15 * 60;
/// How often (in files) a pass asks whether it should stop.
const STOP_CHECK_EVERY: usize = 64;
const DIAGRAM_EXTENSIONS: &[&str] = &["mmd", "mermaid", "puml", "plantuml", "drawio", "excalidraw", "dot"];
/// The kinds a tool's write may add: what an agent writes on purpose as an artifact.
const WRITTEN_KINDS: &[&str] = &["doc", "plan", "html", "diagram"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexLimits {
    /// New or changed files read (title, hash) per pass.
    pub max_files: usize,
    /// Sessions scanned per pass (each source).
    pub max_sessions: usize,
    /// File checks (canonical path, size, mtime) per pass.
    pub max_stats: usize,
    /// Larger files are not indexed.
    pub max_size: u64,
    /// Larger files are indexed without a sha256.
    pub hash_max: u64,
    /// Existing rows not seen in this pass whose file is checked.
    pub max_checks: usize,
}

impl Default for IndexLimits {
    fn default() -> Self {
        Self {
            max_files: 1000,
            max_sessions: 300,
            max_stats: 20_000,
            max_size: 64 * 1024 * 1024,
            hash_max: 4 * 1024 * 1024,
            max_checks: 5000,
        }
    }
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PassReport {
    pub full: bool,
    pub sessions_scanned: usize,
    /// Files that passed the kind and exclusion filters.
    pub candidates: usize,
    pub upserted: usize,
    pub touched: usize,
    pub skipped: usize,
    pub marked_missing: usize,
    pub deleted: usize,
    pub reprojected: usize,
    /// The pass stopped before it looked at everything (file budget, a stop request, a busy OpenCode store); the
    /// last-pass time did not move, so the next pass continues.
    pub truncated: bool,
    /// An exclusive Anvil job (or another stop request) ended the pass early.
    pub interrupted: bool,
    /// OpenCode's store stayed locked; its sessions wait for the next pass.
    pub opencode_busy: bool,
    /// Present (not missing) rows per provider after the pass.
    pub by_provider: BTreeMap<String, usize>,
    pub total: usize,
}

/// The index's kind for a file: `plan`, `doc`, `html`, `data`, `image` or `diagram`. `None` for source code and
/// anything `artifact_scan` does not know.
pub fn index_kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if DIAGRAM_EXTENSIONS.contains(&ext.as_str()) {
        return Some("diagram");
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    match ArtifactKind::from_path(path)? {
        ArtifactKind::Markdown | ArtifactKind::Document => {
            let in_plans = path.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("plans"));
            Some(if in_plans || stem.contains("plan") { "plan" } else { "doc" })
        }
        ArtifactKind::Html => Some(if stem.contains("diagram") { "diagram" } else { "html" }),
        ArtifactKind::Data => Some("data"),
        ArtifactKind::Image => Some(if ext == "svg" || stem.contains("diagram") { "diagram" } else { "image" }),
        ArtifactKind::Code => None,
    }
}

/// The folders under which dot-folders are expected: Claude's plans (and artifacts), the Antigravity brain folder
/// `artifact_scan` reads, and Codex's plans and artifacts. `<project>/.opencode/plans|artifacts` is allowed by
/// [`index_excluded`] itself, as are Claude Code worktrees (`<repo>/.claude/worktrees/<name>/`). Canonical components.
pub fn artifact_roots(paths: &HearthPaths) -> Vec<Vec<String>> {
    let mut roots: Vec<PathBuf> = vec![paths.agy_brain_dir.clone()];
    if let Some(claude) = paths.claude_projects_dir.parent() {
        roots.push(claude.join("plans"));
        roots.push(claude.join("artifacts"));
        if let Some(home) = claude.parent() {
            roots.push(home.join(".codex").join("plans"));
            roots.push(home.join(".codex").join("artifacts"));
        }
    }
    roots.iter().map(|r| path_parts(&canonical_path(r))).filter(|r| !r.is_empty()).collect()
}

/// Credential-looking file names, never indexed wherever they are.
fn is_credential_name(name: &str, in_dot_folder: bool) -> bool {
    let n = name.to_lowercase();
    n == "auth.json"
        || n == "hosts.yml"
        || n.starts_with("credentials")
        || (n.starts_with("service-account") && n.ends_with(".json"))
        || (n == "config.json" && in_dot_folder)
        || [".pem", ".key", ".p12", ".pfx"].iter().any(|ext| n.ends_with(ext))
        || n.starts_with("id_")
}

/// True when the (canonical) path must never be indexed: `artifact_scan`'s exclusions (secrets, keys, `.env`,
/// token-named and hidden files, UNC paths), credential names, and any dot-folder except inside one of `roots`
/// ([`artifact_roots`]), a `.opencode/plans` or `.opencode/artifacts` folder, or a Claude Code worktree
/// (`<repo>/.claude/worktrees/<name>/`). Dot-folders below those (`.git`, ...) stay excluded.
pub fn index_excluded(path: &Path, roots: &[Vec<String>]) -> bool {
    if is_excluded_artifact_path(path) {
        return true;
    }
    let parts = path_parts(path);
    let Some((name, dirs)) = parts.split_last() else { return true };
    let dot = |c: &String| c.starts_with('.') && c != "." && c != "..";
    let in_dot_folder = dirs.iter().any(dot);
    if is_credential_name(name, in_dot_folder) {
        return true;
    }
    // Inside a known root, dot-folders above it are fine; below it they are not.
    if let Some(root) = roots.iter().filter(|r| is_within(dirs, r)).max_by_key(|r| r.len()) {
        return dirs[root.len()..].iter().any(dot);
    }
    let mut i = 0;
    while i < dirs.len() {
        let c = &dirs[i];
        if !dot(c) {
            i += 1;
            continue;
        }
        let next = |k: usize| dirs.get(i + k).map(String::as_str);
        if c == ".opencode" && matches!(next(1), Some("plans" | "artifacts")) {
            // `<project>/.opencode/plans|artifacts/`: what is below is checked as usual.
            i += 2;
        } else if c == ".claude" && next(1) == Some("worktrees") && next(2).is_some_and(|w| !w.starts_with('.')) {
            // `<repo>/.claude/worktrees/<name>/`: a Claude Code worktree is a checkout like any other.
            i += 3;
        } else {
            return true;
        }
    }
    false
}

/// A Markdown file's first `# ` heading, an HTML file's `<title>` (or first `<h1>`), else the file name. Text files
/// (`.txt`) always show their file name. At most 80 characters.
pub fn title_for(path: &Path) -> String {
    let name = file_name(path);
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    let found = match ext.as_str() {
        "md" | "markdown" | "mdx" => peek(path).and_then(|t| markdown_title(&t)),
        "html" | "htm" => peek(path).and_then(|t| html_title(&t)),
        _ => None,
    };
    let title = found.map(|t| clean_title(&t)).filter(|t| !t.is_empty()).unwrap_or(name);
    title.chars().take(TITLE_MAX_CHARS).collect()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// A private row's title: its file name, never text read from inside the file.
fn title_of(path: &Path, private: bool) -> String {
    if private {
        file_name(path).chars().take(TITLE_MAX_CHARS).collect()
    } else {
        title_for(path)
    }
}

fn peek(path: &Path) -> Option<String> {
    let mut buf = Vec::with_capacity(TITLE_PEEK);
    fs::File::open(path).ok()?.take(TITLE_PEEK as u64).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The first line that is a level-one heading (`# ` with the space).
fn markdown_title(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.trim_start().strip_prefix("# ").map(|h| h.trim().to_string()))
}

fn html_title(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for (open, close) in [("<title", "</title>"), ("<h1", "</h1>")] {
        if let Some(start) = lower.find(open) {
            let body_start = lower[start..].find('>').map(|i| start + i + 1)?;
            if let Some(end) = lower[body_start..].find(close) {
                let raw = &text[body_start..body_start + end];
                // Drop inner tags.
                let mut out = String::new();
                let mut in_tag = false;
                for c in raw.chars() {
                    match c {
                        '<' => in_tag = true,
                        '>' => in_tag = false,
                        _ if !in_tag => out.push(c),
                        _ => {}
                    }
                }
                if !out.trim().is_empty() {
                    return Some(out);
                }
            }
        }
    }
    None
}

fn clean_title(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads at most `cap + 1` bytes: a file over the cap is not hashed.
fn file_sha256(path: &Path, cap: u64) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(cap.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > cap {
        return None;
    }
    Some(crate::gateway::sha256(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// The row's project and private flag: the project holding the file, else the one holding the producing session's
/// folder. Canonical components on both sides; no file is touched.
fn place(file: &Path, session_cwd: Option<&str>, projects: &[(Vec<String>, &MachineProject)]) -> (Option<String>, bool) {
    project_in(&path_parts(file), projects)
        .or_else(|| session_cwd.and_then(|c| project_in(&path_parts(Path::new(c)), projects)))
        .map(|p| (Some(p.display_name()), p.private))
        .unwrap_or((None, false))
}

/// One file a session produced, before the stamp check.
struct Candidate {
    path: PathBuf,
    key: String,
    kind: &'static str,
    provider: String,
    session_id: String,
    session_cwd: Option<String>,
}

fn mtime_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

fn recent_texts(s: &SessionRecord) -> Vec<String> {
    let mut texts: Vec<String> = s.recent_messages.iter().map(|m| m.text.clone()).collect();
    if !s.last_message.is_empty() && !texts.contains(&s.last_message) {
        texts.push(s.last_message.clone());
    }
    texts
}

fn changed_since(s: &SessionRecord, since: Option<i64>) -> bool {
    match (since, s.updated_at) {
        (Some(since), Some(at)) => at.timestamp() >= since - INCREMENTAL_MARGIN_SECS,
        _ => true,
    }
}

/// The inputs of one pass besides hearth.db.
pub struct PassInput<'a> {
    pub paths: &'a HearthPaths,
    pub config: &'a HearthConfig,
    /// hearth.db's stored sessions.
    pub sessions: &'a [SessionRecord],
    /// OpenCode's sessions with their written files; `Err` when its store was busy.
    pub opencode: Result<Vec<OpenCodeSession>, crate::opencode_store::ReadError>,
    pub limits: IndexLimits,
    /// Scan every session, not only those updated since the last complete pass.
    pub full: bool,
    /// Unix seconds.
    pub now: i64,
}

/// One pass. Reads files and writes `db` only. `stop` is asked between batches; when it says yes the pass writes
/// what it has and ends early.
pub fn run_pass(db: &mut HearthDb, input: PassInput<'_>, stop: &dyn Fn() -> bool) -> Result<PassReport, String> {
    let PassInput { paths, config, sessions, opencode, limits, full, now } = input;
    let since = if full { None } else { db.artifact_index_last_pass() };
    let roots = artifact_roots(paths);
    let projects = canonical_project_parts(&config.machine.projects);
    let stamps = db.artifact_stamps()?;
    let mut report = PassReport { full: since.is_none(), ..PassReport::default() };
    let opencode = match opencode {
        Ok(v) => v,
        Err(_) => {
            report.opencode_busy = true;
            report.truncated = true;
            Vec::new()
        }
    };

    // Newest sessions first, so a pass that runs out of budget keeps the latest work.
    let mut ordered: Vec<(&SessionRecord, Option<&[PathBuf]>)> = Vec::new();
    ordered.extend(sessions.iter().filter(|s| changed_since(s, since)).take(limits.max_sessions).map(|s| (s, None)));
    ordered.extend(
        opencode
            .iter()
            .filter(|o| changed_since(&o.record, since))
            .take(limits.max_sessions)
            .map(|o| (&o.record, Some(o.written_files.as_slice()))),
    );
    ordered.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at));

    let mut changes = ArtifactChanges::default();
    let mut visited: HashSet<String> = HashSet::new();
    let mut cwd_cache: HashMap<PathBuf, String> = HashMap::new();
    let (mut stats, mut reads) = (0usize, 0usize);

    'sessions: for (s, written) in ordered {
        if stop() {
            report.interrupted = true;
            break;
        }
        report.sessions_scanned += 1;
        let session_cwd = s.cwd.as_ref().map(|c| {
            cwd_cache
                .entry(c.clone())
                .or_insert_with(|| canonical_path(c).to_string_lossy().to_string())
                .clone()
        });
        let mut found: Vec<(PathBuf, bool)> = scan_session_artifacts_with_messages(paths, s, &recent_texts(s))
            .into_iter()
            .map(|a| (a.path, false))
            .collect();
        if let Some(w) = written {
            found.extend(w.iter().map(|p| (p.clone(), true)));
        }
        for (raw, by_tool) in found {
            // Cheap filters on the lexical path first, then the real path decides.
            let lexical = lexical_normalize(&raw);
            let Some(lexical_kind) = index_kind(&lexical) else { continue };
            if by_tool && !WRITTEN_KINDS.contains(&lexical_kind) {
                continue;
            }
            if stats >= limits.max_stats {
                report.truncated = true;
                break 'sessions;
            }
            stats += 1;
            let path = canonical_path(&lexical);
            let key = normalize_path_key(&path);
            if !visited.insert(key.clone()) {
                continue;
            }
            let Some(kind) = index_kind(&path).filter(|k| !by_tool || WRITTEN_KINDS.contains(k)) else {
                report.skipped += 1;
                continue;
            };
            if index_excluded(&path, &roots) {
                if stamps.contains_key(&key) {
                    changes.dropped.push(key);
                }
                report.skipped += 1;
                continue;
            }
            report.candidates += 1;
            let c = Candidate {
                path,
                key,
                kind,
                provider: s.provider.db_text().to_string(),
                session_id: s.id.clone(),
                session_cwd: session_cwd.clone(),
            };
            let Some(meta) = fs::metadata(&c.path).ok().filter(|m| m.is_file()) else {
                // Gone: flag it now even though its session is still scanned.
                if stamps.get(&c.key).is_some_and(|st| !st.missing) {
                    changes.vanished.push(c.key);
                }
                report.skipped += 1;
                continue;
            };
            if meta.len() > limits.max_size {
                if stamps.contains_key(&c.key) {
                    changes.dropped.push(c.key);
                }
                report.skipped += 1;
                continue;
            }
            let mtime = mtime_secs(&meta);
            let (project, private) = place(&c.path, c.session_cwd.as_deref(), &projects);
            if let Some(st) = stamps.get(&c.key) {
                if st.mtime == mtime && st.size == meta.len() {
                    changes.seen.push(c.key.clone());
                    if st.project != project || st.private != private {
                        let title = if private == st.private { st.title.clone() } else { title_of(&c.path, private) };
                        changes.reprojected.push(Reprojected { key: c.key, project, private, title });
                    }
                    continue;
                }
            }
            if reads >= limits.max_files {
                report.truncated = true;
                break 'sessions;
            }
            reads += 1;
            if reads % STOP_CHECK_EVERY == 0 && stop() {
                report.interrupted = true;
                break 'sessions;
            }
            changes.upserts.push(ArtifactRow {
                title: title_of(&c.path, private),
                path: c.path.to_string_lossy().to_string(),
                key: c.key,
                kind: c.kind.to_string(),
                provider: c.provider,
                session_id: c.session_id,
                session_cwd: c.session_cwd,
                project,
                private,
                size: meta.len(),
                mtime,
                sha256: file_sha256(&c.path, limits.hash_max),
            });
        }
    }

    // Every other row: placed again from the current config (no file touched), then, within the check budget,
    // still there and unchanged? vanished? now excluded?
    let mut checked = 0usize;
    for (key, st) in stamps.iter().filter(|(k, _)| !visited.contains(*k)) {
        let path = Path::new(&st.path);
        if index_excluded(path, &roots) || index_kind(path).is_none() {
            changes.dropped.push(key.clone());
            continue;
        }
        let (project, private) = place(path, st.session_cwd.as_deref(), &projects);
        let replaced = project != st.project || private != st.private;
        if replaced {
            let title = if private == st.private { st.title.clone() } else { title_of(path, private) };
            changes.reprojected.push(Reprojected { key: key.clone(), project: project.clone(), private, title });
        }
        if report.interrupted || checked >= limits.max_checks {
            continue;
        }
        checked += 1;
        if checked % STOP_CHECK_EVERY == 0 && stop() {
            report.interrupted = true;
            continue;
        }
        match fs::metadata(path).ok().filter(|m| m.is_file()) {
            None => {
                if !st.missing {
                    changes.vanished.push(key.clone());
                }
            }
            Some(meta) if meta.len() > limits.max_size => changes.dropped.push(key.clone()),
            Some(meta) => {
                let mtime = mtime_secs(&meta);
                if mtime == st.mtime && meta.len() == st.size {
                    changes.seen.push(key.clone());
                } else {
                    // Changed on disk: read it again; the row keeps its session.
                    changes.upserts.push(ArtifactRow {
                        key: key.clone(),
                        path: st.path.clone(),
                        kind: index_kind(path).unwrap_or("doc").to_string(),
                        title: title_of(path, private),
                        provider: String::new(),
                        session_id: String::new(),
                        session_cwd: st.session_cwd.clone(),
                        project,
                        private,
                        size: meta.len(),
                        mtime,
                        sha256: file_sha256(path, limits.hash_max),
                    });
                }
            }
        }
    }
    if report.interrupted {
        report.truncated = true;
    }

    let counts = db.apply_artifact_changes(&changes, now, !report.truncated)?;
    report.upserted = counts.upserted;
    report.touched = counts.touched;
    report.marked_missing = counts.marked_missing;
    report.deleted = counts.deleted;
    report.reprojected = counts.reprojected;
    report.by_provider = db.artifact_counts_by_provider()?;
    report.total = report.by_provider.values().sum();
    Ok(report)
}

/// One pass now with the default limits: hearth.db's stored sessions plus OpenCode's (when enabled). `full` scans
/// every session again instead of those updated since the last complete pass.
pub fn reindex(paths: &HearthPaths, full: bool) -> Result<PassReport, String> {
    reindex_with(paths, full, &|| false)
}

/// [`reindex`], asking `stop` between batches (serve stops for an exclusive Anvil job).
pub fn reindex_with(paths: &HearthPaths, full: bool, stop: &dyn Fn() -> bool) -> Result<PassReport, String> {
    let mut db = HearthDb::open(paths)?;
    let config = HearthConfig::load(paths);
    let limits = IndexLimits::default();
    let now = Utc::now();
    let sessions = db.recent_session_records(limits.max_sessions);
    let opencode = scan_opencode_sessions_with_files(paths, &[], now);
    let input = PassInput { paths, config: &config, sessions: &sessions, opencode, limits, full, now: now.timestamp() };
    run_pass(&mut db, input, stop)
}

/// The JSON the CLI's `--json` and the MCP tool `hearth_artifacts` both return.
#[derive(Debug, Clone, Serialize)]
pub struct ArtifactListing {
    pub count: usize,
    /// When the last complete index pass finished (RFC 3339), if one ever ran.
    pub last_pass: Option<String>,
    pub artifacts: Vec<IndexedArtifact>,
}

/// Reads the index (never runs a pass): rows matching `q`, newest file first.
pub fn list_artifacts(paths: &HearthPaths, q: &ArtifactQuery) -> Result<ArtifactListing, String> {
    let db = HearthDb::open(paths)?;
    let artifacts = db.query_artifacts(q)?;
    let last_pass = db
        .artifact_index_last_pass()
        .and_then(|s| Utc.timestamp_opt(s, 0).single())
        .map(|t: DateTime<Utc>| t.to_rfc3339());
    Ok(ArtifactListing { count: artifacts.len(), last_pass, artifacts })
}

/// One session's present non-image rows (newest file first, at most `limit`) and their total, for a viewer of that
/// session (the desktop Inspector): read through a read-only connection, so it never runs a pass, a migration or a
/// write. Private rows are included: they belong to the session's own project. A missing database reads as empty;
/// an older one without the index, or a busy one, is an error.
pub fn session_artifacts(paths: &HearthPaths, session_id: &str, limit: usize) -> Result<SessionFiles, String> {
    let session_id = session_id.trim();
    if session_id.is_empty() || !paths.db_path().is_file() {
        return Ok(SessionFiles::default());
    }
    HearthDb::open_read_only(paths)?.session_files(session_id, limit)
}

/// [`list_artifacts`] as JSON (pretty for people, compact for agents): the one function behind
/// `hearth artifacts --json` and `hearth_artifacts`.
pub fn artifacts_json(paths: &HearthPaths, q: &ArtifactQuery, pretty: bool) -> Result<String, String> {
    let listing = list_artifacts(paths, q)?;
    let text = if pretty { serde_json::to_string_pretty(&listing) } else { serde_json::to_string(&listing) };
    text.map_err(|e| format!("artifacts json: {e}"))
}

#[cfg(test)]
#[path = "artifact_index_tests.rs"]
mod tests;
