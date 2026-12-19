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

/// Scans background task logs associated with `session` (currently Antigravity
/// `.system_generated/tasks/*.log`). Strictly read-only.
pub fn scan_session_background_tasks(
    paths: &HearthPaths,
    session: &SessionRecord,
    now: DateTime<Utc>,
) -> Vec<BackgroundTaskInfo> {
    if session.provider != Provider::Google || !is_safe_session_id(&session.id) {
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
}
