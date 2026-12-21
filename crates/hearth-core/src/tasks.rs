//! Background task log scanner for traceability in active agent sessions.

use crate::model::{truncate_clean, Provider, SessionRecord};
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_TASKS_PER_SESSION: usize = 16;
const MAX_CLAUDE_TEMP_VISITS: usize = 64;
const CLAUDE_TASK_WINDOW_SECS: i64 = 2 * 3600;
const TAIL_READ_BYTES: u64 = 2048;
const LAST_LINE_MAX_CHARS: usize = 96;
/// A log written within this window counts as active. Task logs carry no completion marker, so this is a
/// recency signal, not proof that the task is still running.
const ACTIVE_WINDOW_SECS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTaskInfo {
    pub id: String,
    pub label: String,
    /// `"active"` or `"idle"`, from how recently the log was written.
    pub status: String,
    pub is_active: bool,
    pub updated_at: Option<DateTime<Utc>>,
    pub log_path: Option<PathBuf>,
    pub size_bytes: u64,
    pub last_line: String,
}

/// Scans background task logs associated with `session` (Antigravity
/// `.system_generated/tasks/*.log` and Claude Code temp `tasks/*.output` / `tasks/*.log`).
/// Strictly read-only.
pub fn scan_session_background_tasks(
    paths: &HearthPaths,
    session: &SessionRecord,
    now: DateTime<Utc>,
) -> Vec<BackgroundTaskInfo> {
    match session.provider {
        Provider::Google => scan_agy_background_tasks(paths, session, now),
        Provider::Anthropic => {
            let temp_root = std::env::temp_dir().join("claude");
            scan_claude_temp_tasks(&temp_root, session, now)
        }
        _ => Vec::new(),
    }
}

fn scan_agy_background_tasks(
    paths: &HearthPaths,
    session: &SessionRecord,
    now: DateTime<Utc>,
) -> Vec<BackgroundTaskInfo> {
    if !is_safe_session_id(&session.id) {
        return Vec::new();
    }

    let tasks_dir = paths
        .agy_brain_dir
        .join(&session.id)
        .join(".system_generated")
        .join("tasks");
    let Ok(entries) = fs::read_dir(&tasks_dir) else {
        return Vec::new();
    };

    let mut candidates: Vec<(SystemTime, u64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        // `fs::metadata`, not `DirEntry::metadata`: on Windows the latter can report a stale size and mtime
        // for a log another process still has open.
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let size_bytes = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        candidates.push((mtime, size_bytes, stem, path));
    }

    finalize_task_candidates(candidates, now)
}

/// Scans Claude Code temp task logs (`tasks/*.output` or `tasks/*.log`) up to 2 directory levels
/// below `temp_root`. Bounded and strictly read-only.
fn scan_claude_temp_tasks(
    temp_root: &Path,
    session: &SessionRecord,
    now: DateTime<Utc>,
) -> Vec<BackgroundTaskInfo> {
    let Some(session_updated_at) = session.updated_at else {
        return Vec::new();
    };
    if !temp_root.is_dir() {
        return Vec::new();
    }

    let id_lower = (is_safe_session_id(&session.id) && session.id.len() >= 4)
        .then(|| session.id.to_ascii_lowercase());
    let cwd_slug = session.cwd.as_deref().map(claude_project_slug);
    let repo_lower = (session.repo.len() >= 3 && !session.repo.eq_ignore_ascii_case("general"))
        .then(|| session.repo.to_ascii_lowercase());

    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = vec![(temp_root.to_path_buf(), 0)];
    let mut candidates: Vec<(SystemTime, u64, String, PathBuf)> = Vec::new();

    while let Some((dir, depth)) = stack.pop() {
        if visited >= MAX_CLAUDE_TEMP_VISITS {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if visited >= MAX_CLAUDE_TEMP_VISITS {
                break;
            }
            visited += 1;
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if ft.is_dir() {
                let is_tasks_dir = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("tasks"));
                if is_tasks_dir {
                    scan_claude_tasks_leaf(
                        &path,
                        id_lower.as_deref(),
                        cwd_slug.as_deref(),
                        repo_lower.as_deref(),
                        session_updated_at,
                        &mut visited,
                        &mut candidates,
                    );
                } else if depth < 2 {
                    stack.push((path, depth + 1));
                }
            }
        }
    }

    finalize_task_candidates(candidates, now)
}

