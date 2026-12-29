//! The diff panel's state as plain data: whose checkout it shows, the per-turn filter, the chosen file and its
//! patch. Every action returns the git job it needs, if any, so the panel's rules are tested without a window or git.

use crate::diff_jobs::{Answer, Job, Loaded, Problem, Request, Scope};
use crate::patch_lines::PatchView;
use crate::turn_log::TurnTrees;
use chrono::{DateTime, Utc};
use hearth_core::git::{Commit, FileChange, SessionChanges};
use std::path::{Path, PathBuf};

const ALL_LABEL: &str = "All changes";
const READING_FULL: &str = "Reading the full session\u{2026}";
/// What stands in place of a patch that is not shown.
pub const HIDDEN: &str = "Hidden because this file may hold secrets.";
/// Enough of a sha to tell commits apart, for a commit with no subject.
const SHORT_SHA: usize = 7;

/// The session whose changes are shown, and the checkout git reads them from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffTarget {
    pub session_id: String,
    pub checkout: PathBuf,
    /// When the session began, where known.
    pub begun: Option<DateTime<Utc>>,
}

/// A per-turn filter: everything the session changed, or what one of its commits did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitFilter {
    All,
    /// What one answer changed.
    Turn(TurnTrees),
    Commit(Commit),
}

impl CommitFilter {
    pub fn label(&self) -> String {
        match self {
            CommitFilter::All => ALL_LABEL.to_string(),
            CommitFilter::Turn(_) => "This answer".to_string(),
            CommitFilter::Commit(c) if c.subject.trim().is_empty() => c.sha.chars().take(SHORT_SHA).collect(),
            CommitFilter::Commit(c) => c.subject.clone(),
        }
    }

    fn scope(&self, fork_point: &str) -> Scope {
        match self {
            CommitFilter::All => Scope::Since(fork_point.to_string()),
            CommitFilter::Turn(t) => Scope::Turn(t.clone()),
            CommitFilter::Commit(c) => Scope::Commit(c.sha.clone()),
        }
    }
}

/// The filters on offer: All, then each commit, newest first as git lists them.
pub fn filter_choices(commits: &[Commit]) -> Vec<CommitFilter> {
    std::iter::once(CommitFilter::All).chain(commits.iter().cloned().map(CommitFilter::Commit)).collect()
}

/// A file's line counts as the list shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    Lines { added: u32, removed: u32 },
    /// git counts no lines in a binary file.
    Binary,
}

impl Counts {
    pub fn of(file: &FileChange) -> Counts {
        match (file.added, file.removed) {
            (Some(added), Some(removed)) => Counts::Lines { added, removed },
            _ => Counts::Binary,
        }
    }
}

/// What git said about the checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    Loading,
    Problem(Problem),
    Ready(Loaded),
}

/// The files under the chosen filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Files {
    Loading,
    Ready(Vec<FileChange>),
    Failed(String),
}

/// The chosen file's patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    /// No file is chosen (there are none).
    None,
    Loading,
    Ready(PatchView),
    Failed(String),
    /// The file the panel was opened for, by name, has no changes.
    Unchanged(String),
    /// The file may hold secrets.
    Hidden,
}

pub struct DiffView {
    /// `Some` while the panel is open.
    target: Option<DiffTarget>,
    listing: Listing,
    filters: Vec<CommitFilter>,
    filter: usize,
    files: Files,
    file: Option<usize>,
    patch: Patch,
    /// What a refresh chooses again once its answers come: the commit filter's sha and the file's path.
    keep_commit: Option<String>,
    keep_file: Option<PathBuf>,
    /// The file the panel was opened for, as a full path, until the files are known.
    wanted: Option<PathBuf>,
    /// The answer the panel was opened for, and whether it is the one shown.
    turn: Option<TurnTrees>,
    on_turn: bool,
    /// The changes are being read again while shown: what is on screen stays until there is something newer.
    again: bool,
    /// All of the session was asked for, not only its last day.
    full_session: bool,
    /// The last request's number, and the one whose answer is awaited.
    seq: u64,
    waiting: Option<u64>,
}

impl Default for DiffView {
    fn default() -> Self {
        DiffView {
            target: None,
            listing: Listing::Loading,
            filters: vec![CommitFilter::All],
            filter: 0,
            files: Files::Loading,
            file: None,
            patch: Patch::None,
            keep_commit: None,
            keep_file: None,
            wanted: None,
            turn: None,
            on_turn: false,
            again: false,
            full_session: false,
            seq: 0,
            waiting: None,
        }
    }
}

