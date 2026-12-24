//! What each answer changed in the project's files, kept so that its card is still under it after Hearth is opened again.
//! The files' contents are in folders of Hearth's own, one a month (see `hearth_core::git::snapshot`).

use chrono::{DateTime, Months, Utc};
use hearth_core::git::FileChange;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FILE: &str = "turns.json";
const FOLDER: &str = "turns";
/// The newest are kept.
const KEPT: usize = 300;
/// How many files of an answer are kept by name; the rest are only counted.
const FILES_KEPT: usize = 100;

/// The two states of the files, and the folder that has their contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTrees {
    pub store: PathBuf,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub session: String,
    pub ended_at: DateTime<Utc>,
    pub checkout: PathBuf,
    pub trees: TurnTrees,
    pub files: Vec<FileChange>,
    /// How many files, and lines added and removed, in all.
    pub total: (usize, u32, u32),
    /// Another session worked in the same folder meanwhile: some of it may be its work.
    pub shared: bool,
    /// The branch its work can be brought into.
    pub into: Option<String>,
    pub brought_in: bool,
}

impl Turn {
    pub fn new(session: String, checkout: PathBuf, trees: TurnTrees, mut files: Vec<FileChange>, shared: bool, into: Option<String>) -> Self {
        let sum = |of: fn(&FileChange) -> Option<u32>| files.iter().filter_map(of).sum();
        let total = (files.len(), sum(|f| f.added), sum(|f| f.removed));
        files.truncate(FILES_KEPT);
        Turn { session, ended_at: Utc::now(), checkout, trees, files, total, shared, into, brought_in: false }
    }
}

#[derive(Default)]
pub struct TurnLog {
    list: Vec<Turn>,
    state_dir: Option<PathBuf>,
}

fn month(at: DateTime<Utc>) -> String {
    at.format("%Y-%m").to_string()
}

impl TurnLog {
    /// Reads what was kept, and removes the contents of months before the last one.
    pub fn load(state_dir: &Path) -> Self {
        let text = std::fs::read_to_string(state_dir.join(FILE)).unwrap_or_default();
        let all: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        let now = Utc::now();
        let keep = [Some(now), now.checked_sub_months(Months::new(1))].map(|m| m.map(month).unwrap_or_default());
        let is_kept = |folder: &Path| folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| keep.iter().any(|k| k == n));
        let list = all.iter().filter_map(read).filter(|t| is_kept(&t.trees.store)).collect();
        let old: Vec<PathBuf> = std::fs::read_dir(state_dir.join(FOLDER)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !is_kept(p)).collect();
        if !old.is_empty() {
            std::thread::spawn(move || old.iter().for_each(|p| drop(std::fs::remove_dir_all(p))));
        }
        TurnLog { list, state_dir: Some(state_dir.to_path_buf()) }
    }

    /// Where the contents of a turn that begins now go.
    pub fn store(&self) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|d| d.join(FOLDER).join(month(Utc::now())))
    }

    /// A session's, oldest first.
    pub fn of<'a>(&'a self, session: &'a str) -> impl Iterator<Item = &'a Turn> {
        self.list.iter().filter(move |t| t.session == session)
    }

    pub fn keep(&mut self, turn: Turn) -> Result<(), String> {
        self.list.push(turn);
        self.list.drain(..self.list.len().saturating_sub(KEPT));
        self.save()
    }

    /// The work of `session` so far is in its main branch.
    pub fn brought_in(&mut self, session: &str) -> Result<(), String> {
        self.list.iter_mut().filter(|t| t.session == session).for_each(|t| t.brought_in = true);
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(dir) = &self.state_dir else { return Ok(()) };
        let file = dir.join(FILE);
        let all: Vec<Value> = self.list.iter().map(write).collect();
        let new = file.with_extension("json.new");
        let written = std::fs::write(&new, Value::from(all).to_string()).and_then(|()| std::fs::rename(&new, file));
        written.map_err(|e| format!("The list of changed files is not saved: {e}"))
    }
}

fn write(t: &Turn) -> Value {
    let files: Vec<Value> = t.files.iter().map(|f| json!([f.path, f.added, f.removed])).collect();
    json!({
        "session": t.session, "ended_at": t.ended_at.to_rfc3339(), "checkout": t.checkout, "store": t.trees.store,
        "before": t.trees.before, "after": t.trees.after, "files": files, "total": [t.total.0, t.total.1, t.total.2],
        "shared": t.shared, "into": t.into, "brought_in": t.brought_in,
    })
}

fn read(v: &Value) -> Option<Turn> {
    let text = |k: &str| v[k].as_str().map(str::to_string);
    let lines = |v: &Value| v.as_u64().map(|n| n as u32);
    let file = |f: &Value| Some(FileChange { path: f[0].as_str()?.into(), added: lines(&f[1]), removed: lines(&f[2]) });
    Some(Turn {
        session: text("session")?,
        ended_at: DateTime::parse_from_rfc3339(v["ended_at"].as_str()?).ok()?.with_timezone(&Utc),
        checkout: text("checkout")?.into(),
        trees: TurnTrees { store: text("store")?.into(), before: text("before")?, after: text("after")? },
        files: v["files"].as_array()?.iter().filter_map(file).collect(),
        total: (v["total"][0].as_u64()? as usize, lines(&v["total"][1])?, lines(&v["total"][2])?),
        shared: v["shared"] == true,
        into: text("into"),
        brought_in: v["brought_in"] == true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, removed after it.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cards_are_there_after_hearth_is_opened_again_and_old_contents_go() {
        let folder = Folder(std::env::temp_dir().join(format!("hearth-turn-log-{}", std::process::id())));
        let dir = folder.0.as_path();
        std::fs::create_dir_all(dir).unwrap();
        let mut log = TurnLog::load(dir);
        let store = log.store().unwrap();
        let old = dir.join(FOLDER).join("2020-01");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        let files = vec![FileChange { path: "src/é.rs".into(), added: Some(3), removed: Some(1) }, FileChange { path: "a.png".into(), added: None, removed: None }];
        let turn = |store: &Path| Turn::new("s1".into(), "D:/x".into(), TurnTrees { store: store.into(), before: "a".into(), after: "b".into() }, files.clone(), false, Some("main".into()));
        log.keep(turn(&old)).unwrap();
        log.keep(turn(&store)).unwrap();
        assert_eq!(log.of("s1").last().unwrap().total, (2, 3, 1));
        log.brought_in("s1").unwrap();

        let again = TurnLog::load(dir);
        assert_eq!(again.of("s1").cloned().collect::<Vec<_>>(), [log.of("s1").last().unwrap().clone()], "the old one's contents are gone, so is its card");
        assert!(again.of("s1").all(|t| t.brought_in) && again.of("s2").next().is_none());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while old.exists() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!old.exists() && store.exists());
    }
}
