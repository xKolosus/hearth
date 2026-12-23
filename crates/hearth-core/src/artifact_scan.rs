//! Pure read-only local artifact scanner for agent sessions.

use crate::model::{Provider, SessionRecord};
use crate::paths::HearthPaths;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const MAX_ARTIFACTS: usize = 16;
const MAX_AGY_BRAIN_CANDIDATES: usize = 64;
const MAX_AGY_BRAIN_ENTRIES: usize = 256;
const MAX_AGY_SCRATCH_CANDIDATES: usize = 16;
const MAX_AGY_SCRATCH_ENTRIES: usize = 64;
const MAX_CLAUDE_PLANS: usize = 8;
const MAX_CLAUDE_PLAN_ENTRIES: usize = 512;
const MAX_OPENCODE_CANDIDATES: usize = 8;
const MAX_OPENCODE_ENTRIES: usize = 128;
const MAX_RECENT_MESSAGES: usize = 24;
const CLAUDE_PLAN_BEFORE_MINS: i64 = 5;
const CLAUDE_PLAN_AFTER_MINS: i64 = 10;

const AGY_DOC_EXTENSIONS: &[&str] = &["md", "html", "htm", "txt", "json", "csv", "pdf"];
const CLAUDE_PLAN_EXTENSIONS: &[&str] = &["md", "html", "htm", "txt"];
const PLAN_ARTIFACT_EXTENSIONS: &[&str] = &["md", "html", "htm", "txt", "json", "csv", "pdf"];
const EXCLUDED_DIRS: &[&str] = &["keys", ".ssh", ".aws", ".gnupg", "secrets", ".system_generated"];
const EXCLUDED_NAME_SUBSTRINGS: &[&str] = &[
    "secret",
    "credential",
    "token",
    "password",
    ".key",
    ".pem",
    ".pfx",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactKind {
    Markdown,
    Html,
    Code,
    Data,
    Document,
    Image,
}

impl ArtifactKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Html => "HTML",
            Self::Code => "CODE",
            Self::Data => "JSON",
            Self::Document => "DOC",
            Self::Image => "IMG",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" | "mdx" => Some(Self::Markdown),
            "html" | "htm" => Some(Self::Html),
            "json" | "csv" | "tsv" | "yaml" | "yml" | "toml" => Some(Self::Data),
            "txt" | "pdf" | "rst" => Some(Self::Document),
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h"
            | "hpp" | "css" | "scss" | "sql" | "sh" | "ps1" => Some(Self::Code),
            "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" => Some(Self::Image),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionArtifact {
    pub path: PathBuf,
    pub name: String,
    pub kind: ArtifactKind,
    pub size_bytes: u64,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Returns `true` if `path` looks like a UNC or remote network path (while allowing local
/// Windows verbatim drive paths like `\\?\C:\...`).
fn is_unc_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\").or_else(|| raw.strip_prefix("//?/")) {
        let b = rest.as_bytes();
        let is_drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/');
        return !is_drive;
    }
    raw.starts_with(r"\\") || raw.starts_with("//")
}

/// Returns `true` if `path` looks sensitive, hidden, remote/UNC, or like an internal sidecar file
/// that must never be surfaced as a session artifact.
pub fn is_excluded_artifact_path(path: &Path) -> bool {
    if is_unc_path(path) {
        return true;
    }

    for component in path.components() {
        if let Component::Normal(seg) = component {
            let lower = seg.to_string_lossy().to_ascii_lowercase();
            if EXCLUDED_DIRS.iter().any(|dir| lower == *dir) {
                return true;
            }
        }
    }

    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let lower = file_name.to_ascii_lowercase();

    // Hidden dotfiles (also covers `.env`, `.env.local`, etc.) and explicit `.env` suffixes.
    if lower.starts_with('.') || lower.ends_with(".env") {
        return true;
    }

    // Antigravity internal sidecar files.
    if lower.ends_with(".metadata.json")
        || lower.ends_with(".resolved")
        || lower.contains(".resolved.")
    {
        return true;
    }

    EXCLUDED_NAME_SUBSTRINGS.iter().any(|needle| lower.contains(needle))
}

/// Discovers local non-image document/file artifacts belonging to `session`.
/// Strictly read-only and bounded; images are handled separately by `session.images` / gallery.
pub fn scan_session_artifacts(paths: &HearthPaths, session: &SessionRecord) -> Vec<SessionArtifact> {
    scan_session_artifacts_with_messages(paths, session, std::slice::from_ref(&session.last_message))
}

/// Discovers local non-image document/file artifacts belonging to `session`, also scanning up to
/// the last 24 messages in `recent_messages` across all providers (Antigravity, Claude, Codex,
/// OpenCode, OpenRouter, Mistral, Groq, and Google AI Studio).
pub fn scan_session_artifacts_with_messages(
    paths: &HearthPaths,
    session: &SessionRecord,
    recent_messages: &[String],
) -> Vec<SessionArtifact> {
    let mut artifacts: Vec<SessionArtifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    match session.provider {
        Provider::Google => {
            if is_safe_session_id(&session.id) {
                let brain_dir = paths.agy_session_dir(&session.id);
                collect_dir_artifacts(
                    &brain_dir,
                    AGY_DOC_EXTENSIONS,
                    MAX_AGY_BRAIN_ENTRIES,
                    MAX_AGY_BRAIN_CANDIDATES,
                    &mut seen,
                    &mut artifacts,
                );
                let scratch_dir = brain_dir.join("scratch");
                collect_dir_artifacts(
                    &scratch_dir,
                    AGY_DOC_EXTENSIONS,
                    MAX_AGY_SCRATCH_ENTRIES,
                    MAX_AGY_SCRATCH_CANDIDATES,
                    &mut seen,
                    &mut artifacts,
                );
            }
        }
        Provider::Anthropic => {
            if let Some(claude_dir) = paths.claude_projects_dir.parent() {
                collect_windowed_plan_artifacts(
                    &claude_dir.join("plans"),
                    CLAUDE_PLAN_EXTENSIONS,
                    session,
                    &mut seen,
                    &mut artifacts,
                );
                collect_windowed_plan_artifacts(
                    &claude_dir.join("artifacts"),
                    PLAN_ARTIFACT_EXTENSIONS,
                    session,
                    &mut seen,
                    &mut artifacts,
                );
            }
        }
        Provider::OpenCode => {
            if let Some(cwd) = session.cwd.as_deref() {
                if !is_unc_path(cwd) && cwd.is_dir() {
                    let opencode_dir = cwd.join(".opencode");
                    collect_dir_artifacts(
                        &opencode_dir.join("plans"),
                        PLAN_ARTIFACT_EXTENSIONS,
                        MAX_OPENCODE_ENTRIES,
                        MAX_OPENCODE_CANDIDATES,
                        &mut seen,
                        &mut artifacts,
                    );
                    collect_dir_artifacts(
                        &opencode_dir.join("artifacts"),
                        PLAN_ARTIFACT_EXTENSIONS,
                        MAX_OPENCODE_ENTRIES,
                        MAX_OPENCODE_CANDIDATES,
                        &mut seen,
                        &mut artifacts,
                    );
                }
            }
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => {}
    }

    // Codex (`~/.codex/plans` & `~/.codex/artifacts`): `Provider` does not yet carry a dedicated
    // `OpenAI` variant, so match Codex sessions by model/id/source_path cleanly.
    if is_codex_session(session) {
        if let Some(home_dir) = derive_home_dir(paths) {
            let codex_dir = home_dir.join(".codex");
            collect_windowed_plan_artifacts(
                &codex_dir.join("plans"),
                PLAN_ARTIFACT_EXTENSIONS,
                session,
                &mut seen,
                &mut artifacts,
            );
            collect_windowed_plan_artifacts(
                &codex_dir.join("artifacts"),
                PLAN_ARTIFACT_EXTENSIONS,
                session,
                &mut seen,
                &mut artifacts,
            );
        }
    }

    for page in session.work.pages.iter().rev() {
        artifacts.extend(build_artifact_if_allowed(page, &mut seen));
    }

    // Unified pass across ALL providers: extract safe non-image local file paths from up to the
    // last 24 messages (newest first so truncation preserves the latest references).
    let start = recent_messages.len().saturating_sub(MAX_RECENT_MESSAGES);
    for msg in recent_messages[start..].iter().rev() {
        if msg.is_empty() {
            continue;
        }
        for path in extract_local_artifact_paths(msg) {
            if let Some(artifact) = build_artifact_if_allowed(&path, &mut seen) {
                artifacts.push(artifact);
            }
        }
    }

    artifacts.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    artifacts.truncate(MAX_ARTIFACTS);
    artifacts
}

fn derive_home_dir(paths: &HearthPaths) -> Option<PathBuf> {
    paths
        .claude_projects_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
        })
}

