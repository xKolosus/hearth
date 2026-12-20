//! Plan-limit hits found in Claude Code transcripts. A session that hits a plan limit records a
//! `"rate_limit_info":{"status":"rejected","resetsAt":<unix secs>,"rateLimitType":"five_hour",...}` object (seen at
//! `apiErrorParams.rate_limit_info`). Desktop sessions never run the statusline, so this is the one quota signal
//! they leave. The transcript format is internal: everything here is parsed defensively and nothing panics.
//! Read-only below `projects_dir`; the only write is the best-effort cache in the state dir.
//!
//! `overageStatus` / `isUsingOverage` are ignored on purpose: a rejected hit means the plan route is blocked
//! until `resetsAt`, whatever the overage state says.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Only files modified within this many days are looked at.
const MAX_AGE_DAYS: i64 = 8;
/// A reset further ahead than this is not believed.
const MAX_AHEAD_DAYS: i64 = 8;
/// Only the end of each file is read.
const TAIL_BYTES: u64 = 512 * 1024;
/// At most this many files, newest first.
const MAX_FILES: usize = 400;
/// Folder levels below `projects_dir`: project, session, `subagents`.
const MAX_DEPTH: usize = 3;
/// A grown file is re-read from this far before its old end.
const OVERLAP: u64 = 4096;
const NEEDLE: &[u8] = b"rate_limit_info";
const CACHE_FILE: &str = "claude-limit-hits.json";
const CACHE_VERSION: u32 = 2;
/// How many bytes from a file's start identify it: transcripts only grow, so a changed start means it was rewritten.
const HEAD_BYTES: u64 = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitHit {
    /// "5h", "weekly", or the raw `rateLimitType` (printable, at most 32 characters) for anything else.
    pub window: String,
    pub resets_at: DateTime<Utc>,
    /// When the line was written (its `timestamp`, else the file's mtime).
    pub seen_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredHit {
    window: String,
    resets_at: i64,
    seen_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FileEntry {
    len: u64,
    mtime_ns: i64,
    /// FNV-1a of the first `HEAD_BYTES`: if it changed, the file was rewritten, not appended to.
    #[serde(default)]
    head: u64,
    hits: Vec<StoredHit>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: BTreeMap<String, FileEntry>,
}

fn clean_window(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(32).collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        return None;
    }
    Some(match cleaned.as_str() {
        "five_hour" => "5h".to_string(),
        "seven_day" => "weekly".to_string(),
        _ => cleaned,
    })
}

fn secs_to_time(n: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(if n > 1_000_000_000_000 { n / 1000 } else { n }, 0)
}

fn time_of(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        if let Ok(d) = DateTime::parse_from_rfc3339(s) {
            return Some(d.with_timezone(&Utc));
        }
        return s.trim().parse::<i64>().ok().and_then(secs_to_time);
    }
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).and_then(secs_to_time)
}

/// The `rate_limit_info` object at the line's top level or one of its usual homes. Not searched at any depth.
fn info_of(v: &Value) -> Option<&Value> {
    ["", "apiErrorParams", "message", "data"]
        .iter()
        .filter_map(|k| if k.is_empty() { Some(v) } else { v.get(*k) })
        .filter_map(|o| o.get("rate_limit_info"))
        .find(|i| i.is_object())
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let first = needle[0];
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        match hay[i..hay.len() - needle.len() + 1].iter().position(|b| *b == first) {
            None => return None,
            Some(p) => {
                i += p;
                if &hay[i..i + needle.len()] == needle {
                    return Some(i);
                }
                i += 1;
            }
        }
    }
    None
}

/// The rejected hits on one transcript line (raw bytes: only a line holding the needle is decoded).
fn hits_in_line(line: &[u8], file_time: DateTime<Utc>) -> Option<StoredHit> {
    find_sub(line, NEEDLE)?;
    let v: Value = serde_json::from_slice(line).ok()?;
    let info = info_of(&v)?;
    if info.get("status").and_then(Value::as_str) != Some("rejected") {
        return None;
    }
    let resets_at = info.get("resetsAt").and_then(time_of)?;
    let window = clean_window(info.get("rateLimitType").and_then(Value::as_str)?)?;
    let seen_at = v.get("timestamp").and_then(time_of).unwrap_or(file_time);
    Some(StoredHit { window, resets_at: resets_at.timestamp(), seen_at: seen_at.timestamp() })
}

/// Bytes `[from, len)` of a file, cut to whole lines. It reads from `from - 1` and drops up to the first newline,
/// so a line starting exactly at `from` is kept and a cut one is not. No newline in the buffer: skipped (empty).
fn head_hash(path: &Path) -> Option<u64> {
    let bytes = read_from(path, 0, HEAD_BYTES)?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Some(h)
}

fn read_from(path: &Path, from: u64, len: u64) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let start = from.saturating_sub(1);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity(len.saturating_sub(start).min(TAIL_BYTES + OVERLAP + 1) as usize);
    f.take(len.saturating_sub(start)).read_to_end(&mut buf).ok()?;
    if from > 0 {
        return Some(match buf.iter().position(|b| *b == b'\n') {
            Some(p) => buf.split_off(p + 1),
            None => Vec::new(),
        });
    }
    Some(buf)
}

