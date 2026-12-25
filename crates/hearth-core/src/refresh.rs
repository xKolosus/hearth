//! Refreshing a snapshot from the files a change notification named, without walking the transcript folders:
//! Parrots master counts reading only those files as light beside a held build lock, and a full walk as heavy.
//! A path is matched to the session it belongs to and only that transcript is parsed again (the parsers' own
//! `(len, mtime)` cache makes an unchanged one a single file check). OpenCode keeps its sessions in one SQLite
//! store instead of transcripts: [`OpenCodeWatch`] notices when that store's files change, and a refresh naming the
//! store reads its sessions again (one bounded read-only query pass, see [`crate::opencode_store`]).

use crate::agy::{noted_folder, parse_agy_transcript_with_workspace};
use crate::claude::parse_claude_jsonl;
use crate::db::HearthDb;
use crate::model::{Provider, SessionRecord, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::repo::KnownRepo;
use crate::gallery::GallerySource;
use crate::snapshot::assemble;
use crate::opencode_store::{scan_opencode_sessions, store_stamp, StoreStamp};
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// OpenCode's store is checked (two file stats) at most this often.
const OPENCODE_POLL: Duration = Duration::from_secs(2);

/// Notices new OpenCode sessions without a walk: OpenCode writes no transcript files, so no folder watch sees its
/// sessions. The store's db and WAL (size and mtime) are compared on each planner tick.
#[derive(Debug)]
pub struct OpenCodeWatch {
    db: PathBuf,
    stamp: Option<StoreStamp>,
    last: Option<Instant>,
}

impl OpenCodeWatch {
    /// Takes the store as it is now as the baseline: the first full walk reads it anyway.
    pub fn new(paths: &HearthPaths) -> Self {
        let db = paths.opencode_db_path();
        let stamp = store_stamp(&db);
        OpenCodeWatch { db, stamp, last: None }
    }

    /// The store's path when it changed since the last check (and the check is due), for the planner.
    pub fn poll(&mut self, now: Instant) -> Option<PathBuf> {
        if self.last.is_some_and(|t| now.duration_since(t) < OPENCODE_POLL) {
            return None;
        }
        self.last = Some(now);
        let stamp = store_stamp(&self.db);
        if stamp == self.stamp {
            return None;
        }
        self.stamp = stamp;
        Some(self.db.clone())
    }
}

/// True when `path` is OpenCode's store or one of its WAL files.
pub fn is_opencode_store(paths: &HearthPaths, path: &Path) -> bool {
    let db = paths.opencode_db_path();
    if path == db {
        return true;
    }
    let (Some(name), Some(db_name)) = (path.file_name(), db.file_name()) else { return false };
    let (name, db_name) = (name.to_string_lossy(), db_name.to_string_lossy());
    path.parent() == db.parent() && [format!("{db_name}-wal"), format!("{db_name}-shm")].contains(&name.to_string())
}

/// A changed file that is some session's transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transcript {
    /// `<projects>/<encoded project>/<session id>.jsonl`
    Claude { id: String, path: PathBuf },
    /// `<brain>/<conversation id>/.system_generated/logs/transcript.jsonl`
    Agy { id: String, conv_dir: PathBuf, path: PathBuf },
}

/// Which session's transcript `path` is, if any. Anything else (images, subagent logs, history files) is left to
/// the next full walk.
pub fn classify(paths: &HearthPaths, path: &Path) -> Option<Transcript> {
    let is_jsonl = path.extension().and_then(|e| e.to_str()) == Some("jsonl");
    if is_jsonl {
        if let Ok(rest) = path.strip_prefix(&paths.claude_projects_dir) {
            let parts: Vec<_> = rest.components().collect();
            if parts.len() == 2 {
                let id = path.file_stem()?.to_str()?.to_string();
                return Some(Transcript::Claude { id, path: path.to_path_buf() });
            }
        }
        for brain in paths.agy_brain_dirs() {
            let Ok(rest) = path.strip_prefix(&brain) else { continue };
            let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            if parts.len() == 4 && parts[1] == ".system_generated" && parts[2] == "logs" && parts[3] == "transcript.jsonl" {
                let id = parts[0].clone();
                if id.starts_with('.') {
                    return None;
                }
                let conv_dir = brain.join(&id);
                return Some(Transcript::Agy { id, conv_dir, path: path.to_path_buf() });
            }
        }
    }
    None
}