impl DiffView {
    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    #[cfg(test)]
    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    pub fn filters(&self) -> &[CommitFilter] {
        &self.filters
    }

    pub fn filter(&self) -> usize {
        self.filter
    }

    pub fn files(&self) -> &Files {
        &self.files
    }

    pub fn file(&self) -> Option<usize> {
        self.file
    }

    pub fn patch(&self) -> &Patch {
        &self.patch
    }

    /// Whether a git job's answer is awaited.
    #[cfg(test)]
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Opens on `target` and reads its changes afresh.
    pub fn open(&mut self, mut target: DiffTarget) -> Request {
        target.checkout = hearth_core::git::top_of(&target.checkout);
        // Asked for once, all of a session stays shown until another one is.
        let full_session = self.full_session && self.session() == Some(target.session_id.as_str());
        // The sequence carries on, so an answer meant for an earlier opening is never taken.
        *self = DiffView { seq: self.seq, full_session, ..DiffView::default() };
        let (checkout, begun) = (target.checkout.clone(), target.begun);
        self.target = Some(target);
        self.request(Job::Changes { checkout, begun, full_session })
    }

    /// Opens on the file at `path` once the changes are read.
    pub fn show_file(&mut self, path: &Path) {
        self.wanted = Some(path.to_path_buf());
    }

    /// Opens on what one answer changed.
    pub fn show_turn(&mut self, turn: TurnTrees) {
        (self.turn, self.on_turn) = (Some(turn), true);
    }

    /// Closes the panel and forgets what it showed; answers still on their way are dropped.
    pub fn close(&mut self) {
        *self = DiffView { seq: self.seq, ..DiffView::default() };
    }

    /// A run of `session_id` ended. When the panel shows that session its changes are read again, keeping the chosen
    /// commit and file if they are still there.
    pub fn run_ended(&mut self, session_id: Option<&str>) -> Option<Request> {
        let shown = self.target.as_ref().is_some_and(|t| Some(t.session_id.as_str()) == session_id);
        if !shown {
            return None;
        }
        self.keep_commit = match self.filters.get(self.filter) {
            Some(CommitFilter::Commit(c)) => Some(c.sha.clone()),
            _ => None,
        };
        self.keep_file = self.chosen_path();
        self.again = matches!(self.files, Files::Ready(_)) && !matches!(self.patch, Patch::Loading);
        let (checkout, begun) = (self.checkout()?, self.target.as_ref()?.begun);
        Some(self.request(Job::Changes { checkout, begun, full_session: self.full_session }))
    }

    /// Whether only the session's last day is shown and all of it can be asked for.
    pub fn can_show_full(&self) -> bool {
        self.narrowed() && !self.full_session
    }

    /// Reads all of the session, not only its last day. The chosen commit and file stay chosen.
    pub fn show_full(&mut self) -> Option<Request> {
        if !self.can_show_full() {
            return None;
        }
        self.full_session = true;
        self.reload()
    }

    fn narrowed(&self) -> bool {
        matches!(&self.listing, Listing::Ready(loaded) if loaded.narrowed)
    }

    /// Reads the shown changes again: Hearth itself changed a file.
    pub fn reload(&mut self) -> Option<Request> {
        let shown = self.target.as_ref()?.session_id.clone();
        self.run_ended(Some(&shown))
    }

    /// Chooses filter `index` (0 is All); the same file stays chosen if the new filter has it.
    pub fn choose_filter(&mut self, index: usize) -> Option<Request> {
        if index == self.filter || index >= self.filters.len() || !matches!(self.listing, Listing::Ready(_)) {
            return None;
        }
        self.keep_file = self.chosen_path();
        self.filter = index;
        self.on_turn = matches!(self.filters[index], CommitFilter::Turn(_));
        self.load_filter()
    }

    /// Chooses file `index` of the list and asks for its patch.
    pub fn choose_file(&mut self, index: usize) -> Option<Request> {
        let Files::Ready(files) = &self.files else { return None };
        if self.file == Some(index) {
            return None;
        }
        let path = files.get(index)?.path.clone();
        self.file = Some(index);
        self.request_patch(path)
    }

    /// Shows every line of a cut patch. True when that changed what is shown.
    pub fn show_all(&mut self) -> bool {
        match &mut self.patch {
            Patch::Ready(view) => view.show_all(),
            _ => false,
        }
    }

