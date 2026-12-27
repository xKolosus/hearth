use crate::model::{truncate_clean, MessagePreview};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct AgySummaryMeta {
    pub(super) title: String,
    pub(super) agent_name: String,
    pub(super) parent_conversation_id: String,
    /// The first folder it works in.
    pub(super) workspace: Option<PathBuf>,
}

/// Rows read from `conversation_summaries.db`; agy's summaries table holds a few hundred conversations.
const MAX_SUMMARY_ROWS: u32 = 2000;

#[derive(Default)]
struct CachedSummaries {
    /// `(len, mtime)` of the database and of its `-wal` file: agy keeps the db in WAL mode, so recent writes may
    /// only show in the WAL.
    stamp: [(u64, Option<SystemTime>); 2],
    summaries: Arc<HashMap<String, AgySummaryMeta>>,
}

fn file_stamp(path: &Path) -> (u64, Option<SystemTime>) {
    std::fs::metadata(path).map_or((0, None), |m| (m.len(), m.modified().ok()))
}

/// How long a summaries read waits for agy to finish a write before giving up (and keeping the last good read).
const SUMMARY_BUSY_MS: u64 = 1000;

/// Strictly read-only loader for Antigravity's `conversation_summaries.db` located beside `brain_dir`, cached until
/// the database or its WAL changes. Empty if it is missing or its schema differs; a read that fails while agy
/// writes keeps the last good summaries.
pub(super) fn load_agy_summaries(brain_dir: &Path) -> Arc<HashMap<String, AgySummaryMeta>> {
    // One for each database: agy's and the app's.
    static SUMMARY_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedSummaries>>> = OnceLock::new();
    let Some(parent) = brain_dir.parent() else {
        return Arc::default();
    };
    let db_path = parent.join("conversation_summaries.db");
    if !db_path.is_file() {
        return Arc::default();
    }
    let stamp = [file_stamp(&db_path), file_stamp(&parent.join("conversation_summaries.db-wal"))];

    let lock = SUMMARY_CACHE.get_or_init(Mutex::default);
    if let Ok(guard) = lock.lock() {
        if let Some(kept) = guard.get(&db_path).filter(|c| c.stamp == stamp) {
            return kept.summaries.clone();
        }
    }

    // A read that fails (agy holds the database mid-write) keeps the last good summaries and leaves the stamp
    // alone, so the next scan reads again. Caching an empty map here made every agy title fall back to its
    // first prompt until the database next changed.
    let Some(summaries) = read_agy_summaries(&db_path) else {
        let kept = lock.lock().ok().and_then(|g| g.get(&db_path).map(|c| c.summaries.clone()));
        return kept.unwrap_or_default();
    };
    let summaries = Arc::new(summaries);
    if let Ok(mut guard) = lock.lock() {
        guard.insert(db_path, CachedSummaries { stamp, summaries: summaries.clone() });
    }
    summaries
}

/// Reads the rows that carry a title, an agent name, a parent or a folder. The columns used are `NOT NULL DEFAULT ""` in
/// agy's schema; NULLs are still tolerated. `None` when the database could not be read whole (busy, locked,
/// missing table): the caller keeps what it had rather than taking an empty or partial map for the truth.
fn read_agy_summaries(db_path: &Path) -> Option<HashMap<String, AgySummaryMeta>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(SUMMARY_BUSY_MS));
    let mut stmt = conn
        .prepare(
        "SELECT conversation_id, title, agent_name, parent_conversation_id, workspace_uris FROM conversation_summaries
         WHERE title <> '' OR agent_name <> '' OR parent_conversation_id <> '' OR workspace_uris LIKE '%file:%'
         ORDER BY last_modified_time DESC LIMIT ?1",
        )
        .ok()?;
    let mut map = HashMap::new();
    let rows = stmt
        .query_map([MAX_SUMMARY_ROWS], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            AgySummaryMeta {
                title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                agent_name: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                parent_conversation_id: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                workspace: row.get::<_, Option<String>>(4)?.as_deref().and_then(first_folder),
            },
        ))
        })
        .ok()?;
    for row in rows {
        let (id, meta) = row.ok()?;
        let id = id.trim();
        if !id.is_empty() {
            map.insert(id.to_string(), meta);
        }
    }
    Some(map)
}

