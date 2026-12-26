//! Refreshing a snapshot from the files a change notification named, without walking the transcript folders:
//! Parrots master counts reading only those files as light beside a held build lock, and a full walk as heavy.
//! A path is matched to the session it belongs to and only that transcript is parsed again (the parsers' own
//! `(len, mtime)` cache makes an unchanged one a single file check). OpenCode keeps its sessions in one SQLite
//! store instead of transcripts: [`OpenCodeWatch`] notices when that store's files change, and a refresh naming the
//! store reads its sessions again (one bounded read-only query pass, see [`crate::opencode_store`]).

use crate::agy::{parse_agy_transcript_with_workspace, AgyNotes};
use crate::claude::{is_uuid_like, read_transcript, MAX_HELPERS};
use crate::db::HearthDb;
use crate::model::{Provider, SessionRecord, WorkspaceSnapshot};
use crate::paths::HearthPaths;
use crate::repo::KnownRepo;
use crate::gallery::GallerySource;
use crate::snapshot::assemble;
use crate::opencode_store::{scan_opencode_sessions, store_stamp, StoreStamp};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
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

/// Antigravity's notes are looked at (a few file stats) at most this often.
const AGY_NOTES_POLL: Duration = Duration::from_secs(2);

/// Notices what Antigravity notes about its conversations (title, folder): it often does after their last line, when no
/// transcript changes any more.
pub struct AgyNotesWatch {
    brains: Vec<(PathBuf, Option<AgyNotes>)>,
    last: Option<Instant>,
}

impl AgyNotesWatch {
    /// Has seen nothing yet, so what is noted already counts as new at the first look.
    pub fn new(paths: &HearthPaths) -> Self {
        AgyNotesWatch { brains: paths.agy_brain_dirs().into_iter().map(|b| (b, None)).collect(), last: None }
    }

    /// The notes that say something new since the last look (when one is due), for the planner.
    pub fn poll(&mut self, now: Instant) -> Vec<PathBuf> {
        if self.last.is_some_and(|t| now.duration_since(t) < AGY_NOTES_POLL) {
            return Vec::new();
        }
        self.last = Some(now);
        let mut new = Vec::new();
        for (brain, seen) in &mut self.brains {
            let notes = AgyNotes::read(brain);
            if seen.as_ref().is_none_or(|s| !s.same_as(&notes)) {
                new.push(agy_notes_path(brain));
                *seen = Some(notes);
            }
        }
        new
    }
}

/// The file that stands for all of agy's notes beside `brain`.
fn agy_notes_path(brain: &Path) -> PathBuf {
    brain.with_file_name("conversation_summaries.db")
}

/// Gives the stored Antigravity sessions the title, project and folder agy noted, also those too old for a walk to look
/// at. Reads no transcript, and writes only the rows that change; returns how many.
pub(crate) fn settle_stored_agy(paths: &HearthPaths, db: &mut HearthDb, repos: &[KnownRepo]) -> Result<usize, rusqlite::Error> {
    let notes: Vec<AgyNotes> = paths.agy_brain_dirs().iter().map(|b| AgyNotes::read(b)).collect();
    let tx = db.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut fixes = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, title, repo_name, cwd FROM sessions WHERE provider = ?1")?;
        let mut rows = stmt.query([Provider::Google.db_text()])?;
        while let Some(row) = rows.next()? {
            let (id, title, repo): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let cwd = row.get::<_, Option<String>>(3)?.map(PathBuf::from);
            if let Some(fix) = notes.iter().find_map(|n| n.settle(&id, &title, &repo, cwd.as_deref(), repos)) {
                fixes.push((id, fix));
            }
        }
    }
    for (id, (title, repo, cwd)) in &fixes {
        let cwd = cwd.as_ref().map(|c| c.to_string_lossy());
        tx.execute("UPDATE sessions SET title = ?2, repo_name = ?3, cwd = ?4 WHERE id = ?1", rusqlite::params![id, title, repo, cwd])?;
    }
    tx.commit()?;
    Ok(fixes.len())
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
    /// `<projects>/<encoded project>/<parent session id>/subagents/agent-<id>.jsonl`
    Helper { id: String, parent: String, path: PathBuf },
    /// `<brain>/<conversation id>/.system_generated/logs/transcript.jsonl`
    Agy { id: String, conv_dir: PathBuf, path: PathBuf },
}