    /// Takes in the answer to request `seq`, and returns the job that follows from it (a file's patch once the files
    /// are known). An answer to anything but the latest request is dropped.
    pub fn take(&mut self, seq: u64, answer: Answer) -> Option<Request> {
        if self.waiting != Some(seq) || self.target.is_none() {
            return None;
        }
        self.waiting = None;
        // What an answer changed is known without a main branch too.
        let answer = match (answer, &self.turn) {
            (Answer::Changes(Err(Problem::NoBase)), Some(turn)) => Answer::Changes(Ok(Loaded {
                base: "the start of this answer".into(),
                changes: SessionChanges { fork_point: turn.before.clone(), files: Vec::new(), commits: Vec::new() },
                narrowed: false,
            })),
            (answer, _) => answer,
        };
        match answer {
            Answer::Changes(Err(problem)) => {
                self.listing = Listing::Problem(problem);
                self.filters = vec![CommitFilter::All];
                self.filter = 0;
                self.clear_files(Files::Ready(Vec::new()));
                None
            }
            Answer::Changes(Ok(loaded)) => {
                self.filters = filter_choices(&loaded.changes.commits);
                self.filters.splice(1..1, self.turn.clone().map(CommitFilter::Turn));
                let keep = self.keep_commit.take();
                // What one commit or one answer changed never changes again.
                let settled = self.again && (self.on_turn || keep.is_some());
                self.filter = keep
                    .and_then(|sha| {
                        self.filters.iter().position(|f| matches!(f, CommitFilter::Commit(c) if c.sha == sha))
                    })
                    .unwrap_or(usize::from(self.on_turn));
                self.listing = Listing::Ready(loaded);
                if settled && self.filter != 0 {
                    self.again = false;
                    return None;
                }
                let next = self.load_filter();
                if !matches!(&next, Some(Request { job: Job::Changes { .. }, .. })) {
                    self.again = false;
                }
                next
            }
            Answer::CommitFiles(Ok(files)) => self.files_arrived(files),
            Answer::CommitFiles(Err(e)) => {
                self.clear_files(Files::Failed(e));
                None
            }
            Answer::Patch(Ok(text)) => {
                let mut fresh = PatchView::new(&text);
                // "Show all" stays pressed for the same file.
                if matches!(&self.patch, Patch::Ready(old) if old.total() > crate::patch_lines::SHOWN_LINES && !old.is_cut()) {
                    fresh.show_all();
                }
                self.patch = Patch::Ready(fresh);
                None
            }
            Answer::Patch(Err(e)) => {
                self.patch = Patch::Failed(e);
                None
            }
            Answer::Hidden => {
                self.patch = Patch::Hidden;
                None
            }
        }
    }

    /// What the panel was opened on.
    pub fn target(&self) -> Option<&DiffTarget> {
        self.target.as_ref()
    }

    /// The session whose changes are shown.
    pub fn session(&self) -> Option<&str> {
        self.target.as_ref().map(|t| t.session_id.as_str())
    }

    /// How many files the session changed, once known.
    pub fn changed(&self) -> Option<usize> {
        match &self.listing {
            Listing::Ready(loaded) => Some(loaded.changes.files.len()),
            _ => None,
        }
    }

    /// The line under the panel's title: the checkout, and the base once known.
    pub fn subtitle(&self) -> String {
        let Some(target) = &self.target else { return String::new() };
        match &self.listing {
            Listing::Ready(_) if self.reading_full() => format!("{} \u{b7} {READING_FULL}", target.checkout.display()),
            Listing::Ready(loaded) if loaded.narrowed => format!("{} \u{b7} {}", target.checkout.display(), loaded.base),
            Listing::Ready(loaded) => format!("{} \u{b7} against {}", target.checkout.display(), loaded.base),
            _ => target.checkout.display().to_string(),
        }
    }

    /// The same beside the conversation, which already names the checkout: only the base.
    pub fn compared(&self) -> String {
        match &self.listing {
            Listing::Ready(_) if self.reading_full() => READING_FULL.into(),
            Listing::Ready(loaded) if loaded.narrowed => format!("Changes in {}", loaded.base),
            Listing::Ready(loaded) => format!("Compared with {}", loaded.base),
            _ => String::new(),
        }
    }

    /// All of the session was asked for and its last day is still what is shown: that can take git a while.
    fn reading_full(&self) -> bool {
        self.narrowed() && self.full_session
    }