/// The first local folder of a `["file:///d%3A/code/hearth"]` list.
pub(super) fn first_folder(uris: &str) -> Option<PathBuf> {
    let uris: Vec<String> = serde_json::from_str(uris).ok()?;
    let path = uris.iter().find_map(|u| u.strip_prefix("file://").filter(|p| p.starts_with('/') && !p.starts_with("//")))?;
    let path = crate::artifact_scan::percent_decode(path);
    // "/d:/code" on Windows, with the drive as everything else writes it.
    let drive = path.as_bytes().get(1).filter(|c| c.is_ascii_alphabetic() && path.as_bytes().get(2) == Some(&b':'));
    Some(match drive {
        Some(letter) => PathBuf::from(format!("{}{}", letter.to_ascii_uppercase() as char, &path[2..])),
        None => PathBuf::from(path),
    })
}

#[derive(Default)]
struct CachedHistoryMap {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
    workspaces: HashMap<String, PathBuf>,
}

pub(super) fn load_agy_history_workspaces(brain_dir: &Path) -> HashMap<String, PathBuf> {
    static HIST_CACHE: OnceLock<Mutex<CachedHistoryMap>> = OnceLock::new();
    let Some(parent) = brain_dir.parent() else {
        return HashMap::new();
    };
    let hist_path = parent.join("history.jsonl");
    let Ok(meta) = std::fs::metadata(&hist_path) else {
        return HashMap::new();
    };
    let len = meta.len();
    let mtime = meta.modified().ok();

    let lock = HIST_CACHE.get_or_init(|| Mutex::new(CachedHistoryMap::default()));
    if let Ok(guard) = lock.lock() {
        if guard.path == hist_path && guard.len == len && guard.mtime == mtime {
            return guard.workspaces.clone();
        }
    }

    let mut workspaces = HashMap::new();
    if let Ok(file) = File::open(&hist_path) {
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.contains("workspace") {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                let cid = v
                    .get("conversationId")
                    .or_else(|| v.get("conversation_id"))
                    .and_then(|x| x.as_str());
                let ws = v.get("workspace").and_then(|x| x.as_str());
                if let (Some(cid), Some(ws)) = (cid, ws) {
                    if !cid.is_empty() && !ws.is_empty() {
                        workspaces.insert(cid.to_string(), PathBuf::from(ws));
                    }
                }
            }
        }
    }

    if let Ok(mut guard) = lock.lock() {
        guard.path = hist_path;
        guard.len = len;
        guard.mtime = mtime;
        guard.workspaces = workspaces.clone();
    }
    workspaces
}

