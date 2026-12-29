//! A worktree's work into the project's main branch, asked for by a phone. From a phone nothing is ever committed:
//! `git::land_exactly` refuses a worktree with such changes, and brings in the one commit that the phone was shown. What git
//! says can name folders of this PC, so none of it is passed on.

use super::acts::{DoneWith, Landable};
use super::conversation::shown;
use super::live::{allowed_by_folder, allowed_project_root, is_in_use, is_shown, title_of, MAX_DIFF_FILES};
use crate::git::{self, git, Landing};
use crate::machine::MachineProject;
use crate::model::SessionRecord;
use crate::path_key::{canonical_path, is_within, path_parts};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const MAX_CLASHES: usize = 50;
/// The longest name of a branch that is told. A phone cannot ask about a longer one (`acts`).
const MAX_BRANCH: usize = 200;
const NOT_SHOWN: &str = "This branch touches files not shown to this phone. Bring it in on the PC.";
const NOT_COMMITTED: &str = "Some of this work is not committed yet. Commit it on the PC, or ask the agent to.";
const CHANGED: &str = "It changed since you looked. Look again.";
const NOT_READ: &str = "The PC could not look at this work. Look there.";

type Refused = (u16, String);

fn no(code: u16, why: &str) -> Refused {
    (code, why.to_string())
}

/// What this PC has now.
pub(super) struct Now<'a> {
    pub projects: &'a [MachineProject],
    pub sessions: &'a [SessionRecord],
    /// Sessions that a held run works for, or that begin now.
    pub busy: &'a HashSet<String>,
    /// Folders in which a held run works.
    pub held_in: &'a [PathBuf],
    pub state_dir: &'a Path,
}

/// What the names of the folders below start with; the program that made them follows, and a number.
const STORE: &str = "phone-landing-";