    /// What the panel says in place of its lists, if anything (loading, a problem, no changes).
    pub fn notice(&self) -> Option<String> {
        let target = self.target.as_ref()?;
        match &self.listing {
            Listing::Loading => Some("Reading the session's changes\u{2026}".into()),
            Listing::Problem(problem) => Some(problem.message(&target.checkout)),
            Listing::Ready(loaded) => match &self.files {
                Files::Loading => Some("Reading this turn's files\u{2026}".into()),
                Files::Failed(e) => Some(format!("git could not read this turn's files: {e}")),
                Files::Ready(files) if files.is_empty() && self.filter == 0 => {
                    Some(format!("No changes {} {}.", if loaded.narrowed { "in" } else { "since" }, loaded.base))
                }
                Files::Ready(files) if files.is_empty() => Some("This turn changed no files.".into()),
                Files::Ready(_) => None,
            },
        }
    }

    /// What the patch area says in place of lines, if anything.
    pub fn patch_notice(&self) -> Option<String> {
        match &self.patch {
            Patch::None => None,
            Patch::Loading => Some("Reading the patch\u{2026}".into()),
            Patch::Unchanged(name) => Some(format!("{name} has no changes. The files listed here do.")),
            Patch::Failed(e) => Some(format!("git could not read the patch: {e}")),
            Patch::Hidden => Some(HIDDEN.into()),
            Patch::Ready(view) if view.is_empty() => Some("git shows no changed lines in this file.".into()),
            Patch::Ready(view) if view.is_binary() => {
                Some("This file changed, but it has no lines of text to show (a picture, for example).".into())
            }
            Patch::Ready(_) => None,
        }
    }

    fn request(&mut self, job: Job) -> Request {
        if !matches!(job, Job::Changes { .. }) && self.reading_full() {
            self.full_session = false;
        }
        self.seq += 1;
        self.waiting = Some(self.seq);
        Request { seq: self.seq, job }
    }

    pub fn checkout(&self) -> Option<PathBuf> {
        self.target.as_ref().map(|t| t.checkout.clone())
    }

    pub fn chosen_path(&self) -> Option<PathBuf> {
        match &self.files {
            Files::Ready(files) => self.file.and_then(|i| files.get(i)).map(|f| f.path.clone()),
            _ => None,
        }
    }

    /// Shows the chosen filter's files: All's are already known, a commit's are asked of git.
    fn load_filter(&mut self) -> Option<Request> {
        match self.filters.get(self.filter).cloned()? {
            CommitFilter::All => {
                let files = match &self.listing {
                    Listing::Ready(loaded) => loaded.changes.files.clone(),
                    _ => Vec::new(),
                };
                self.files_arrived(files)
            }
            CommitFilter::Turn(turn) => {
                self.clear_files(Files::Loading);
                let checkout = self.checkout()?;
                Some(self.request(Job::TurnFiles { checkout, turn }))
            }
            CommitFilter::Commit(commit) => {
                self.clear_files(Files::Loading);
                let checkout = self.checkout()?;
                Some(self.request(Job::CommitFiles { checkout, sha: commit.sha }))
            }
        }
    }

    /// The filter's files are known: choose the kept file, else the first, and ask for its patch.
    fn files_arrived(&mut self, files: Vec<FileChange>) -> Option<Request> {
        if let Some(wanted) = self.wanted.take() {
            if files.is_empty() {
                if self.filter == 0 && self.can_show_full() {
                    self.wanted = Some(wanted);
                    self.full_session = true;
                    return self.reload();
                }
            } else {
                // git names files from the repository's root, which may be above the session's folder.
                let named = files.iter().filter(|f| wanted.ends_with(&f.path)).max_by_key(|f| f.path.components().count());
                let Some(named) = named.map(|f| f.path.clone()) else {
                    if self.filter == 0 && self.can_show_full() {
                        self.wanted = Some(wanted);
                        self.full_session = true;
                        return self.reload();
                    }
                    self.clear_files(Files::Ready(files));
                    let name = wanted.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    self.patch = Patch::Unchanged(name);
                    return None;
                };
                self.keep_file = Some(named);
            }
        }
        let keep = self.keep_file.take();
        let chosen = keep
            .and_then(|path| files.iter().position(|f| f.path == path))
            .or((!files.is_empty()).then_some(0));
        let path = chosen.map(|i| files[i].path.clone());
        let same = self.again && path.is_some() && path == self.chosen_path() && matches!(self.patch, Patch::Ready(_) | Patch::Hidden);
        self.files = Files::Ready(files);
        self.file = chosen;
        match path {
            Some(path) if same => self.ask_patch(path),
            Some(path) => self.request_patch(path),
            None => {
                self.patch = Patch::None;
                None
            }
        }
    }