pub(super) fn extract_system_sender_id(raw: &str) -> Option<String> {
    let pos = raw.find("sender=")?;
    let rest = &raw[pos + "sender=".len()..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if token.len() >= 8 {
        Some(token)
    } else {
        None
    }
}

pub(super) fn extract_system_task_title(raw: &str) -> String {
    // Subagent transcripts begin with `<SYSTEM_MESSAGE> ... content=<task>`
    if let Some(pos) = raw.find("content=") {
        let after = &raw[pos + "content=".len()..];
        let body = after
            .split("</SYSTEM_MESSAGE>")
            .next()
            .unwrap_or(after)
            .trim();
        // Pick first meaningful line (skipping blank or markdown heading noise)
        for line in body.lines() {
            let t = line.trim().trim_start_matches('#').trim();
            if t.len() >= 6 && !t.starts_with("The following is a") {
                return format!("[sub] {}", truncate_clean(t, 64));
            }
        }
    }
    for line in raw.lines() {
        let t = line.trim();
        if t.len() >= 6
            && !t.starts_with("The following is a")
            && !t.starts_with("<SYSTEM_MESSAGE>")
            && !t.starts_with("[Message]")
        {
            return format!("[sub] {}", truncate_clean(t, 64));
        }
    }
    String::new()
}

pub fn extract_user_request(raw: &str) -> String {
    let body = if let Some(start) = raw.find("<USER_REQUEST>") {
        let after = &raw[start + "<USER_REQUEST>".len()..];
        match after.rfind("</USER_REQUEST>") {
            Some(end) => &after[..end],
            None => after,
        }
    } else {
        raw
    };
    let trimmed = body.trim();
    if trimmed.starts_with("<t3_code_instructions>") {
        if let Some(instr_end) = trimmed.find("</t3_code_instructions>") {
            let tail = trimmed[instr_end + "</t3_code_instructions>".len()..].trim();
            if let Some(after) = tail.strip_prefix("<user_request>") {
                return match after.rfind("</user_request>") {
                    Some(end) => after[..end].trim().to_string(),
                    None => after.trim().to_string(),
                };
            }
            // Delegated child threads carry `<t3_code_instructions>` followed directly by the task text (no `<user_request>`).
            let without_runtime = if tail.ends_with("</runtime_info>") {
                match tail.rfind("<runtime_info>") {
                    Some(rt) => &tail[..rt],
                    None => tail,
                }
            } else {
                tail
            };
            let clean = without_runtime.trim();
            if !clean.is_empty() {
                return clean.to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Extracts an explicit local workspace path from the metadata tail after `</USER_REQUEST>` (e.g.
/// `Active Workspaces:\n- D:\code\hearth` or `Workspace: D:\code\hearth`) when Antigravity has no summary/history
/// entry for the session. Rejects non-local/UNC paths so a transcript can never trigger a network probe.
pub(super) fn extract_prompt_workspace(raw: &str) -> Option<PathBuf> {
    let tail = raw.rsplit_once("</USER_REQUEST>")?.1;
    let mut in_active = false;
    for line in tail.lines() {
        let t = line.trim();
        if in_active {
            if let Some(rest) = t.strip_prefix("- ") {
                if let Some(p) = local_abs_path(rest.trim()) {
                    return Some(p);
                }
            }
            if !t.is_empty() {
                in_active = false;
            }
        }
        if t.eq_ignore_ascii_case("Active Workspaces:") {
            in_active = true;
        } else if let Some(rest) = t.strip_prefix("Workspace:") {
            if let Some(p) = local_abs_path(rest.trim()) {
                return Some(p);
            }
        }
    }
    None
}

fn local_abs_path(s: &str) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    if s.is_empty() {
        return None;
    }
    let p = Path::new(s);
    let ok = match p.components().next() {
        Some(Component::Prefix(pre)) => matches!(pre.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        first => cfg!(not(windows)) && first == Some(Component::RootDir),
    };
    ok.then(|| p.to_path_buf())
}

fn is_image_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .map(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
        .unwrap_or(false)
}

pub(super) fn collect_dir_pngs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file() && is_image_ext(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
}

pub(super) fn push_recent(list: &mut Vec<MessagePreview>, item: MessagePreview) {
    if list.len() >= 14 {
        list.remove(0);
    }
    list.push(item);
}

#[cfg(test)]
mod summary_read_tests {
    use super::*;

    #[test]
    fn a_locked_summaries_database_reads_as_unknown_not_as_empty() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = dir.path().join("conversation_summaries.db");
        let writer = Connection::open(&db).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '',
                   agent_name text NOT NULL DEFAULT '', parent_conversation_id text NOT NULL DEFAULT '',
                   last_modified_time datetime NOT NULL, workspace_uris text NOT NULL DEFAULT '');
                 INSERT INTO conversation_summaries VALUES ('a3ea2d32', 'Hearth and Neon QA', '', '', '2026-12-19', '');",
            )
            .unwrap();
        assert_eq!(read_agy_summaries(&db).unwrap()["a3ea2d32"].title, "Hearth and Neon QA");

        // agy mid-write: an exclusive transaction keeps readers out past the busy wait.
        writer.execute_batch("BEGIN EXCLUSIVE; UPDATE conversation_summaries SET title = 'x';").unwrap();
        assert!(read_agy_summaries(&db).is_none(), "a busy database must not read as 'no titles'");
        writer.execute_batch("ROLLBACK;").unwrap();
        assert_eq!(read_agy_summaries(&db).unwrap().len(), 1);
    }
}
