//! Bringing a worktree's work into the project's main branch on this PC. First what would happen, without touching
//! anything; then the merge. When both sides changed the same lines nothing is merged, and the main branch, its folder and
//! what the person has unsaved there stay as they were.

use super::base::default_branch;
use super::diff::{changed_files, FileChange};
use super::run::{git, git_output, git_with, try_git, Env, Fail};
use super::turn::{snapshot, store_env};
use super::worktree::{is_own_branch, parse_porcelain, SessionWorktree};
use std::path::{Path, PathBuf};

/// What bringing the work in would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    /// The branch it goes into, such as `main`.
    pub into: String,
    pub branch: String,
    pub files: Vec<FileChange>,
    pub commits: usize,
    /// Files with changes that are in no commit yet. They are committed first.
    pub uncommitted: usize,
    /// Commits the main branch got since this work left it.
    pub newer: usize,
    /// Files that both sides changed in the same place.
    pub clashes: Vec<String>,
    /// Why it can not be brought in now, in plain words.
    pub blocked: Option<String>,
    /// The main branch's folder, if it is checked out.
    folder: Option<PathBuf>,
}

impl Landing {
    pub fn is_ready(&self) -> bool {
        self.clashes.is_empty() && self.blocked.is_none() && !self.files.is_empty()
    }
}

/// Hearth's worktree on `branch`, found without a look into any of the others. The project's own folder is none.
pub fn worktree_on(repo: &Path, branch: &str) -> Result<Option<SessionWorktree>, String> {
    let main = crate::repo::main_folder(repo).unwrap_or_else(|| repo.to_path_buf());
    let main = crate::repo::normalize_path_key(&main);
    let all = parse_porcelain(&git(repo, &["worktree", "list", "--porcelain"])?);
    let found = all.into_iter().find(|w| w.branch == branch && crate::repo::normalize_path_key(&w.path) != main);
    Ok(found.filter(|w| is_own_branch(repo, &w.branch)))
}

/// The main branch that the work at `worktree` can be brought into, and the work's own branch.
pub fn landing_branch(worktree: &Path) -> Result<(String, String), String> {
    let into = default_branch(worktree).ok_or("This project has no main or master branch.")?;
    if into.starts_with("origin/") {
        return Err(format!("{} is not on this PC, only on the server.", into.trim_start_matches("origin/")));
    }
    let branch = git(worktree, &["branch", "--show-current"])?;
    if branch.is_empty() || branch == into {
        return Err(format!("This work is not on a branch of its own, so there is nothing to bring into {into}."));
    }
    Ok((into, branch))
}

/// Reads what bringing in the work at `worktree` would do. `store` is a folder for the contents this needs; nothing is
/// written in the repository.
pub fn plan_landing(worktree: &Path, store: &Path) -> Result<Landing, String> {
    let (into, branch) = landing_branch(worktree)?;
    let count = |range: String| git(worktree, &["rev-list", "--count", &range]).map(|n| n.parse::<usize>().unwrap_or(0));
    let (commits, newer) = (count(format!("{into}..HEAD"))?, count(format!("HEAD..{into}"))?);
    let status = git_with(worktree, &["status", "--porcelain", "-z", "--untracked-files=all"], &[], None)?;
    let changed = names_of_status(&status);

    // The work as it would be once all of it is committed.
    let mut env = store_env(worktree, store)?;
    for who in ["AUTHOR", "COMMITTER"] {
        let (name, mail) = if who == "AUTHOR" { ("GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL") } else { ("GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL") };
        env.extend([(name, "Hearth".to_string()), (mail, "hearth@localhost".to_string())]);
    }
    let work = match changed.is_empty() {
        true => git(worktree, &["rev-parse", "HEAD"])?,
        false => git_with(worktree, &["commit-tree", &snapshot(worktree, store)?, "-p", "HEAD", "-m", "work"], &env, None)?,
    };
    let fork = git(worktree, &["merge-base", &into, "HEAD"])?;
    let mut files = changed_files(worktree, &env, &[&fork, &work])?;
    // A snapshot leaves out very large new files. The commit takes them, so they are named here too, without a count.
    for new in status.split('\0').filter_map(|line| line.strip_prefix("?? ")).map(PathBuf::from) {
        if !files.iter().any(|f| f.path == new) {
            files.push(FileChange { path: new, added: None, removed: None });
        }
    }
    let clashes = clashes(worktree, &env, &into, &work)?;

    let folder = parse_porcelain(&git(worktree, &["worktree", "list", "--porcelain"])?).into_iter().find(|w| w.branch == into).map(|w| w.path);
    let blocked = match &folder {
        Some(folder) => what_blocks(folder, &into, &files)?,
        None => None,
    };
    Ok(Landing { into, branch, files, commits, uncommitted: changed.len(), newer, clashes, blocked, folder })
}