    fn clear_files(&mut self, files: Files) {
        self.files = files;
        self.file = None;
        self.patch = Patch::None;
    }

    fn request_patch(&mut self, file: PathBuf) -> Option<Request> {
        self.patch = Patch::Loading;
        self.ask_patch(file)
    }

    /// Asks for `file`'s patch and leaves the one shown where it is until then.
    fn ask_patch(&mut self, file: PathBuf) -> Option<Request> {
        let scope = match &self.listing {
            Listing::Ready(loaded) => self.filters.get(self.filter)?.scope(&loaded.changes.fork_point),
            _ => return None,
        };
        let checkout = self.checkout()?;
        Some(self.request(Job::Patch { checkout, scope, file }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch_lines::SHOWN_LINES;
    use std::path::Path;

    #[test]
    fn reading_again_keeps_what_is_shown_until_there_is_something_newer() {
        let mut view = DiffView::default();
        let first = view.open(target("s"));
        let patch = view.take(first.seq, Answer::Changes(Ok(loaded()))).unwrap();
        assert!(matches!(view.patch(), Patch::Loading), "a file just opened has nothing to show yet");
        view.take(patch.seq, Answer::Patch(Ok("@@ -1 +1 @@\n+one".into())));
        let again = view.reload().unwrap();
        assert!(view.notice().is_none() && matches!(view.patch(), Patch::Ready(_)));
        let patch = view.take(again.seq, Answer::Changes(Ok(loaded()))).unwrap();
        assert!(matches!(view.patch(), Patch::Ready(_)), "no flicker while git reads");
        view.take(patch.seq, Answer::Patch(Ok("@@ -1 +1 @@\n+two".into())));
        assert!(matches!(view.patch(), Patch::Ready(p) if p.shown()[1].text == "+two"));
        // Another file has nothing to keep.
        view.choose_file(1).unwrap();
        assert!(matches!(view.patch(), Patch::Loading));
    }

    #[test]
    fn it_opens_on_what_one_answer_changed_even_without_a_main_branch() {
        let trees = TurnTrees { store: "D:/s".into(), before: "t1".into(), after: "t2".into() };
        for listing in [Ok(loaded()), Err(Problem::NoBase)] {
            let mut view = DiffView::default();
            let first = view.open(target("s"));
            view.show_turn(trees.clone());
            view.show_file(Path::new("D:/code/demo/src/b.rs"));
            let next = view.take(first.seq, Answer::Changes(listing)).unwrap();
            assert!(matches!(&next.job, Job::TurnFiles { turn, .. } if *turn == trees), "{next:?}");
            assert_eq!(view.filters()[view.filter()].label(), "This answer");
            let patch = view.take(next.seq, Answer::CommitFiles(Ok(vec![file("a.rs", Some(1), Some(0)), file("src/b.rs", Some(1), Some(0))]))).unwrap();
            assert!(matches!(patch.job, Job::Patch { scope: Scope::Turn(_), file, .. } if file == Path::new("src/b.rs")));
        }
    }

    #[test]
    fn a_session_in_a_subfolder_shows_the_whole_checkouts_changes() {
        let top = std::env::temp_dir().join(format!("hearth-diff-top-{}", std::process::id()));
        std::fs::create_dir_all(top.join(".git")).unwrap();
        std::fs::create_dir_all(top.join("crates/core")).unwrap();
        let mut view = DiffView::default();
        let first = view.open(DiffTarget { session_id: "s".into(), checkout: top.join("crates/core"), begun: None });
        // Copying a file's path and reverting it go by the same folder.
        let shown = view.checkout();
        let _ = std::fs::remove_dir_all(&top);
        assert_eq!(first.job, Job::Changes { checkout: top.clone(), begun: None, full_session: false });
        assert_eq!(shown, Some(top));
    }

    fn target(session: &str) -> DiffTarget {
        DiffTarget { session_id: session.into(), checkout: PathBuf::from("D:/code/demo"), begun: DateTime::from_timestamp(1_700_000_000, 0) }
    }

    fn file(path: &str, added: Option<u32>, removed: Option<u32>) -> FileChange {
        FileChange { path: path.into(), added, removed }
    }

    fn commit(sha: &str, subject: &str) -> Commit {
        Commit { sha: sha.into(), subject: subject.into() }
    }

    fn loaded() -> Loaded {
        Loaded {
            base: "main".into(),
            changes: SessionChanges {
                fork_point: "f0".into(),
                files: vec![file("src/a.rs", Some(3), Some(1)), file("logo.png", None, None)],
                commits: vec![commit("c2", "turn 2"), commit("c1", "turn 1")],
            },
            narrowed: false,
        }
    }

    /// The last day of that session: its second turn.
    fn last_day() -> Loaded {
        let mut last = loaded();
        (last.base, last.narrowed) = ("the last 24 hours".into(), true);
        last.changes.commits.pop();
        last
    }

    fn asks_for_all(request: &Request) -> bool {
        matches!(request.job, Job::Changes { full_session: true, .. })
    }

    #[test]
    fn the_last_day_widens_to_the_full_session_and_stays_so_until_another_one_is_shown() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        assert!(!asks_for_all(&first) && !view.can_show_full(), "nothing is known yet");
        view.take(first.seq, Answer::Changes(Ok(last_day())));
        assert_eq!(view.compared(), "Changes in the last 24 hours");
        assert_eq!(view.subtitle(), "D:/code/demo \u{b7} the last 24 hours");
        let patch = view.choose_file(1).unwrap();
        view.take(patch.seq, Answer::Patch(Ok("+x".into())));

        assert!(view.can_show_full());
        let full = view.show_full().unwrap();
        assert!(asks_for_all(&full));
        assert_eq!((view.can_show_full(), view.show_full()), (false, None), "asked once");
        assert_eq!(view.compared(), "Reading the full session\u{2026}");
        assert!(view.notice().is_none() && matches!(view.patch(), Patch::Ready(_)), "what is shown stays until then");
        let mut all = loaded();
        all.changes.files.insert(0, file("docs/older.md", Some(9), Some(0)));
        let patch = view.take(full.seq, Answer::Changes(Ok(all))).unwrap();
        assert!(matches!(&patch.job, Job::Patch { file, .. } if file == Path::new("logo.png")), "{patch:?}");
        assert_eq!((view.file(), view.filters().len(), view.compared().as_str()), (Some(2), 3, "Compared with main"));

        assert!(asks_for_all(&view.reload().unwrap()));
        assert!(asks_for_all(&view.open(target("s-1"))), "opened again on a file of the same session");
        assert!(!asks_for_all(&view.open(target("s-2"))));
        assert!(!asks_for_all(&view.open(target("s-1"))));
    }

    #[test]
    fn a_quiet_last_day_says_so_and_still_offers_the_full_session() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        let mut quiet = last_day();
        quiet.changes.files.clear();
        view.take(first.seq, Answer::Changes(Ok(quiet)));
        assert_eq!(view.notice().as_deref(), Some("No changes in the last 24 hours."));
        assert!(view.can_show_full());
    }

    #[test]
    fn choosing_a_file_while_the_full_session_loads_keeps_the_button_ready() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        let _ = view.take(first.seq, Answer::Changes(Ok(last_day())));
        let full = view.show_full().unwrap();
        assert!(!view.can_show_full());
        let patch = view.choose_file(1).unwrap();
        assert!(matches!(patch.job, Job::Patch { .. }));
        assert!(view.can_show_full(), "cancelling the full read restores the button");
        assert_eq!(view.compared(), "Changes in the last 24 hours");
        assert_eq!(view.take(full.seq, Answer::Changes(Ok(loaded()))), None);
    }