/// Parses one transcript again. For Claude the session's last known working folder stands in for the hint a full walk
/// computes (the encoded project folder). For agy that one may be a guess, so what agy noted is asked for each time.
fn reparse(t: &Transcript, previous: Option<&SessionRecord>, repos: &[KnownRepo], now: DateTime<Utc>) -> Option<SessionRecord> {
    match t {
        Transcript::Claude { id, path } => parse_claude_jsonl(id, path, previous.and_then(|p| p.cwd.as_deref()), repos, now),
        Transcript::Agy { id, conv_dir, path } => {
            let folder = conv_dir.parent().and_then(|brain| noted_folder(brain, id));
            parse_agy_transcript_with_workspace(id, conv_dir, path, folder.as_deref(), repos, now)
        }
    }
}

/// The previous snapshot with the sessions behind `changed` parsed again and everything derived from them
/// (repo groups, gallery of those sessions, quota from Claude's usage, the rows written to hearth.db) brought up to
/// date. Sessions whose file vanished keep their last record until the next full walk.
pub fn refresh_files(
    paths: &HearthPaths,
    db: Option<&mut HearthDb>,
    repos: &[KnownRepo],
    previous: &WorkspaceSnapshot,
    changed: &[PathBuf],
    now: DateTime<Utc>,
) -> WorkspaceSnapshot {
    let mut sessions = previous.all_sessions.clone();
    let mut touched: Vec<String> = Vec::new();
    for t in changed.iter().filter_map(|p| classify(paths, p)) {
        let (id, provider) = match &t {
            Transcript::Claude { id, .. } => (id.clone(), Provider::Anthropic),
            Transcript::Agy { id, .. } => (id.clone(), Provider::Google),
        };
        let at = sessions.iter().position(|s| s.id == id && s.provider == provider);
        let Some(rec) = reparse(&t, at.map(|i| &sessions[i]), repos, now) else { continue };
        match at {
            Some(i) => sessions[i] = rec,
            None => sessions.push(rec),
        }
        touched.push(id);
    }
    if changed.iter().any(|p| is_opencode_store(paths, p)) {
        // Busy or disabled: the store's last good records (or none), as a full walk would show.
        let from_store = scan_opencode_sessions(paths, repos, now);
        touched.extend(from_store.iter().map(|s| s.id.clone()));
        crate::snapshot::merge_opencode_sessions(&mut sessions, from_store);
    }
    let gallery = GallerySource::Reuse { previous: previous.gallery.clone(), changed: touched };
    assemble(paths, db, repos, sessions, gallery, now)
}

