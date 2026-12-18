use crate::model::{truncate_clean, MessagePreview};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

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
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let after = &raw[start + "<USER_REQUEST>".len()..];
        if let Some(end) = after.find("</USER_REQUEST>") {
            return after[..end].trim().to_string();
        }
        return after.trim().to_string();
    }
    raw.trim().to_string()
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