fn is_codex_session(session: &SessionRecord) -> bool {
    if session.model.to_ascii_lowercase().contains("codex")
        || session.id.to_ascii_lowercase().starts_with("codex")
    {
        return true;
    }
    session.source_path.as_deref().is_some_and(|p| {
        p.components().any(|c| {
            matches!(
                c,
                Component::Normal(seg) if seg.to_string_lossy().eq_ignore_ascii_case(".codex")
            )
        })
    })
}

fn collect_dir_artifacts(
    dir: &Path,
    allowed_exts: &[&str],
    max_entries: usize,
    max_candidates: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<SessionArtifact>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut matched = 0usize;
    for entry in entries.take(max_entries).flatten() {
        if matched >= max_candidates {
            break;
        }
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if !has_allowed_extension(&path, allowed_exts) {
            continue;
        }
        if let Some(artifact) = build_artifact_if_allowed(&path, seen) {
            out.push(artifact);
            matched += 1;
        }
    }
}

fn collect_windowed_plan_artifacts(
    dir: &Path,
    allowed_exts: &[&str],
    session: &SessionRecord,
    seen: &mut HashSet<String>,
    out: &mut Vec<SessionArtifact>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let start = session.started_at.or(session.updated_at);
    let end = session.updated_at.or(session.started_at);
    let window = start.zip(end).map(|(s, e)| {
        let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
        (
            lo - Duration::minutes(CLAUDE_PLAN_BEFORE_MINS),
            hi + Duration::minutes(CLAUDE_PLAN_AFTER_MINS),
        )
    });

    let id_lower = session.id.to_ascii_lowercase();
    let repo_lower = (session.repo.len() >= 3 && !session.repo.eq_ignore_ascii_case("general"))
        .then(|| session.repo.to_ascii_lowercase());

    let mut candidates: Vec<SessionArtifact> = Vec::new();
    for entry in entries.take(MAX_CLAUDE_PLAN_ENTRIES).flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if !has_allowed_extension(&path, allowed_exts) || is_excluded_artifact_path(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        let Some(kind) = ArtifactKind::from_path(&path).filter(|k| *k != ArtifactKind::Image)
        else {
            continue;
        };
        // `fs::metadata`, not `DirEntry::metadata`, so Windows reports fresh size/mtime.
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let updated_at = (mtime != SystemTime::UNIX_EPOCH).then(|| DateTime::<Utc>::from(mtime));

        let name_lower = name.to_ascii_lowercase();
        let name_match = (!id_lower.is_empty() && name_lower.contains(&id_lower))
            || repo_lower
                .as_deref()
                .is_some_and(|repo| name_lower.contains(repo));
        let time_match = window
            .zip(updated_at)
            .is_some_and(|((lo, hi), ts)| ts >= lo && ts <= hi);

        if !name_match && !time_match {
            continue;
        }

        candidates.push(SessionArtifact {
            path,
            name,
            kind,
            size_bytes: meta.len(),
            updated_at,
        });
    }

    candidates.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    candidates.truncate(MAX_CLAUDE_PLANS);

    for artifact in candidates {
        if seen.insert(normalize_path_key(&artifact.path)) {
            out.push(artifact);
        }
    }
}