/// Transcripts of sessions shown as active: their state turns idle with time alone, and no notification says
/// so, so serve re-checks them now and then (one file check each when unchanged).
pub fn active_transcripts(snap: &WorkspaceSnapshot) -> Vec<PathBuf> {
    snap.all_sessions.iter().filter(|s| s.status.is_active()).filter_map(|s| s.source_path.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> HearthPaths {
        HearthPaths {
            agy_brain_dir: PathBuf::from(r"C:\u\.gemini\antigravity-cli\brain"),
            claude_projects_dir: PathBuf::from(r"C:\u\.claude\projects"),
            hearth_state_dir: PathBuf::from(r"C:\u\.hearth"),
            code_roots: Vec::new(),
        }
    }

    #[test]
    fn only_session_transcripts_are_matched_to_a_session() {
        let p = paths();
        let claude = p.claude_projects_dir.join("D--code-hearth").join("39ed8f4d.jsonl");
        assert_eq!(classify(&p, &claude), Some(Transcript::Claude { id: "39ed8f4d".into(), path: claude.clone() }));

        let agy = p.agy_brain_dir.join("b5bd2028").join(".system_generated").join("logs").join("transcript.jsonl");
        assert_eq!(
            classify(&p, &agy),
            Some(Transcript::Agy { id: "b5bd2028".into(), conv_dir: p.agy_brain_dir.join("b5bd2028"), path: agy.clone() })
        );

        let subagent = p.claude_projects_dir.join("D--code-hearth").join("39ed8f4d").join("subagents").join("a.jsonl");
        let image = p.agy_brain_dir.join("b5bd2028").join("shot.png");
        let hidden = p.agy_brain_dir.join(".tmp").join(".system_generated").join("logs").join("transcript.jsonl");
        let elsewhere = PathBuf::from(r"D:\code\hearth\x.jsonl");
        for other in [subagent, image, hidden, elsewhere] {
            assert_eq!(classify(&p, &other), None, "{}", other.display());
        }
    }

    fn user_line(id: &str, at: &str, text: &str) -> String {
        format!(r#"{{"type":"user","sessionId":"{id}","timestamp":"{at}","message":{{"role":"user","content":"{text}"}}}}"#)
    }

    #[test]
    fn a_changed_transcript_is_read_again_and_the_others_are_kept() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let p = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let project = p.claude_projects_dir.join("D--code-x");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&p.agy_brain_dir).unwrap();
        let (a, b) = (project.join("ref-a.jsonl"), project.join("ref-b.jsonl"));
        std::fs::write(&a, user_line("ref-a", "2026-12-13T10:00:00Z", "first") + "\n").unwrap();
        std::fs::write(&b, user_line("ref-b", "2026-12-13T10:00:00Z", "other") + "\n").unwrap();

        let now = Utc::now();
        let (before, repos) = crate::snapshot::walk_all(&p, None, now);
        let find = |snap: &WorkspaceSnapshot, id: &str| snap.all_sessions.iter().find(|s| s.id == id).cloned().unwrap();
        let (a0, b0) = (find(&before, "ref-a"), find(&before, "ref-b"));

        let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
        writeln!(f, "{}", user_line("ref-a", "2026-12-13T10:05:00Z", "second")).unwrap();
        drop(f);

        let after = refresh_files(&p, None, &repos, &before, &[a.clone(), project.join("notes.txt")], now);
        assert_eq!(after.all_sessions.len(), 2);
        assert_ne!(find(&after, "ref-a").updated_at, a0.updated_at, "the changed transcript was read again");
        assert_eq!(find(&after, "ref-b").updated_at, b0.updated_at, "the other one kept its record");
    }

    /// Seen on 25 December 2026: a run in Hearth's own folder stood under Hyperpane, a word of its first message, for good.
    #[test]
    fn a_guessed_project_gives_way_to_the_folder_agy_notes() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let p = HearthPaths {
            agy_brain_dir: tmp.path().join("agy").join("brain"),
            claude_projects_dir: tmp.path().join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        let repos: Vec<KnownRepo> = ["tideline", "harbour"]
            .map(|n| KnownRepo { name: n.into(), path: tmp.path().join("code").join(n), remote: None })
            .into();
        let logs = p.agy_brain_dir.join("conv-guess").join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript.jsonl");
        // Nothing to read yet: a transcript read once is not read again until it changes.
        let before = crate::snapshot::walk_all(&p, None, Utc::now()).0;
        let line = |kind: &str, n: u32| {
            format!(r#"{{"index":{n},"type":"{kind}","status":"DONE","createdAt":"2026-12-25T09:00:0{n}Z","content":"It is built on Tideline"}}"#)
        };
        std::fs::write(&transcript, line("USER_INPUT", 0) + "\n").unwrap();
        let now = Utc::now();
        let read = |before: &WorkspaceSnapshot| refresh_files(&p, None, &repos, before, std::slice::from_ref(&transcript), now);
        let first = read(&before);
        assert_eq!(first.all_sessions[0].repo, "tideline", "all there is to go by");

        let folder = repos[1].path.join("inner");
        let noted = serde_json::json!({"conversationId": "conv-guess", "workspace": folder});
        std::fs::write(tmp.path().join("agy").join("history.jsonl"), format!("{noted}\n")).unwrap();
        writeln!(std::fs::OpenOptions::new().append(true).open(&transcript).unwrap(), "{}", line("GENERIC", 1)).unwrap();
        let then = read(&first);
        assert_eq!((then.all_sessions[0].repo.as_str(), then.all_sessions[0].cwd.as_ref()), ("harbour", Some(&folder)));
    }

    #[test]
    fn a_changed_opencode_store_is_noticed_and_its_sessions_reach_the_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let p = HearthPaths {
            agy_brain_dir: tmp.path().join("brain"),
            claude_projects_dir: tmp.path().join("home").join(".claude").join("projects"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        std::fs::create_dir_all(&p.claude_projects_dir).unwrap();
        let db = p.opencode_db_path();
        let t0 = Instant::now();
        let mut watch = OpenCodeWatch::new(&p);
        assert_eq!(watch.poll(t0), None, "no store yet");

        let now = Utc::now();
        let (before, repos) = crate::snapshot::walk_all(&p, None, now);
        assert!(before.all_sessions.iter().all(|s| s.provider != Provider::OpenCode));

        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        crate::opencode_store::fixture::write(&db, &tmp.path().join("proj"), false);
        assert_eq!(watch.poll(t0 + Duration::from_millis(500)), None, "not due yet");
        let seen = watch.poll(t0 + OPENCODE_POLL).expect("the new store is noticed");
        assert!(is_opencode_store(&p, &seen));
        assert_eq!(watch.poll(t0 + OPENCODE_POLL * 2), None, "unchanged since");
        assert!(is_opencode_store(&p, &db.with_file_name("opencode.db-wal")));
        assert!(!is_opencode_store(&p, &db.with_file_name("other.db")));

        let after = refresh_files(&p, None, &repos, &before, &[seen], now);
        let ids: Vec<&str> =
            after.all_sessions.iter().filter(|s| s.provider == Provider::OpenCode).map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(ids.contains(&"ses_a") && ids.contains(&"ses_b"));
    }
}