/// Folds the hits of `bytes` into `into`, one per window with the latest reset.
fn scan_bytes(bytes: &[u8], file_time: DateTime<Utc>, into: &mut Vec<StoredHit>) {
    if find_sub(bytes, NEEDLE).is_none() {
        return;
    }
    for line in bytes.split(|b| *b == b'\n') {
        if let Some(h) = hits_in_line(line, file_time) {
            match into.iter_mut().find(|x| x.window == h.window) {
                Some(old) if old.resets_at >= h.resets_at => {}
                Some(old) => *old = h,
                None => into.push(h),
            }
        }
    }
}

struct Candidate {
    path: PathBuf,
    len: u64,
    mtime: DateTime<Utc>,
    mtime_ns: i64,
}

fn collect_files(dir: &Path, depth: usize, cutoff: DateTime<Utc>, out: &mut Vec<Candidate>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                collect_files(&path, depth + 1, cutoff, out);
            }
        } else if ft.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(modified) = meta.modified() else { continue };
            let mtime = DateTime::<Utc>::from(modified);
            if mtime >= cutoff {
                let mtime_ns = modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|d| i64::try_from(d.as_nanos()).ok())
                    .unwrap_or(0);
                out.push(Candidate { path, len: meta.len(), mtime, mtime_ns });
            }
        }
    }
}

fn load_cache(state_dir: Option<&Path>) -> Cache {
    let Some(dir) = state_dir else { return Cache::default() };
    let cache: Option<Cache> =
        std::fs::read(dir.join(CACHE_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    cache.filter(|c| c.version == CACHE_VERSION).unwrap_or_default()
}

fn save_cache(state_dir: Option<&Path>, cache: &Cache) {
    let Some(dir) = state_dir else { return };
    let Ok(json) = serde_json::to_vec(cache) else { return };
    let tmp = dir.join(format!("{CACHE_FILE}.tmp"));
    if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, dir.join(CACHE_FILE)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// [`claude_limit_events`] with a cache in `state_dir`: only files whose length or mtime changed are read again, and
/// a file that only grew is read from just before its old end. A missing or corrupt cache is a full scan.
pub fn claude_limit_events_cached(projects_dir: &Path, state_dir: Option<&Path>, now: DateTime<Utc>) -> Vec<LimitHit> {
    let mut files = Vec::new();
    collect_files(projects_dir, 0, now - Duration::days(MAX_AGE_DAYS), &mut files);
    files.sort_by(|a, b| b.mtime.cmp(&a.mtime));
    files.truncate(MAX_FILES);

    let old = load_cache(state_dir);
    let mut new = Cache { version: CACHE_VERSION, files: BTreeMap::new() };
    let mut changed = old.files.len() != files.len();
    for c in &files {
        let key = c.path.to_string_lossy().to_string();
        let prev = old.files.get(&key);
        let head = head_hash(&c.path);
        // A file whose start changed was rewritten: forget what was cached for it and read its tail afresh.
        let prev = prev.filter(|p| head.is_some_and(|h| h == p.head));
        let entry = match prev {
            Some(p) if p.len == c.len && p.mtime_ns == c.mtime_ns => p.clone(),
            _ => {
                changed = true;
                let mut hits = Vec::new();
                let from = match prev {
                    // Grew: only the new part, from a little before the old end (never past the tail window).
                    Some(p) if c.len > p.len => {
                        hits = p.hits.clone();
                        p.len.saturating_sub(OVERLAP).max(c.len.saturating_sub(TAIL_BYTES))
                    }
                    _ => c.len.saturating_sub(TAIL_BYTES),
                };
                if let Some(bytes) = read_from(&c.path, from, c.len) {
                    scan_bytes(&bytes, c.mtime, &mut hits);
                }
                FileEntry { len: c.len, mtime_ns: c.mtime_ns, head: head.unwrap_or(0), hits }
            }
        };
        new.files.insert(key, entry);
    }
    if changed {
        save_cache(state_dir, &new);
    }

    let (lo, hi) = (now, now + Duration::days(MAX_AHEAD_DAYS));
    let mut best: HashMap<String, LimitHit> = HashMap::new();
    for h in new.files.values().flat_map(|e| e.hits.iter()) {
        let (Some(resets_at), Some(seen_at)) = (secs_to_time(h.resets_at), secs_to_time(h.seen_at)) else { continue };
        if resets_at <= lo || resets_at > hi {
            continue;
        }
        if best.get(&h.window).is_none_or(|o| o.resets_at < resets_at) {
            best.insert(h.window.clone(), LimitHit { window: h.window.clone(), resets_at, seen_at });
        }
    }
    let mut v: Vec<LimitHit> = best.into_values().collect();
    v.sort_by(|a, b| a.window.cmp(&b.window));
    v
}

/// The plan-limit hits still in force at `now` (no cache): per window, the one with the latest `resets_at`.
pub fn claude_limit_events(projects_dir: &Path, now: DateTime<Utc>) -> Vec<LimitHit> {
    claude_limit_events_cached(projects_dir, None, now)
}