fn scan_claude_tasks_leaf(
    tasks_dir: &Path,
    id_lower: Option<&str>,
    cwd_slug: Option<&str>,
    repo_lower: Option<&str>,
    session_updated_at: DateTime<Utc>,
    visited: &mut usize,
    candidates: &mut Vec<(SystemTime, u64, String, PathBuf)>,
) {
    let Ok(entries) = fs::read_dir(tasks_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited >= MAX_CLAUDE_TEMP_VISITS {
            break;
        }
        *visited += 1;
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("output") || ext.eq_ignore_ascii_case("log"));
        if !ext_ok {
            continue;
        }
        if !claude_task_path_matches(&path, id_lower, cwd_slug, repo_lower) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if mtime == SystemTime::UNIX_EPOCH {
            continue;
        }
        let updated_at = DateTime::<Utc>::from(mtime);
        if (updated_at - session_updated_at).num_seconds().abs() > CLAUDE_TASK_WINDOW_SECS {
            continue;
        }
        candidates.push((mtime, meta.len(), stem, path));
    }
}

fn claude_project_slug(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| match c {
            ':' | '\\' | '/' | '_' => '-',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

fn claude_task_path_matches(
    path: &Path,
    id_lower: Option<&str>,
    cwd_slug: Option<&str>,
    repo_lower: Option<&str>,
) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if id_lower.is_some_and(|id| normalized.contains(id)) {
        return true;
    }
    if cwd_slug.is_some_and(|slug| !slug.is_empty() && normalized.contains(slug)) {
        return true;
    }
    if let Some(repo) = repo_lower {
        if normalized
            .split('/')
            .any(|seg| seg == repo || seg.ends_with(&format!("-{repo}")) || seg.contains(&format!("-{repo}-")))
        {
            return true;
        }
    }
    false
}

fn finalize_task_candidates(
    mut candidates: Vec<(SystemTime, u64, String, PathBuf)>,
    now: DateTime<Utc>,
) -> Vec<BackgroundTaskInfo> {
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.truncate(MAX_TASKS_PER_SESSION);

    let mut tasks: Vec<BackgroundTaskInfo> = candidates
        .into_iter()
        .map(|(mtime, size_bytes, stem, path)| {
            let updated_at = (mtime != SystemTime::UNIX_EPOCH).then(|| DateTime::<Utc>::from(mtime));
            let is_active =
                updated_at.is_some_and(|t| (now - t).num_seconds() < ACTIVE_WINDOW_SECS);
            let status = if is_active { "active" } else { "idle" }.to_string();
            let last_line = read_last_printable_line(&path, size_bytes);
            BackgroundTaskInfo {
                label: stem.clone(),
                id: stem,
                status,
                is_active,
                updated_at,
                log_path: Some(path),
                size_bytes,
                last_line,
            }
        })
        .collect();

    tasks.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    tasks
}

fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.contains('/')
        && !id.contains('\\')
}