fn build_artifact_if_allowed(path: &Path, seen: &mut HashSet<String>) -> Option<SessionArtifact> {
    if is_excluded_artifact_path(path) {
        return None;
    }
    let kind = ArtifactKind::from_path(path).filter(|k| *k != ArtifactKind::Image)?;
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let key = normalize_path_key(path);
    if !seen.insert(key) {
        return None;
    }
    let name = path.file_name()?.to_str()?.to_string();
    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let updated_at = (mtime != SystemTime::UNIX_EPOCH).then(|| DateTime::<Utc>::from(mtime));

    Some(SessionArtifact {
        path: path.to_path_buf(),
        name,
        kind,
        size_bytes: meta.len(),
        updated_at,
    })
}

fn has_allowed_extension(path: &Path, allowed: &[&str]) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    allowed.iter().any(|a| ext.eq_ignore_ascii_case(a))
}

fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.contains('/')
        && !id.contains('\\')
        && !id.contains(':')
}

/// The key two spellings of one file share: forward slashes, no `\\?\` prefix, no trailing slash, and lowercase (Unicode) on
/// Windows. Also the artifacts index's primary key.
pub fn normalize_path_key(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    let trimmed = s.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// Extracts candidate local non-image artifact paths from `file:///...` URIs and Windows drive
/// paths mentioned in `text`.
fn extract_local_artifact_paths(text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen_keys = HashSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // 1. Handle `file:///...` URIs (compare raw bytes so multi-byte UTF-8 cannot panic).
        if bytes[i..].len() >= 8 && bytes[i..i + 8].eq_ignore_ascii_case(b"file:///") {
            let start = i + "file://".len();
            let mut j = start;
            while j < bytes.len() {
                let c = bytes[j];
                if matches!(
                    c,
                    b'"' | b'\''
                        | b'\n'
                        | b'\r'
                        | b'<'
                        | b'>'
                        | b'|'
                        | b')'
                        | b']'
                        | b'`'
                        | b','
                        | b';'
                        | b' '
                        | b'\t'
                        | b'#'
                ) {
                    break;
                }
                j += 1;
            }
            let raw = percent_decode(&text[start..j]);
            let cleaned = strip_leading_slash_before_drive(&raw);
            if !cleaned.contains(['{', '}', '*', '?']) {
                let pb = PathBuf::from(cleaned);
                if ArtifactKind::from_path(&pb).is_some_and(|k| k != ArtifactKind::Image)
                    && seen_keys.insert(normalize_path_key(&pb))
                {
                    found.push(pb);
                }
            }
            i = j;
            continue;
        }

        // 2. Handle Windows drive paths like `D:\...\file.md` or `D:/.../file.html`.
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let not_uri_scheme = !(i + 3 < bytes.len() && bytes[i + 2] == b'/' && bytes[i + 3] == b'/');
        let is_drive = prev_ok
            && not_uri_scheme
            && i + 2 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/');
        if is_drive {
            let start = i;
            let mut j = i;
            while j < bytes.len() {
                let c = bytes[j];
                if matches!(
                    c,
                    b'"' | b'\''
                        | b'\n'
                        | b'\r'
                        | b'<'
                        | b'>'
                        | b'|'
                        | b')'
                        | b']'
                        | b'`'
                        | b','
                        | b';'
                        | b'#'
                ) {
                    break;
                }
                j += 1;
            }
            let candidate = text[start..j].trim().replace("\\\\", "\\");
            if let Some(slice) = trim_to_artifact_extension(&candidate) {
                if !slice.contains(['{', '}', '*', '?']) {
                    let pb = PathBuf::from(slice);
                    if seen_keys.insert(normalize_path_key(&pb)) {
                        found.push(pb);
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }

    found
}

fn strip_leading_slash_before_drive(s: &str) -> String {
    let b = s.as_bytes();
    let trimmed = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        &s[1..]
    } else {
        s
    };
    if cfg!(windows) {
        trimmed.replace('/', "\\")
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn trim_to_artifact_extension(candidate: &str) -> Option<&str> {
    const EXTENSIONS: &[&str] = &[
        ".markdown",
        ".html",
        ".json",
        ".yaml",
        ".toml",
        ".scss",
        ".htm",
        ".mdx",
        ".csv",
        ".tsv",
        ".yml",
        ".txt",
        ".pdf",
        ".rst",
        ".tsx",
        ".jsx",
        ".hpp",
        ".cpp",
        ".css",
        ".sql",
        ".ps1",
        ".md",
        ".rs",
        ".ts",
        ".js",
        ".py",
        ".go",
        ".sh",
    ];
    let lower = candidate.to_ascii_lowercase();
    let mut best: Option<usize> = None;
    for ext in EXTENSIONS {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(ext) {
            let end = search_from + rel + ext.len();
            let boundary_ok = end == lower.len()
                || !lower.as_bytes()[end].is_ascii_alphanumeric() && lower.as_bytes()[end] != b'_';
            if boundary_ok && best.map_or(true, |b| end < b) {
                best = Some(end);
                break;
            }
            search_from += rel + ext.len();
        }
    }
    let end = best?;
    let slice = &candidate[..end];
    ArtifactKind::from_path(Path::new(slice))
        .filter(|k| *k != ArtifactKind::Image)
        .map(|_| slice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionStatus, TokenUsage};
    use std::io::Write;
    use tempfile::TempDir;

    fn test_paths(root: &Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: root.join("agy").join("brain"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("state"),
            code_roots: Vec::new(),
        }
    }

    fn dummy_session(id: &str, provider: Provider, repo: &str) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider,
            model: "Test".into(),
            title: "Test".into(),
            repo: repo.into(),
            cwd: None,
            branch: None,
            status: SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: None,
            updated_at: None,
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            work: Default::default(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
        }
    }

    fn write_with_mtime(path: &Path, content: &str, mtime: DateTime<Utc>) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut f = fs::File::create(path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f.flush().unwrap();
        f.set_modified(SystemTime::from(mtime)).unwrap();
    }

    #[test]
    fn agy_brain_artifacts_discover_docs_and_skip_metadata_and_secrets() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let session_id = "conv-agy-art-001";
        let brain = paths.agy_brain_dir.join(session_id);
        let scratch = brain.join("scratch");
        let now = Utc::now();

        write_with_mtime(&brain.join("plan.md"), "# Plan", now - Duration::seconds(10));
        write_with_mtime(
            &brain.join("preview.html"),
            "<h1>Hi</h1>",
            now - Duration::seconds(20),
        );
        write_with_mtime(
            &scratch.join("summary.json"),
            "{}",
            now - Duration::seconds(30),
        );

        // Must be skipped: sidecars, hidden files, images, secrets, .system_generated
        write_with_mtime(&brain.join("plan.md.metadata.json"), "{}", now);
        write_with_mtime(&brain.join("plan.md.resolved"), "old", now);
        write_with_mtime(&brain.join("plan.md.resolved.0"), "old0", now);
        write_with_mtime(&brain.join(".hidden.md"), "hidden", now);
        write_with_mtime(&brain.join(".env"), "KEY=VAL", now);
        write_with_mtime(&brain.join("api_token.json"), "{}", now);
        write_with_mtime(&brain.join("diagram.png"), "png", now);
        write_with_mtime(
            &brain.join(".system_generated").join("internal.md"),
            "sys",
            now,
        );

        let session = dummy_session(session_id, Provider::Google, "hearth");
        let artifacts = scan_session_artifacts(&paths, &session);

        let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["plan.md", "preview.html", "summary.json"]);
        assert_eq!(artifacts[0].kind, ArtifactKind::Markdown);
        assert_eq!(artifacts[0].kind.badge(), "MD");
        assert_eq!(artifacts[1].kind, ArtifactKind::Html);
        assert_eq!(artifacts[1].kind.badge(), "HTML");
        assert_eq!(artifacts[2].kind, ArtifactKind::Data);
        assert_eq!(artifacts[2].kind.badge(), "JSON");
    }

    #[test]
    fn claude_plans_discover_matching_session_plans_and_exclude_unrelated() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let plans_dir = paths.claude_projects_dir.parent().unwrap().join("plans");
        let now = Utc::now();

        // Matches session time window
        write_with_mtime(
            &plans_dir.join("in-window-plan.md"),
            "# Window Plan",
            now - Duration::minutes(2),
        );
        // Matches repo name even outside time window
        write_with_mtime(
            &plans_dir.join("hearth-roadmap.html"),
            "<h1>Roadmap</h1>",
            now - Duration::hours(5),
        );
        // Matches session id even outside time window
        write_with_mtime(
            &plans_dir.join("notes-cl-abc-999.txt"),
            "notes",
            now - Duration::days(2),
        );
        // Unrelated: outside window and name doesn't match
        write_with_mtime(
            &plans_dir.join("other-project.md"),
            "# Other",
            now - Duration::hours(3),
        );
        // Secret filename inside window must still be skipped
        write_with_mtime(
            &plans_dir.join("hearth-credentials.md"),
            "nope",
            now - Duration::minutes(1),
        );

        let mut session = dummy_session("cl-abc-999", Provider::Anthropic, "hearth");
        session.started_at = Some(now - Duration::minutes(10));
        session.updated_at = Some(now);

        let artifacts = scan_session_artifacts(&paths, &session);
        let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["in-window-plan.md", "hearth-roadmap.html", "notes-cl-abc-999.txt"]
        );
    }

    #[test]
    fn excluded_secret_and_env_paths_are_never_returned() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let secret_dir = tmp.path().join("secrets");
        let keys_dir = tmp.path().join("keys");
        let ssh_dir = tmp.path().join(".ssh");
        let aws_dir = tmp.path().join(".aws");
        let gnupg_dir = tmp.path().join(".gnupg");
        let now = Utc::now();

        let bad_paths = [
            tmp.path().join(".env"),
            tmp.path().join("app.env"),
            secret_dir.join("notes.md"),
            keys_dir.join("service.json"),
            ssh_dir.join("config.txt"),
            aws_dir.join("profile.txt"),
            gnupg_dir.join("trust.txt"),
            tmp.path().join("my_secret_plan.md"),
            tmp.path().join("client_credential.json"),
            tmp.path().join("refresh_token.txt"),
            tmp.path().join("admin_password.md"),
            tmp.path().join("server.key"),
            tmp.path().join("cert.pem"),
            tmp.path().join("bundle.pfx"),
        ];
        for p in &bad_paths {
            write_with_mtime(p, "sensitive", now);
            assert!(
                is_excluded_artifact_path(p),
                "expected excluded: {}",
                p.display()
            );
        }

        let good_doc = tmp.path().join("report.md");
        write_with_mtime(&good_doc, "# Report", now);

        let mut session = dummy_session("conv-sec-001", Provider::Google, "hearth");
        let mut msg = String::new();
        for p in &bad_paths {
            msg.push_str(&format!("See {} ", p.display()));
        }
        let good_uri = format!(
            "file:///{}",
            good_doc.to_string_lossy().replace('\\', "/").trim_start_matches('/')
        );
        // Mention both URI and raw path to verify deduplication too.
        msg.push_str(&format!("and [report]({good_uri}#L1-L5) plus {}", good_doc.display()));
        session.last_message = msg;

        let artifacts = scan_session_artifacts(&paths, &session);
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].name, "report.md");
        assert_eq!(artifacts[0].kind, ArtifactKind::Markdown);

        // UNC / remote paths must always be excluded.
        assert!(is_excluded_artifact_path(Path::new(r"\\attacker\share\report.md")));
        assert!(is_excluded_artifact_path(Path::new("//attacker/share/report.md")));
        assert!(is_excluded_artifact_path(Path::new(r"\\?\UNC\attacker\share\report.md")));
    }

    #[test]
    fn claude_artifacts_dir_discovers_matching_docs() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let artifacts_dir = paths.claude_projects_dir.parent().unwrap().join("artifacts");
        let now = Utc::now();

        write_with_mtime(
            &artifacts_dir.join("hearth-architecture.json"),
            "{}",
            now - Duration::minutes(1),
        );
        write_with_mtime(
            &artifacts_dir.join("hearth-secret.json"),
            "{}",
            now - Duration::minutes(1),
        );
        write_with_mtime(
            &artifacts_dir.join("other-repo.md"),
            "# Other",
            now - Duration::hours(4),
        );

        let mut session = dummy_session("cl-art-001", Provider::Anthropic, "hearth");
        session.started_at = Some(now - Duration::minutes(5));
        session.updated_at = Some(now);

        let artifacts = scan_session_artifacts(&paths, &session);
        let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["hearth-architecture.json"]);
    }

    #[test]
    fn codex_plans_and_artifacts_discover_matching_files() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let codex_dir = tmp.path().join(".codex");
        let now = Utc::now();

        write_with_mtime(
            &codex_dir.join("plans").join("hearth-rollout.md"),
            "# Rollout",
            now - Duration::minutes(3),
        );
        write_with_mtime(
            &codex_dir.join("artifacts").join("codex-007-demo.html"),
            "<h1>Demo</h1>",
            now - Duration::hours(2),
        );
        write_with_mtime(
            &codex_dir.join("plans").join("unrelated.md"),
            "# Nope",
            now - Duration::hours(6),
        );
        write_with_mtime(
            &codex_dir.join("plans").join("hearth-token.md"),
            "secret",
            now - Duration::minutes(1),
        );

        let mut session = dummy_session("codex-007", Provider::OpenRouter, "hearth");
        session.model = "codex-mini-latest".into();
        session.started_at = Some(now - Duration::minutes(5));
        session.updated_at = Some(now);

        let artifacts = scan_session_artifacts(&paths, &session);
        let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["hearth-rollout.md", "codex-007-demo.html"]);
    }

    #[test]
    fn opencode_cwd_plans_and_artifacts_discover_safe_local_files() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let cwd = tmp.path().join("repo");
        let now = Utc::now();

        write_with_mtime(
            &cwd.join(".opencode").join("plans").join("spec.md"),
            "# Spec",
            now - Duration::seconds(5),
        );
        write_with_mtime(
            &cwd.join(".opencode").join("artifacts").join("bundle.html"),
            "<h1>Bundle</h1>",
            now - Duration::seconds(15),
        );
        write_with_mtime(
            &cwd.join(".opencode").join("plans").join(".env"),
            "KEY=1",
            now,
        );
        write_with_mtime(
            &cwd.join(".opencode").join("artifacts").join("api_credential.json"),
            "{}",
            now,
        );

        let mut session = dummy_session("oc-001", Provider::OpenCode, "repo");
        session.cwd = Some(cwd);

        let artifacts = scan_session_artifacts(&paths, &session);
        let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["spec.md", "bundle.html"]);
    }

    #[test]
    fn multi_message_scan_covers_last_24_messages_across_api_providers() {
        let tmp = TempDir::new().unwrap();
        let paths = test_paths(tmp.path());
        let now = Utc::now();

        // Create 26 distinct doc files so the oldest 2 fall outside the last-24 window.
        let mut messages = Vec::new();
        for idx in 0..26 {
            let p = tmp.path().join(format!("note_{idx:02}.md"));
            write_with_mtime(&p, &format!("# Note {idx}"), now - Duration::seconds(30 - idx as i64));
            messages.push(format!("Generated artifact at {}", p.display()));
        }
        // Also drop a secret file in the latest message and a duplicate of note_25.
        let secret = tmp.path().join("secret_dump.md");
        write_with_mtime(&secret, "nope", now);
        let last_doc = tmp.path().join("note_25.md");
        messages.last_mut().unwrap().push_str(&format!(
            " and {} plus {}",
            secret.display(),
            last_doc.display()
        ));

        for provider in [Provider::OpenRouter, Provider::Mistral, Provider::Groq, Provider::GoogleApi] {
            let session = dummy_session("api-001", provider, "hearth");
            let artifacts = scan_session_artifacts_with_messages(&paths, &session, &messages);
            // Bounded to MAX_ARTIFACTS (16) and never includes excluded paths or messages older than last 24.
            assert_eq!(artifacts.len(), MAX_ARTIFACTS);
            assert_eq!(artifacts[0].name, "note_25.md");
            assert!(artifacts.iter().all(|a| a.name != "note_00.md"));
            assert!(artifacts.iter().all(|a| a.name != "note_01.md"));
            assert!(artifacts.iter().all(|a| a.name != "secret_dump.md"));
        }

        // Verify note_02 IS discovered when fewer than MAX_ARTIFACTS total messages are scanned.
        let short_slice = &messages[..25]; // indices 0..=24 -> last 24 are 1..=24
        let session = dummy_session("api-short", Provider::Groq, "hearth");
        let artifacts = scan_session_artifacts_with_messages(&paths, &session, short_slice);
        assert!(artifacts.iter().all(|a| a.name != "note_00.md"));
        assert!(artifacts.iter().any(|a| a.name == "note_24.md"));
    }
}