    #[test]
    fn asking_for_an_older_file_widens_past_the_last_day() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        view.show_file(Path::new("D:/code/demo/docs/older.md"));
        let widen = view.take(first.seq, Answer::Changes(Ok(last_day()))).unwrap();
        assert!(asks_for_all(&widen), "missing from the last 24 hours widens automatically");
        let mut all = loaded();
        all.changes.files.insert(0, file("docs/older.md", Some(4), Some(0)));
        let patch = view.take(widen.seq, Answer::Changes(Ok(all))).unwrap();
        assert!(matches!(&patch.job, Job::Patch { file, .. } if file == Path::new("docs/older.md")));
        assert_eq!(view.file(), Some(0));
    }

    /// An open panel that has its changes and the first file's patch request.
    fn ready() -> (DiffView, Request) {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        let next = view.take(first.seq, Answer::Changes(Ok(loaded()))).expect("asks for the first file's patch");
        (view, next)
    }

    #[test]
    fn filters_are_all_then_each_commit() {
        let filters = filter_choices(&[commit("c2", "turn 2"), commit("abcdef123456", "  ")]);
        let labels: Vec<String> = filters.iter().map(CommitFilter::label).collect();
        assert_eq!(labels, ["All changes", "turn 2", "abcdef1"]);
        assert_eq!(filter_choices(&[]), vec![CommitFilter::All]);
    }

    #[test]
    fn counts_show_lines_or_binary() {
        assert_eq!(Counts::of(&file("a", Some(3), Some(1))), Counts::Lines { added: 3, removed: 1 });
        assert_eq!(Counts::of(&file("b", None, None)), Counts::Binary);
    }

    #[test]
    fn opening_reads_the_changes_then_the_first_files_patch() {
        let mut view = DiffView::default();
        assert!(!view.is_open());
        let first = view.open(target("s-1"));
        assert_eq!(first.job, Job::Changes { checkout: "D:/code/demo".into(), begun: target("s-1").begun, full_session: false });
        assert!(view.is_open() && view.is_waiting());
        assert_eq!(view.notice().as_deref(), Some("Reading the session's changes\u{2026}"));

        let next = view.take(first.seq, Answer::Changes(Ok(loaded()))).unwrap();
        assert_eq!(
            next.job,
            Job::Patch { checkout: "D:/code/demo".into(), scope: Scope::Since("f0".into()), file: "src/a.rs".into() }
        );
        assert_eq!(view.filters().len(), 3);
        assert_eq!(view.file(), Some(0));
        assert_eq!(view.notice(), None);
        assert_eq!(view.subtitle(), "D:/code/demo \u{b7} against main");
        assert_eq!(view.compared(), "Compared with main");
        assert_eq!(view.patch(), &Patch::Loading);

        assert_eq!(view.take(next.seq, Answer::Patch(Ok("@@ -1 +1 @@\n-a\n+b".into()))), None);
        let Patch::Ready(patch) = view.patch() else { panic!("the patch is shown") };
        assert_eq!(patch.total(), 3);
        assert!(!view.is_waiting());
    }

    #[test]
    fn opened_for_a_file_it_shows_that_file_or_says_it_has_no_changes() {
        let open_for = |path: &str| {
            let mut view = DiffView::default();
            view.open(DiffTarget { session_id: "s".into(), checkout: "D:/code/demo/src".into(), begun: None });
            view.show_file(Path::new(path));
            view.files_arrived(vec![file("main.rs", Some(1), None), file("src/main.rs", Some(1), None)]);
            view
        };
        assert_eq!(open_for("D:\\code\\demo\\src\\main.rs").file(), Some(1), "the longest name that fits");
        assert_eq!(open_for("D:/code/demo/main.rs").file(), Some(0));
        let none = open_for("D:/code/demo/src/lib.rs");
        assert_eq!(none.file(), None);
        assert!(none.patch_notice().unwrap().starts_with("lib.rs has no changes"));
    }

    #[test]
    fn choosing_a_file_asks_for_its_patch_once() {
        let (mut view, first_patch) = ready();
        let next = view.choose_file(1).unwrap();
        assert!(next.seq > first_patch.seq);
        assert!(matches!(&next.job, Job::Patch { file, .. } if file == Path::new("logo.png")));
        assert_eq!(view.file(), Some(1));
        assert_eq!(view.choose_file(1), None, "already chosen");
        assert_eq!(view.choose_file(9), None, "no such file");
        assert_eq!(view.take(first_patch.seq, Answer::Patch(Ok("+stale".into()))), None);
        assert_eq!(view.patch(), &Patch::Loading, "the first file's late patch is dropped");
    }

    #[test]
    fn choosing_a_commit_reads_its_files_and_keeps_the_file() {
        let (mut view, _) = ready();
        let files = view.choose_filter(2).unwrap();
        assert_eq!(files.job, Job::CommitFiles { checkout: "D:/code/demo".into(), sha: "c1".into() });
        assert_eq!(view.files(), &Files::Loading);
        assert_eq!(view.notice().as_deref(), Some("Reading this turn's files\u{2026}"));
        assert_eq!(view.choose_filter(2), None, "already chosen");
        assert_eq!(view.choose_filter(7), None, "no such filter");

        let turn1 = vec![file("README.md", Some(1), Some(0)), file("src/a.rs", Some(2), Some(0))];
        let patch = view.take(files.seq, Answer::CommitFiles(Ok(turn1))).unwrap();
        assert_eq!(view.file(), Some(1), "src/a.rs stays chosen");
        assert_eq!(
            patch.job,
            Job::Patch { checkout: "D:/code/demo".into(), scope: Scope::Commit("c1".into()), file: "src/a.rs".into() }
        );

        let back = view.choose_filter(0).unwrap();
        assert!(matches!(&back.job, Job::Patch { scope: Scope::Since(f), .. } if f == "f0"));
        assert_eq!(view.file(), Some(0));
    }

    #[test]
    fn a_commit_without_files_says_so() {
        let (mut view, _) = ready();
        let files = view.choose_filter(1).unwrap();
        assert_eq!(view.take(files.seq, Answer::CommitFiles(Ok(Vec::new()))), None);
        assert_eq!(view.notice().as_deref(), Some("This turn changed no files."));
        assert_eq!(view.patch(), &Patch::None);
    }

    #[test]
    fn no_changes_and_problems_are_said_plainly() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        let mut empty = loaded();
        empty.changes.files.clear();
        assert_eq!(view.take(first.seq, Answer::Changes(Ok(empty))), None);
        assert_eq!(view.notice().as_deref(), Some("No changes since main."));

        let again = view.open(target("s-1"));
        view.take(again.seq, Answer::Changes(Err(Problem::NotARepo)));
        assert!(view.notice().unwrap().contains("is not a git repository"));
        assert_eq!(view.choose_filter(1), None);
    }

    #[test]
    fn closing_drops_what_is_on_its_way() {
        let mut view = DiffView::default();
        let first = view.open(target("s-1"));
        view.close();
        assert!(!view.is_open() && !view.is_waiting());
        assert_eq!(view.take(first.seq, Answer::Changes(Ok(loaded()))), None);
        assert_eq!(view.listing(), &Listing::Loading);
        assert_eq!(view.notice(), None);

        let reopened = view.open(target("s-1"));
        assert!(reopened.seq > first.seq, "an old answer can never pass for a new one");
    }

    #[test]
    fn a_run_ending_refreshes_only_its_own_session() {
        let (mut view, patch) = ready();
        view.take(patch.seq, Answer::Patch(Ok("+x".into())));
        assert_eq!(view.run_ended(Some("s-other")), None);
        assert_eq!(view.run_ended(None), None);

        let files = view.choose_filter(1).unwrap();
        view.take(files.seq, Answer::CommitFiles(Ok(vec![file("logo.png", None, None)])));
        let refresh = view.run_ended(Some("s-1")).unwrap();
        assert_eq!(refresh.job, Job::Changes { checkout: "D:/code/demo".into(), begun: target("s-1").begun, full_session: false });
        assert!(matches!(view.listing(), Listing::Ready(_)), "what is shown stays until the answer comes");

        let mut later = loaded();
        later.changes.commits.insert(0, commit("c3", "turn 3"));
        let next = view.take(refresh.seq, Answer::Changes(Ok(later))).unwrap();
        assert_eq!(view.filter(), 2, "turn 2 is still chosen, one further down");
        assert_eq!(next.job, Job::CommitFiles { checkout: "D:/code/demo".into(), sha: "c2".into() });
        let patch = view.take(next.seq, Answer::CommitFiles(Ok(vec![file("x", Some(1), Some(1)), file("logo.png", None, None)])));
        assert_eq!(view.file(), Some(1), "logo.png is still chosen");
        assert!(patch.is_some());

        let closed = DiffView::default().run_ended(Some("s-1"));
        assert_eq!(closed, None, "a closed panel reads nothing");
    }

    #[test]
    fn a_long_patch_shows_all_on_request() {
        let (mut view, patch) = ready();
        assert!(!view.show_all(), "nothing to show yet");
        let text: String = (0..SHOWN_LINES + 1).map(|_| "+x\n").collect();
        view.take(patch.seq, Answer::Patch(Ok(text)));
        let Patch::Ready(shown) = view.patch() else { panic!("the patch is shown") };
        assert!(shown.is_cut());
        assert!(view.show_all());
        let Patch::Ready(shown) = view.patch() else { panic!("the patch is shown") };
        assert_eq!(shown.shown().len(), SHOWN_LINES + 1);
    }

    #[test]
    fn a_picture_says_why_it_has_no_lines() {
        let (mut view, patch) = ready();
        let text = "diff --git a/p.png b/p.png\nindex 1..2 100644\nBinary files a/p.png and b/p.png differ";
        view.take(patch.seq, Answer::Patch(Ok(text.into())));
        assert!(view.patch_notice().unwrap().contains("no lines of text to show"));
    }

    #[test]
    fn a_failed_patch_says_why() {
        let (mut view, patch) = ready();
        view.take(patch.seq, Answer::Patch(Err("bad object".into())));
        assert_eq!(view.patch_notice().as_deref(), Some("git could not read the patch: bad object"));
    }
}