fn read_last_printable_line(path: &Path, size_bytes: u64) -> String {
    if size_bytes == 0 {
        return String::new();
    }
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let tail_len = size_bytes.min(TAIL_READ_BYTES);
    if file.seek(SeekFrom::End(-(tail_len as i64))).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity(tail_len as usize);
    if file.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines().rev() {
        let cleaned: String = line.chars().filter(|c| !c.is_control()).collect();
        let trimmed = cleaned.trim();
        if !trimmed.is_empty() {
            return truncate_clean(trimmed, LAST_LINE_MAX_CHARS);
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionStatus, TokenUsage};
    use std::io::Write;
    use std::time::Duration;
    use tempfile::TempDir;

    fn dummy_session(id: &str, provider: Provider) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider,
            model: "Gemini".into(),
            title: "Test".into(),
            repo: "hearth".into(),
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

    fn write_log_with_mtime(path: &Path, body: &str, mtime: SystemTime) {
        let mut f = fs::File::create(path).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        f.flush().unwrap();
        f.set_modified(mtime).unwrap();
        drop(f);
        let got = fs::metadata(path).unwrap().modified().unwrap();
        let drift = got.duration_since(mtime).unwrap_or_else(|e| e.duration());
        assert!(drift < Duration::from_secs(1), "set_modified did not stick on {}", path.display());
    }

    #[test]
    fn sorts_active_first_detects_status_and_reads_tail_line() {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let session_id = "conv-tasks-001";
        let tasks_dir = paths
            .agy_brain_dir
            .join(session_id)
            .join(".system_generated")
            .join("tasks");
        fs::create_dir_all(&tasks_dir).unwrap();

        let base_sys = SystemTime::now();
        let now = DateTime::<Utc>::from(base_sys);

        // Older finished task with control chars and trailing blank line
        let old_log = tasks_dir.join("build_old.log");
        write_log_with_mtime(
            &old_log,
            "compiling step 1\nfinished ok\x07\n   \n",
            base_sys - Duration::from_secs(120),
        );

        // Newer active task with > 2048 bytes of filler before the final line
        let run_log = tasks_dir.join("cargo_test.log");
        let mut big_body = "x".repeat(3000);
        big_body.push_str("\nrunning 42 tests... test result: ok\n");
        write_log_with_mtime(&run_log, &big_body, base_sys - Duration::from_secs(5));

        // Non-.log file should be ignored
        fs::write(tasks_dir.join("ignore.txt"), "not a log").unwrap();

        let session = dummy_session(session_id, Provider::Google);
        let tasks = scan_session_background_tasks(&paths, &session, now);
        assert_eq!(tasks.len(), 2);

        assert_eq!(tasks[0].id, "cargo_test");
        assert_eq!(tasks[0].status, "active");
        assert!(tasks[0].is_active);
        assert_eq!(tasks[0].last_line, "running 42 tests... test result: ok");
        assert!(tasks[0].size_bytes > 3000);

        assert_eq!(tasks[1].id, "build_old");
        assert_eq!(tasks[1].status, "idle");
        assert!(!tasks[1].is_active);
        assert_eq!(tasks[1].last_line, "finished ok");

        // Non-Google sessions return empty
        let claude_session = dummy_session(session_id, Provider::Anthropic);
        assert!(scan_session_background_tasks(&paths, &claude_session, now).is_empty());
    }

    #[test]
    fn truncates_long_last_line_and_caps_at_sixteen_tasks() {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let session_id = "conv-tasks-cap";
        let tasks_dir = paths
            .agy_brain_dir
            .join(session_id)
            .join(".system_generated")
            .join("tasks");
        fs::create_dir_all(&tasks_dir).unwrap();

        let base_sys = SystemTime::now();
        let now = DateTime::<Utc>::from(base_sys);
        let long_line = "a".repeat(150);
        for i in 0..20u64 {
            let p = tasks_dir.join(format!("task_{i:02}.log"));
            write_log_with_mtime(&p, &long_line, base_sys - Duration::from_secs(60 + i));
        }

        let session = dummy_session(session_id, Provider::Google);
        let tasks = scan_session_background_tasks(&paths, &session, now);
        assert_eq!(tasks.len(), 16);
        assert_eq!(tasks[0].id, "task_00");
        assert!(tasks[0].last_line.ends_with('…'));
        assert!(tasks[0].last_line.chars().count() <= 97);
    }

    #[test]
    fn claude_temp_tasks_scans_matching_output_logs() {
        let tmp = TempDir::new().unwrap();
        let temp_root = tmp.path().join("claude");
        let base_sys = SystemTime::now();
        let now = DateTime::<Utc>::from(base_sys);

        let mut session = dummy_session("cl-session-42", Provider::Anthropic);
        session.repo = "hearth".into();
        session.cwd = Some(PathBuf::from(r"D:\code\hearth"));
        session.updated_at = Some(now);

        // Matches session id, 2 levels deep under temp_root, active
        let by_id = temp_root
            .join("D--code-hearth")
            .join("cl-session-42")
            .join("tasks")
            .join("build_app.output");
        fs::create_dir_all(by_id.parent().unwrap()).unwrap();
        write_log_with_mtime(
            &by_id,
            "compiling...\nbuild complete\n",
            base_sys - Duration::from_secs(4),
        );

        // Matches project slug / repo, 1 level deep, idle (within 2h window)
        let by_slug = temp_root
            .join("D--code-hearth")
            .join("tasks")
            .join("test_run.log");
        fs::create_dir_all(by_slug.parent().unwrap()).unwrap();
        write_log_with_mtime(
            &by_slug,
            "running suite\nall tests passed\n",
            base_sys - Duration::from_secs(600),
        );

        // Matches slug, but older than 2 hours -> excluded
        let stale = temp_root
            .join("D--code-hearth")
            .join("tasks")
            .join("old_task.output");
        write_log_with_mtime(
            &stale,
            "stale line",
            base_sys - Duration::from_secs(3 * 3600),
        );

        // Wrong extension -> excluded
        fs::write(
            temp_root.join("D--code-hearth").join("tasks").join("notes.txt"),
            "ignore me",
        )
        .unwrap();

        // Unrelated repo and session id -> excluded
        let unrelated = temp_root
            .join("D--code-otherrepo")
            .join("tasks")
            .join("unrelated.output");
        fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        write_log_with_mtime(
            &unrelated,
            "other output",
            base_sys - Duration::from_secs(5),
        );

        let tasks = scan_claude_temp_tasks(&temp_root, &session, now);
        assert_eq!(tasks.len(), 2);

        assert_eq!(tasks[0].id, "build_app");
        assert_eq!(tasks[0].status, "active");
        assert!(tasks[0].is_active);
        assert_eq!(tasks[0].last_line, "build complete");

        assert_eq!(tasks[1].id, "test_run");
        assert_eq!(tasks[1].status, "idle");
        assert!(!tasks[1].is_active);
        assert_eq!(tasks[1].last_line, "all tests passed");
    }
}