/// Which session's transcript `path` is, if any. Anything else (images, history files) is left to
/// the next full walk.
pub fn classify(paths: &HearthPaths, path: &Path) -> Option<Transcript> {
    let is_jsonl = path.extension().and_then(|e| e.to_str()) == Some("jsonl");
    if is_jsonl {
        if let Ok(rest) = path.strip_prefix(&paths.claude_projects_dir) {
            let parts: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy()).collect();
            let id = path.file_stem()?.to_str()?.to_string();
            if parts.len() == 2 {
                return Some(Transcript::Claude { id, path: path.to_path_buf() });
            }
            if parts.len() == 4 && is_uuid_like(&parts[1]) && parts[2] == "subagents" && id.starts_with("agent-") {
                return Some(Transcript::Helper { id, parent: parts[1].to_string(), path: path.to_path_buf() });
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
fn reparse(
    t: &Transcript,
    previous: Option<&SessionRecord>,
    notes: &mut NotesByBrain,
    repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Option<SessionRecord> {
    let cwd = previous.and_then(|p| p.cwd.as_deref());
    match t {
        Transcript::Claude { id, path } => read_transcript(id, path, None, None, cwd, repos, now),
        Transcript::Helper { id, parent, path } => read_transcript(id, path, Some(parent), None, cwd, repos, now),
        Transcript::Agy { id, conv_dir, path } => {
            let notes = notes_of(notes, conv_dir.parent()?);
            let mut rec = parse_agy_transcript_with_workspace(id, conv_dir, path, notes.folder(id), repos, now)?;
            notes.lay_over(&mut rec, repos);
            Some(rec)
        }
    }
}

/// agy's notes as one refresh sees them, read once for each folder of conversations.
type NotesByBrain = HashMap<PathBuf, AgyNotes>;

fn notes_of<'a>(notes: &'a mut NotesByBrain, brain: &Path) -> &'a AgyNotes {
    notes.entry(brain.to_path_buf()).or_insert_with(|| AgyNotes::read(brain))
}

/// Whether `rec` is what an older copy of `kept`'s transcript says: a session that moved to another folder leaves one
/// behind under the same id. Once the newer one is deleted, the other is all there is.
fn is_older_copy(rec: &SessionRecord, kept: &SessionRecord) -> bool {
    rec.source_path != kept.source_path
        && rec.updated_at < kept.updated_at
        && kept.source_path.as_ref().is_some_and(|p| p.is_file())
}

/// Keeps the newest helpers and those at work, as many as a full walk lists: the others stay in hearth.db.
fn keep_newest_helpers(sessions: &mut Vec<SessionRecord>) {
    fn is_helper(s: &SessionRecord) -> bool {
        s.is_subagent && s.provider == Provider::Anthropic
    }
    let mut times: Vec<_> = sessions.iter().filter(|s| is_helper(s)).map(|s| s.updated_at).collect();
    if times.len() > MAX_HELPERS {
        times.sort_by(|a, b| b.cmp(a));
        let oldest = times[MAX_HELPERS - 1];
        sessions.retain(|s| !is_helper(s) || s.updated_at >= oldest || s.status.is_active());
    }
}

/// The previous snapshot with the sessions behind `changed` parsed again and everything derived from them
/// (repo groups, gallery of those sessions, quota from Claude's usage, the rows written to hearth.db) brought up to
/// date. Sessions whose file vanished keep their last record until the next full walk.
pub fn refresh_files(
    paths: &HearthPaths,
    mut db: Option<&mut HearthDb>,
    repos: &[KnownRepo],
    previous: &WorkspaceSnapshot,
    changed: &[PathBuf],
    now: DateTime<Utc>,
) -> WorkspaceSnapshot {
    let mut sessions = previous.all_sessions.clone();
    let mut touched: Vec<String> = Vec::new();
    let mut notes = NotesByBrain::new();
    for t in changed.iter().filter_map(|p| classify(paths, p)) {
        let (id, provider) = match &t {
            Transcript::Claude { id, .. } | Transcript::Helper { id, .. } => (id.clone(), Provider::Anthropic),
            Transcript::Agy { id, .. } => (id.clone(), Provider::Google),
        };
        let at = sessions.iter().position(|s| s.id == id && s.provider == provider);
        let Some(rec) = reparse(&t, at.map(|i| &sessions[i]), &mut notes, repos, now) else { continue };
        match at {
            Some(i) if is_older_copy(&rec, &sessions[i]) => continue,
            Some(i) => sessions[i] = rec,
            None => sessions.push(rec),
        }
        touched.push(id);
        if matches!(t, Transcript::Helper { .. }) {
            keep_newest_helpers(&mut sessions);
        }
    }
    for brain in paths.agy_brain_dirs().iter().filter(|b| changed.contains(&agy_notes_path(b))) {
        let notes = notes_of(&mut notes, brain);
        for s in sessions.iter_mut().filter(|s| s.provider == Provider::Google) {
            if notes.lay_over(s, repos) {
                touched.push(s.id.clone());
            }
        }
        if let Some(db) = db.as_deref_mut() {
            let _ = settle_stored_agy(paths, db, repos);
        }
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

        let parent = "39ed8f4d-6f11-4417-bf89-b6d959225055";
        let helper = p.claude_projects_dir.join("D--code-hearth").join(parent).join("subagents").join("agent-a1.jsonl");
        assert_eq!(classify(&p, &helper), Some(Transcript::Helper { id: "agent-a1".into(), parent: parent.into(), path: helper.clone() }));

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

    fn paths_in(root: &Path) -> HearthPaths {
        let p = HearthPaths {
            agy_brain_dir: root.join("agy").join("brain"),
            claude_projects_dir: root.join("projects"),
            hearth_state_dir: root.join("state"),
            code_roots: Vec::new(),
        };
        std::fs::create_dir_all(&p.agy_brain_dir).unwrap();
        std::fs::create_dir_all(&p.claude_projects_dir).unwrap();
        p
    }

    /// Seen on 26 December 2026: 167 stored runs had no project, though Antigravity had a folder for each, and most of
    /// those it had named kept the first words of their prompt.
    #[test]
    fn the_title_and_folder_antigravity_notes_after_the_last_line_reach_the_listed_and_the_stored_sessions() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let p = paths_in(tmp.path());
        let harbour = tmp.path().join("code").join("harbour");
        let inner = harbour.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let repos = [KnownRepo { name: "harbour".into(), path: harbour, remote: None }];
        let transcript = |id: &str| p.agy_brain_dir.join(id).join(".system_generated").join("logs").join("transcript.jsonl");
        let line = |n: u32, kind: &str| {
            format!(r#"{{"index":{n},"type":"{kind}","status":"DONE","createdAt":"2026-12-25T09:00:0{n}Z","content":"Do as the note says"}}"#) + "\n"
        };
        for id in ["conv-listed", "conv-stored"] {
            std::fs::create_dir_all(transcript(id).parent().unwrap()).unwrap();
            std::fs::write(transcript(id), line(0, "USER_INPUT")).unwrap();
        }
        let now = Utc::now();
        let mut db = HearthDb::open(&p).unwrap();
        let mut before = crate::snapshot::walk_all(&p, Some(&mut db), now).0;
        assert!(before.all_sessions.iter().all(|s| s.repo == "(unassigned)" && s.title == "Do as the note says"));
        before.all_sessions.retain(|s| s.id == "conv-listed");

        let mut watch = AgyNotesWatch::new(&p);
        let t0 = Instant::now();
        watch.poll(t0);
        // The worktree of the second one's run is gone; the folder it stood in is named after the project's checkout.
        let gone = tmp.path().join("worktrees").join("harbour-lead").join("agy-fix-1");
        let notes = rusqlite::Connection::open(tmp.path().join("agy").join("conversation_summaries.db")).unwrap();
        notes
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '',
                   agent_name text NOT NULL DEFAULT '', parent_conversation_id text NOT NULL DEFAULT '',
                   last_modified_time datetime NOT NULL, workspace_uris text NOT NULL DEFAULT '');",
            )
            .unwrap();
        for (id, title, folder) in [("conv-listed", "Mend the lights", &inner), ("conv-stored", "Paint the pier", &gone)] {
            let uri = format!("file:///{}", folder.to_string_lossy().replace('\\', "/").replace(':', "%3A"));
            let row = [id.to_string(), title.to_string(), serde_json::json!([uri]).to_string()];
            notes.execute("INSERT INTO conversation_summaries VALUES (?1, ?2, '', '', '2026-12-26', ?3)", row).unwrap();
        }
        drop(notes);
        let seen = watch.poll(t0 + AGY_NOTES_POLL);
        assert_eq!(seen, [tmp.path().join("agy").join("conversation_summaries.db")]);
        assert!(watch.poll(t0 + AGY_NOTES_POLL * 2).is_empty(), "nothing new since");

        let after = refresh_files(&p, Some(&mut db), &repos, &before, &seen, now);
        let listed = &after.all_sessions[0];
        assert_eq!((listed.title.as_str(), listed.repo.as_str(), listed.cwd.as_ref()), ("Mend the lights", "harbour", Some(&inner)));
        let stored = db.load_fast_snapshot(&p).unwrap().unwrap();
        let old = stored.all_sessions.iter().find(|s| s.id == "conv-stored").unwrap();
        assert_eq!((old.title.as_str(), old.repo.as_str()), ("Paint the pier", "harbour"));
        assert_eq!(settle_stored_agy(&p, &mut db, &repos).unwrap(), 0, "a second pass has nothing left to write");

        // The next line does not bring the first words of the prompt back.
        let live = transcript("conv-listed");
        std::fs::OpenOptions::new().append(true).open(&live).unwrap().write_all(line(1, "GENERIC").as_bytes()).unwrap();
        let then = refresh_files(&p, Some(&mut db), &repos, &after, &[live], now);
        assert_eq!((then.all_sessions[0].title.as_str(), then.all_sessions[0].repo.as_str()), ("Mend the lights", "harbour"));
    }

    #[test]
    fn a_helper_that_starts_appears_under_its_session_without_a_walk() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths_in(tmp.path());
        let parent = "39ed8f4d-6f11-4417-bf89-b6d959225055";
        let project = p.claude_projects_dir.join("D--code-x");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{parent}.jsonl")), user_line(parent, "2026-12-26T10:00:00Z", "Go") + "\n").unwrap();
        let now = Utc::now();
        let (before, repos) = crate::snapshot::walk_all(&p, None, now);
        assert_eq!(before.all_sessions.len(), 1);

        let helpers = project.join(parent).join("subagents");
        std::fs::create_dir_all(&helpers).unwrap();
        let path = helpers.join("agent-a1.jsonl");
        std::fs::write(&path, user_line(parent, "2026-12-26T10:01:00Z", "You look at the pumps") + "\n").unwrap();
        std::fs::write(helpers.join("agent-a1.meta.json"), r#"{"description":"Look at the pumps"}"#).unwrap();
        let after = refresh_files(&p, None, &repos, &before, std::slice::from_ref(&path), now);
        let helper = after.all_sessions.iter().find(|s| s.id == "agent-a1").expect("listed");
        assert_eq!((helper.parent_session_id.as_deref(), helper.title.as_str()), (Some(parent), "Look at the pumps"));
        assert!(helper.is_subagent);
        assert_eq!(after.all_sessions.len(), 2, "its session is still there");
    }

    /// Seen on 26 December 2026: two sessions continued in another worktree showed what they said on the 21st.
    #[test]
    fn the_older_of_two_transcripts_never_replaces_the_newer() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths_in(tmp.path());
        let id = "4bef60c1-ff97-5158-ad16-d101579d3c79";
        let file = |folder: &str, day: u32, said: &str| {
            let dir = p.claude_projects_dir.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("{id}.jsonl"));
            std::fs::write(&path, user_line(id, &format!("2026-12-{day}T10:00:00Z"), said) + "\n").unwrap();
            path
        };
        let newer = file("D--code-a", 26, "the newer");
        let older = file("D--code-b", 21, "the older");
        // Something touched the old copy last.
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().write(true).open(&older).unwrap().set_modified(later).unwrap();
        let is_newer = |snap: &WorkspaceSnapshot| {
            let all: Vec<_> = snap.all_sessions.iter().map(|s| (s.last_message.as_str(), s.source_path.as_ref())).collect();
            assert_eq!(all, [("the newer", Some(&newer))]);
        };

        let now = Utc::now();
        let mut db = HearthDb::open(&p).unwrap();
        let (walked, repos) = crate::snapshot::walk_all(&p, Some(&mut db), now);
        is_newer(&walked);
        is_newer(&refresh_files(&p, Some(&mut db), &repos, &walked, std::slice::from_ref(&older), now));

        // A program that knows only the old copy does not write it over the stored one either.
        let mut empty = walked.clone();
        empty.all_sessions.clear();
        let only_old = refresh_files(&p, Some(&mut db), &repos, &empty, std::slice::from_ref(&older), now);
        assert_eq!(only_old.all_sessions[0].last_message, "the older");
        is_newer(&db.load_fast_snapshot(&p).unwrap().unwrap());

        // Once the newer one is deleted, the old copy is all there is.
        std::fs::remove_file(&newer).unwrap();
        let left = refresh_files(&p, None, &repos, &walked, &[older], now);
        assert_eq!(left.all_sessions[0].last_message, "the older");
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
