//! Refreshing a snapshot from the files a change notification named, without walking the transcript folders:
//! Parrots master counts reading only those files as light beside a held build lock, and a full walk as heavy.
//! A path is matched to the session it belongs to and only that transcript is parsed again (the parsers' own
//! `(len, mtime)` cache makes an unchanged one a single file check).

use crate::agy::parse_agy_transcript_with_workspace;
use crate::claude::parse_claude_jsonl;
use crate::db::HearthDb;
use crate::model::{Provider, SessionRecord, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::repo::KnownRepo;
use crate::gallery::GallerySource;
use crate::snapshot::assemble;
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};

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
        if let Ok(rest) = path.strip_prefix(&paths.agy_brain_dir) {
            let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            if parts.len() == 4 && parts[1] == ".system_generated" && parts[2] == "logs" && parts[3] == "transcript.jsonl" {
                let id = parts[0].clone();
                if id.starts_with('.') {
                    return None;
                }
                let conv_dir = paths.agy_brain_dir.join(&id);
                return Some(Transcript::Agy { id, conv_dir, path: path.to_path_buf() });
            }
        }
    }
    None
}

/// Parses one transcript again. The session's last known working folder stands in for the hints a full walk
/// computes (Claude's encoded project folder, agy's history file), so no other file is read.
fn reparse(t: &Transcript, previous: Option<&SessionRecord>, repos: &[KnownRepo], now: DateTime<Utc>) -> Option<SessionRecord> {
    let hint = previous.and_then(|p| p.cwd.as_deref());
    match t {
        Transcript::Claude { id, path } => parse_claude_jsonl(id, path, hint, repos, now),
        Transcript::Agy { id, conv_dir, path } => parse_agy_transcript_with_workspace(id, conv_dir, path, hint, repos, now),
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
}