/// Removes what a program that was ended in the middle left behind. One that still runs may still need its own.
pub(super) fn sweep(state_dir: &Path) {
    let left = |name: &str| {
        let pid = name.split('-').next().and_then(|n| n.parse::<u32>().ok());
        pid.is_none_or(|pid| pid == std::process::id() || crate::os::pid_state(pid) == Some(false))
    };
    for entry in std::fs::read_dir(state_dir).into_iter().flatten().flatten() {
        let is_left = entry.file_name().to_string_lossy().strip_prefix(STORE).is_some_and(left);
        // Not through a link: `file_type` does not follow one.
        if is_left && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A folder for what git writes while it only looks. It goes with this.
struct Store(PathBuf);

impl Store {
    fn new(state_dir: &Path) -> Result<Store, Refused> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{STORE}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = state_dir.join(name);
        std::fs::create_dir_all(&dir).map_err(|_| no(503, NOT_READ))?;
        Ok(Store(dir))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A worktree that may be looked at, and what bringing it in would do.
struct Looked {
    copy: PathBuf,
    slug: String,
    project: String,
    plan: Landing,
    head: String,
    base_head: String,
    /// The files that the phone may see.
    files: Vec<Value>,
    total_files: usize,
    clashes: Vec<String>,
    /// It touches others too.
    hides: bool,
    store: Store,
}

/// The commits that the worktree and the branch `into` are at.
fn heads(copy: &Path, into: &str) -> Result<(String, String), Refused> {
    let at = |name: &str| git(copy, &["rev-parse", "--verify", "--quiet", name]).map_err(|_| no(409, NOT_READ));
    Ok((at("HEAD")?, at(&format!("refs/heads/{into}"))?))
}

/// Every file that the work changes, with the old name of a moved one: `Landing` has only the new one.
fn touched(copy: &Path, into: &str) -> Result<Vec<String>, Refused> {
    let range = format!("refs/heads/{into}...HEAD");
    let out = git(copy, &["diff", "--name-only", "--no-renames", "-z", &range, "--"]).map_err(|_| no(409, NOT_READ))?;
    Ok(out.split('\0').filter(|f| !f.is_empty()).map(str::to_string).collect())
}

fn look(now: &Now, project: &str, branch: &str) -> Result<Looked, Refused> {
    let (p, root) = allowed_project_root(project, now.projects).ok_or_else(|| no(404, "not found"))?;
    // Only this one is looked at: a project can have fifty, and each look reads all of its files.
    let found = git::worktree_on(&root, branch).map_err(|_| no(500, "Could not check this project's worktrees."))?;
    let copy = found.map(|w| w.path).filter(|path| allowed_by_folder(path, now.projects).is_some());
    let copy = copy.ok_or_else(|| no(404, "worktree not found"))?;
    if is_in_use(&copy, now.sessions, now.busy, now.held_in) {
        return Err(no(409, "A session is still open in this worktree."));
    }
    match git::is_worktree_dirty(&copy) {
        Ok(false) => {}
        Ok(true) => return Err(no(409, NOT_COMMITTED)),
        Err(_) => return Err(no(409, NOT_READ)),
    }
    let slug = branch.rsplit('/').next().unwrap_or(branch).to_string();
    let (into, _) = git::landing_branch(&copy).map_err(|_| no(409, "This project has no main branch on this PC to bring it into."))?;
    let store = Store::new(now.state_dir)?;
    let before = heads(&copy, &into)?;
    let plan = git::plan_landing(&copy, &store.0).map_err(|_| no(409, NOT_READ))?;
    if plan.uncommitted > 0 {
        return Err(no(409, NOT_COMMITTED));
    }

    let sees_all = now.projects.iter().all(|p| !p.private);
    let sees = |file: &str| sees_all || is_shown(Path::new(file), &root, &copy, now.projects);
    let named: Vec<(String, &git::FileChange)> = plan.files.iter().map(|f| (f.path.to_string_lossy().replace('\\', "/"), f)).collect();
    let hides = !sees_all && {
        let more = touched(&copy, &into)?;
        let mut all = named.iter().map(|(name, _)| name.as_str()).chain(plan.clashes.iter().chain(&more).map(String::as_str));
        all.any(|file| !sees(file))
    };
    let seen: Vec<&(String, &git::FileChange)> = named.iter().filter(|(name, _)| sees(name)).collect();
    let row = |(name, f): &&(String, &git::FileChange)| json!({"path": shown(name, 300).0, "added": f.added, "removed": f.removed});
    let files = seen.iter().take(MAX_DIFF_FILES).map(row).collect();
    let total_files = seen.len();
    let clashes = plan.clashes.iter().filter(|f| sees(f)).take(MAX_CLASHES).map(|f| shown(f, 300).0).collect();

    let after = heads(&copy, &into)?;
    if after != before || plan.branch != branch || plan.into != into {
        return Err(no(409, CHANGED));
    }
    let (head, base_head) = after;
    Ok(Looked { copy, slug, project: p.display_name(), plan, head, base_head, files, total_files, clashes, hides, store })
}

impl Looked {
    /// Why it cannot be brought in now. Git's own reason can name a file, so it is told only when the phone may see all.
    fn blocked(&self) -> Option<String> {
        if self.hides {
            return Some(NOT_SHOWN.into());
        }
        self.plan.blocked.as_deref().map(|why| shown(why, 400).0)
    }
}

pub(super) fn plan(now: &Now, project: &str, branch: &str) -> DoneWith {
    let l = look(now, project, branch)?;
    Ok(json!({
        "project": shown(&l.project, 64).0,
        "branch": shown(&l.plan.branch, MAX_BRANCH).0,
        "into": shown(&l.plan.into, MAX_BRANCH).0,
        "head": l.head,
        "base_head": l.base_head,
        "commits": l.plan.commits,
        "newer": l.plan.newer,
        "uncommitted": l.plan.uncommitted,
        "files": l.files,
        "total_files": l.total_files,
        "clashes": l.clashes,
        "blocked": l.blocked(),
        "ready": !l.hides && l.plan.is_ready(),
    }))
}

/// The merge began and could not be taken back. Without git's reason and without the folder, like every other answer here.
fn halfway(into: &str) -> Refused {
    (409, format!("The merge was stopped halfway. Look at {into} on the PC."))
}

/// Looks once more and brings it in. Whoever calls this lets no other one in meanwhile.
pub(super) fn land(now: &Now, project: &str, wanted: &Landable) -> DoneWith {
    let l = look(now, project, &wanted.branch)?;
    let same = |(head, base_head): &(String, String)| *head == wanted.head && *base_head == wanted.base_head;
    if !same(&(l.head.clone(), l.base_head.clone())) {
        return Err(no(409, CHANGED));
    }
    if let Some(why) = l.blocked() {
        return Err((409, why));
    }
    if !l.plan.clashes.is_empty() {
        return Err(no(409, "Both sides changed the same lines. Solve that on the PC, or ask the agent to."));
    }
    let into = shown(&l.plan.into, MAX_BRANCH).0;
    if l.plan.files.is_empty() {
        return Err((409, format!("There is nothing new to bring into {into}.")));
    }
    let title = title_for(&l, now);
    // It looks once more by itself, and takes these two commits or none.
    let done = git::land_exactly(&l.copy, &l.store.0, &title, &wanted.head, &wanted.base_head).map_err(|why| {
        // Before anything else: main's folder is half merged then, though both branches are where they were.
        if git::is_halfway_merge_error(&why) {
            return halfway(&into);
        }
        if !heads(&l.copy, &l.plan.into).is_ok_and(|now| same(&now)) {
            return no(409, CHANGED);
        }
        if git::is_worktree_dirty(&l.copy) == Ok(true) {
            return no(409, NOT_COMMITTED);
        }
        (409, format!("The PC could not bring it in, and {into} stays as it was. Look there."))
    })?;
    let files = match done.files.len() {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    Ok(json!({"done": true, "into": into, "branch": shown(&done.branch, MAX_BRANCH).0, "files": done.files.len(), "note": format!("Brought {files} into {into}.")}))
}

/// What the merge is called: the title of the session that worked there last, else the worktree's name.
fn title_for(l: &Looked, now: &Now) -> String {
    let copy = path_parts(&canonical_path(&l.copy));
    let there = |s: &&SessionRecord| s.cwd.as_deref().is_some_and(|dir| is_within(&path_parts(&canonical_path(dir)), &copy));
    let last = now.sessions.iter().filter(there).max_by_key(|s| s.updated_at);
    last.map(title_of).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| shown(&l.slug, 64).0)
}