/// Files that can not be merged by themselves. git tries it without a folder.
fn clashes(repo: &Path, env: &Env, into: &str, work: &str) -> Result<Vec<String>, String> {
    let out = git_output(repo, &["merge-tree", "--write-tree", "--no-messages", "--name-only", "-z", into, work], env, None)?;
    match out.status.code() {
        Some(0) => Ok(Vec::new()),
        // The merged tree comes first, then the files.
        Some(1) => {
            let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout).split('\0').skip(1).filter(|f| !f.is_empty()).map(str::to_string).collect();
            names.dedup();
            Ok(names)
        }
        _ => Err(format!("git could not try the merge: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// What in the main branch's folder stops a merge.
fn what_blocks(folder: &Path, into: &str, files: &[FileChange]) -> Result<Option<String>, String> {
    let status = git_with(folder, &["status", "--porcelain", "-z", "--untracked-files=all"], &[], None)?;
    let busy = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD"];
    let own = git(folder, &["rev-parse", "--absolute-git-dir"]).map(PathBuf::from)?;
    if busy.iter().any(|b| own.join(b).exists()) {
        return Ok(Some(format!("A merge or rebase is under way in {into}'s folder. Finish it first.")));
    }
    if status.split('\0').any(|line| line.len() > 3 && !line.starts_with([' ', '?'])) {
        return Ok(Some(format!("Changes are staged for a commit in {into}'s folder. Commit or unstage them first.")));
    }
    let mine = names_of_status(&status);
    let both: Vec<&str> = files.iter().filter_map(|f| f.path.to_str()).filter(|f| mine.iter().any(|m| m == f)).collect();
    Ok(match both.as_slice() {
        [] => None,
        [one] => Some(format!("{one} has unsaved work in {into}'s folder. Commit it first.")),
        [one, rest @ ..] => Some(format!("{one} and {} more have unsaved work in {into}'s folder. Commit it first.", rest.len())),
    })
}

/// The paths in `git status --porcelain -z`.
fn names_of_status(out: &str) -> Vec<String> {
    let mut parts = out.split('\0');
    let mut names = Vec::new();
    while let Some(part) = parts.next() {
        let Some(name) = part.get(3..) else { continue };
        names.push(name.to_string());
        // A renamed file's old name follows.
        if part.starts_with(['R', 'C']) {
            names.extend(parts.next().map(str::to_string));
        }
    }
    names
}

/// Why nothing can be brought in as things stand.
fn can_go_in(plan: &Landing) -> Result<(), String> {
    if let Some(why) = &plan.blocked {
        return Err(why.clone());
    }
    if !plan.clashes.is_empty() {
        return Err(format!("{} changed on both sides in the same place.", plan.clashes.join(", ")));
    }
    if plan.files.is_empty() {
        return Err(format!("There is nothing new to bring into {}.", plan.into));
    }
    Ok(())
}

/// Commits what is left, then merges the work into the main branch. `title` names both. Looks again first: something may
/// have changed since the plan was shown.
pub fn land(worktree: &Path, store: &Path, title: &str) -> Result<Landing, String> {
    let plan = plan_landing(worktree, store)?;
    can_go_in(&plan)?;
    if plan.uncommitted > 0 {
        git(worktree, &["add", "-A"])?;
        match try_git(worktree, &["commit", "-m", title], &[], None) {
            Ok(_) => {}
            // It may be half done, or done: a reset on top of that would only hide where it stopped.
            Err(Fail::TimedOut(e)) => {
                return Err(format!(
                    "{e} Nothing was brought in. Look at {} before you go on: the work there may be staged or committed already.",
                    worktree.display()
                ));
            }
            Err(Fail::Said(e)) => {
                let _ = git(worktree, &["reset", "-q"]);
                return Err(format!("The work could not be committed, so nothing was brought in. {e}"));
            }
        }
    }
    let message = format!("Bring in: {title}");
    match &plan.folder {
        Some(folder) => merge(folder, &plan, &plan.branch, &message)?,
        None => {
            let (head, was) = (commit_at(worktree, "HEAD")?, commit_at(worktree, &place_of(&plan))?);
            move_branch(worktree, &plan, &head, &was, &message)?;
        }
    }
    Ok(plan)
}

/// Merges the commit `expected_head` into the main branch, which must be at `expected_base_head`: what somebody was shown,
/// and nothing that came after. It never commits what is not committed: such work is refused.
pub fn land_exactly(worktree: &Path, store: &Path, title: &str, expected_head: &str, expected_base_head: &str) -> Result<Landing, String> {
    let plan = plan_landing(worktree, store)?;
    if plan.uncommitted > 0 {
        return Err("Some of this work is not committed yet, so nothing was brought in.".into());
    }
    can_go_in(&plan)?;
    // As late as it can be. Commits made from here on stay out, as the merge takes the commit and not the branch.
    let still_open = |folder: &PathBuf| git(folder, &["branch", "--show-current"]).is_ok_and(|now| now == plan.into);
    let same = commit_at(worktree, "HEAD")? == expected_head && commit_at(worktree, &place_of(&plan))? == expected_base_head;
    if !same || !plan.folder.as_ref().is_none_or(still_open) {
        return Err("It changed since it was looked at, so nothing was brought in.".into());
    }
    let message = format!("Bring in: {title}");
    match &plan.folder {
        Some(folder) => merge(folder, &plan, expected_head, &message)?,
        None => move_branch(worktree, &plan, expected_head, expected_base_head, &message)?,
    }
    Ok(plan)
}

fn commit_at(repo: &Path, name: &str) -> Result<String, String> {
    git(repo, &["rev-parse", "--verify", "--quiet", name]).map_err(|_| format!("git does not find {name}."))
}

fn place_of(plan: &Landing) -> String {
    format!("refs/heads/{}", plan.into)
}

/// In the error of a merge that was stopped and could not be taken back, and in no other.
const HALFWAY: &str = "was stopped halfway and could not be taken back.";

/// Whether [`land`] or [`land_exactly`] failed with the main branch's folder half merged: it is not as it was then. For who
/// may not pass the error itself on, as it names that folder.
pub fn is_halfway_merge_error(err: &str) -> bool {
    err.contains(HALFWAY)
}

/// Merges `what`, a branch or a commit, in the main branch's folder.
fn merge(folder: &Path, plan: &Landing, what: &str, message: &str) -> Result<(), String> {
    let Err(failed) = try_git(folder, &["merge", "--no-edit", "-m", message, what], &[], None) else { return Ok(()) };
    // Only a merge that began has something to take back.
    let back = git(folder, &["merge", "--abort"]);
    match (failed, back) {
        // git cannot take every half of a merge back, and a lock it left is not removed here: another git may hold it.
        (Fail::TimedOut(e), Err(why)) => Err(format!(
            "{e} The merge into {} {HALFWAY} Look at {} before you go on: some of its files may be merged already. {why}",
            plan.into,
            folder.components().collect::<PathBuf>().display()
        )),
        (Fail::TimedOut(e) | Fail::Said(e), _) => Err(format!("{} stays as it was. {e}", plan.into)),
    }
}

/// The same when no folder has the main branch open: git merges without one. `was`: the commit it is at.
fn move_branch(worktree: &Path, plan: &Landing, head: &str, was: &str, message: &str) -> Result<(), String> {
    let new = match git(worktree, &["merge-base", "--is-ancestor", was, head]) {
        Ok(_) => head.to_string(),
        Err(_) => {
            let tree = git(worktree, &["merge-tree", "--write-tree", "--no-messages", was, head])?;
            git(worktree, &["commit-tree", tree.trim(), "-p", was, "-p", head, "-m", message])?
        }
    };
    // Refused when someone moved the branch meanwhile.
    git(worktree, &["update-ref", "-m", message, &place_of(plan), &new, was]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::super::run::tests::with_cap;
    use super::*;
    use std::time::Duration;

    struct Two {
        tmp: tempfile::TempDir,
        main: PathBuf,
        work: PathBuf,
        store: PathBuf,
    }

    /// A project with its main branch open, and a worktree that left it.
    fn two() -> Two {
        let tmp = tempfile::tempdir().unwrap();
        let (main, work, store) = (tmp.path().join("tide"), tmp.path().join("work"), tmp.path().join("store"));
        std::fs::create_dir_all(&main).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "core.autocrlf", "false"], &["config", "user.name", "t"], &["config", "user.email", "t@t"]] {
            git(&main, args).unwrap();
        }
        std::fs::write(main.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(main.join("b.txt"), "b\n").unwrap();
        commit(&main, "first");
        git(&main, &["worktree", "add", "-q", "-b", "hearth/tide", work.to_str().unwrap()]).unwrap();
        Two { tmp, main, work, store }
    }

    fn commit(at: &Path, message: &str) {
        git(at, &["add", "-A"]).unwrap();
        git(at, &["commit", "-q", "-m", message]).unwrap();
    }

    /// Found by a review on 25 December 2026: it went into the main branch without a word.
    #[test]
    fn a_very_large_new_file_is_named_before_it_goes_in() {
        let t = two();
        std::fs::write(t.work.join("film.bin"), vec![7u8; 5 * 1024 * 1024]).unwrap();
        let plan = plan_landing(&t.work, &t.store).unwrap();
        let named: Vec<_> = plan.files.iter().map(|f| (f.path.to_str().unwrap(), f.added)).collect();
        assert_eq!((named, plan.uncommitted), (vec![("film.bin", None)], 1));
        land(&t.work, &t.store, "A film").unwrap();
        assert!(t.main.join("film.bin").exists());
    }

    fn read(at: &Path, name: &str) -> String {
        std::fs::read_to_string(at.join(name)).unwrap_or_default()
    }

    #[test]
    fn work_goes_into_main_with_what_was_not_committed_and_leaves_unsaved_work_alone() {
        let t = two();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        commit(&t.work, "one");
        std::fs::write(t.work.join("new.txt"), "new\n").unwrap();
        std::fs::write(t.main.join("c.txt"), "c\n").unwrap();
        commit(&t.main, "meanwhile");
        std::fs::write(t.main.join("b.txt"), "b\nmine, not saved\n").unwrap();
        let before = git(&t.work, &["status", "--porcelain"]).unwrap();
        let plan = plan_landing(&t.work, &t.store).unwrap();
        assert_eq!((plan.into.as_str(), plan.commits, plan.uncommitted, plan.newer), ("main", 1, 1, 1));
        assert_eq!(plan.files.iter().map(|f| f.path.to_str().unwrap()).collect::<Vec<_>>(), ["a.txt", "new.txt"]);
        assert!(plan.is_ready(), "{plan:?}");
        assert_eq!(git(&t.work, &["status", "--porcelain"]).unwrap(), before, "looking changes nothing");

        land(&t.work, &t.store, "Fix the tide").unwrap();
        assert_eq!((read(&t.main, "a.txt").as_str(), read(&t.main, "new.txt").as_str()), ("ONE\ntwo\nthree\n", "new\n"));
        assert_eq!(read(&t.main, "b.txt"), "b\nmine, not saved\n");
        assert_eq!(git(&t.main, &["log", "-1", "--format=%s"]).unwrap(), "Bring in: Fix the tide");
        let again = plan_landing(&t.work, &t.store).unwrap();
        assert!(again.files.is_empty() && !again.is_ready(), "{again:?}");
        assert!(land(&t.work, &t.store, "Again").unwrap_err().contains("nothing new"));
    }

    #[test]
    fn a_clash_or_unsaved_work_in_the_way_leaves_everything_as_it_was() {
        let t = two();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        std::fs::write(t.main.join("a.txt"), "uno\ntwo\nthree\n").unwrap();
        let blocked = plan_landing(&t.work, &t.store).unwrap();
        assert_eq!(blocked.blocked.as_deref(), Some("a.txt has unsaved work in main's folder. Commit it first."));
        commit(&t.main, "meanwhile");
        let state = || [&t.main, &t.work].map(|at| (git(at, &["rev-parse", "HEAD"]).unwrap(), git(at, &["status", "--porcelain"]).unwrap(), read(at, "a.txt")));
        let was = state();
        let plan = plan_landing(&t.work, &t.store).unwrap();
        assert_eq!(plan.clashes, ["a.txt"]);
        assert!(!plan.is_ready());
        assert!(land(&t.work, &t.store, "Fix").unwrap_err().contains("a.txt changed on both sides"));
        assert_eq!(state(), was, "not even the work is committed");
        std::fs::write(t.main.join("b.txt"), "staged\n").unwrap();
        git(&t.main, &["add", "b.txt"]).unwrap();
        assert!(plan_landing(&t.work, &t.store).unwrap().blocked.unwrap().contains("staged"));
        assert!(plan_landing(&t.main, &t.store).unwrap_err().contains("not on a branch of its own"));
    }

    /// A hook of the project that never ends, in the two places where git can and cannot take the merge back.
    #[test]
    fn a_merge_that_was_stopped_is_taken_back_or_named_with_its_folder() {
        for (hook, comes_back) in [("commit-msg", true), ("pre-merge-commit", false)] {
            let t = two();
            std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
            commit(&t.work, "one");
            std::fs::write(t.main.join("c.txt"), "c\n").unwrap();
            commit(&t.main, "meanwhile");
            let was = git(&t.main, &["rev-parse", "HEAD"]).unwrap();
            let (hooks, began) = (t.main.join(".git").join("hooks"), t.tmp.path().join("began"));
            std::fs::create_dir_all(&hooks).unwrap();
            let script = format!("#!/bin/sh\necho x > '{}'\nsleep 60\n", began.to_string_lossy().replace('\\', "/"));
            std::fs::write(hooks.join(hook), script).unwrap();

            let why = with_cap("merge", Duration::from_secs(2), || land(&t.work, &t.store, "Fix the tide")).unwrap_err();
            assert!(began.exists() && why.contains("git merge took longer than"), "{hook}: {why}");
            assert_eq!(git(&t.main, &["rev-parse", "HEAD"]).unwrap(), was, "{hook}");
            if comes_back {
                assert!(why.starts_with("main stays as it was.") && !is_halfway_merge_error(&why), "{why}");
                assert_eq!((read(&t.main, "a.txt").as_str(), git(&t.main, &["status", "--porcelain"]).unwrap().as_str()), ("one\ntwo\nthree\n", ""));
            } else {
                let main_shown = crate::path_key::canonical_path(&t.main).display().to_string();
                assert!(is_halfway_merge_error(&why) && why.contains("stopped halfway") && why.contains(&main_shown), "{why}");
                assert!(!why.contains("stays as it was"), "{why}");
            }
        }
    }

    #[test]
    fn a_commit_that_was_stopped_is_left_as_it_is_and_named_with_its_folder() {
        let t = two();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        let was = git(&t.main, &["rev-parse", "HEAD"]).unwrap();
        let hooks = t.main.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nsleep 60\n").unwrap();

        let why = with_cap("commit", Duration::from_secs(1), || land(&t.work, &t.store, "Fix the tide")).unwrap_err();
        assert!(why.contains("git commit took longer than") && why.contains(&t.work.display().to_string()), "{why}");
        assert!(!is_halfway_merge_error(&why), "main was not touched: {why}");
        assert_eq!(git(&t.work, &["status", "--porcelain"]).unwrap(), "M  a.txt", "what was staged is still staged");
        assert_eq!((git(&t.main, &["rev-parse", "HEAD"]).unwrap(), read(&t.main, "a.txt").as_str()), (was, "one\ntwo\nthree\n"));
    }

    #[test]
    fn main_that_no_folder_has_open_moves_too() {
        let t = two();
        git(&t.main, &["switch", "-q", "-c", "other"]).unwrap();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        land(&t.work, &t.store, "Fix the tide").unwrap();
        assert_eq!(git(&t.main, &["show", "main:a.txt"]).unwrap(), "ONE\ntwo\nthree");
        assert_eq!(read(&t.main, "a.txt"), "one\ntwo\nthree\n", "the open branch's folder is not its business");
        assert!(t.tmp.path().exists());
    }

    /// The work's commit and the main branch's.
    fn heads(t: &Two) -> (String, String) {
        (git(&t.work, &["rev-parse", "HEAD"]).unwrap(), git(&t.work, &["rev-parse", "main"]).unwrap())
    }

    #[test]
    fn exactly_what_was_shown_goes_in_and_nothing_is_committed_for_it() {
        let t = two();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        commit(&t.work, "one");
        let (head, base) = heads(&t);
        let land = |head: &str, base: &str| land_exactly(&t.work, &t.store, "Fix the tide", head, base);

        std::fs::write(t.work.join("half.txt"), "not done\n").unwrap();
        assert!(land(&head, &base).unwrap_err().contains("not committed"));
        assert_eq!(git(&t.work, &["status", "--porcelain"]).unwrap(), "?? half.txt", "it is not even staged");
        assert_eq!(heads(&t), (head.clone(), base.clone()), "neither branch moved");

        // The agent commits it after the look.
        commit(&t.work, "two");
        let (newer, _) = heads(&t);
        assert!(land(&head, &base).unwrap_err().contains("changed"));
        assert!(land(&newer, &head).unwrap_err().contains("changed"));
        assert!(land("HEAD", &base).is_err() && land(&newer, "main").is_err(), "a name is no commit");
        std::fs::write(t.main.join("c.txt"), "c\n").unwrap();
        commit(&t.main, "meanwhile");
        assert!(land(&newer, &base).unwrap_err().contains("changed"), "main has a commit more");
        assert_eq!(read(&t.main, "a.txt"), "one\ntwo\nthree\n");

        let (_, base) = heads(&t);
        assert_eq!(land(&newer, &base).unwrap().files.len(), 2);
        assert_eq!((read(&t.main, "a.txt").as_str(), read(&t.main, "half.txt").as_str()), ("ONE\ntwo\nthree\n", "not done\n"));
        assert_eq!(git(&t.main, &["log", "-1", "--format=%P"]).unwrap(), format!("{base} {newer}"), "those two commits, merged");
    }

    #[test]
    fn exactly_what_was_shown_goes_into_a_main_that_no_folder_has_open() {
        let t = two();
        std::fs::write(t.main.join("c.txt"), "c\n").unwrap();
        commit(&t.main, "meanwhile");
        git(&t.main, &["switch", "-q", "-c", "other"]).unwrap();
        std::fs::write(t.work.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        commit(&t.work, "one");
        let (head, base) = heads(&t);
        assert!(land_exactly(&t.work, &t.store, "Fix", &head, &head).is_err());
        land_exactly(&t.work, &t.store, "Fix", &head, &base).unwrap();
        assert_eq!(git(&t.main, &["log", "-1", "--format=%P", "main"]).unwrap(), format!("{base} {head}"));
    }

    #[test]
    fn a_worktree_is_found_by_its_branch_and_only_if_it_is_ours() {
        let t = two();
        let theirs = t.tmp.path().join("theirs");
        git(&t.main, &["worktree", "add", "-q", "-b", "mine", theirs.to_str().unwrap()]).unwrap();
        let found = |branch: &str| worktree_on(&t.main, branch).unwrap().map(|w| w.path.file_name().unwrap().to_owned());
        assert_eq!(found("hearth/tide"), Some("work".into()));
        assert_eq!((found("mine"), found("main"), found("hearth/no-such")), (None, None, None));
        // The project's own folder is never one to bring in or to clean, whatever is open there.
        git(&t.main, &["switch", "-q", "-c", "hearth/here"]).unwrap();
        assert_eq!(found("hearth/here"), None);
    }
}
