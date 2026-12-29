//! What keeps a folder's own git settings from running a program. A `.git` can come from anywhere: an archive someone
//! unpacked, a copy an agent wrote in. Hearth runs git there by itself (a turn's snapshot, the changes), so a program that
//! only those settings name is not started. What the person set for all their repositories counts as always.

use super::run::{Fail, Limit};
use crate::path_key::{lexical_normalize, strip_verbatim};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::hash::BuildHasher;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::sync::{LazyLock, Mutex, PoisonError};

/// No folder: no hook is found in it.
const NO_HOOKS: &str = "/dev/null";
/// Git LFS, as `git lfs install --local` writes it: a program the person installed, found on the PATH.
const LFS: [&str; 4] = ["git-lfs clean -- %f", "git-lfs smudge -- %f", "git-lfs smudge --skip -- %f", "git-lfs filter-process"];
/// These neither read a file of the checkout nor write the index, so no filter and no merge program can run. `write-tree`
/// and `reset` are not among them: they write the index, and for that look once more at files that changed just before.
const NO_FILES: [&str; 13] =
    ["rev-parse", "merge-base", "rev-list", "symbolic-ref", "config", "branch", "update-ref", "commit-tree", "ls-files", "log", "init", "check-ignore", "for-each-ref"];

/// Makes `cmd`, a git command with `args` in the repository that `place` names (`-C <folder>` or `--git-dir <folder>`), run
/// nothing that only the repository's settings ask for. Gives back what runs it, for no longer than it may take. An error
/// when that cannot be done.
pub(crate) fn guard(cmd: &mut Command, place: &[&OsStr], args: &[&str]) -> Result<Limit, Fail> {
    let what = args.first().copied().unwrap_or_default();
    let mut set: Vec<(String, String)> = [("core.fsmonitor", "false"), ("log.showSignature", "false"), ("diff.ignoreSubmodules", "dirty"), ("submodule.recurse", "false")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec();
    // A commit and a merge are what the person pressed a button for: their hooks may be the project's checks.
    if matches!(what, "commit" | "merge") {
        // After these git may begin to tidy up the repository in the background, and what a command leaves running is ended
        // with it, in the middle of writing. The person's own git tidies up.
        set.push(("maintenance.auto".into(), "false".into()));
    } else {
        set.push(("core.hooksPath".into(), NO_HOOKS.into()));
    }
    // It would write the index anew to keep what it learned, as `status` does (below), and here GIT_OPTIONAL_LOCKS does not
    // stop it. The price: until somebody's git does write it, a file that was written again with the same text stands in the
    // lists of names, and a binary one in the counts.
    if what == "diff" {
        set.push(("diff.autoRefreshIndex".into(), "false".into()));
    }
    if !NO_FILES.contains(&what) {
        for key in own_programs(place)? {
            if key.starts_with("merge.") {
                if matches!(what, "merge" | "merge-tree") {
                    return Err(Fail::Said("This project merges some files with a program of its own, which Hearth does not run. Merge it in a terminal.".into()));
                }
                continue;
            }
            let filter = key.rsplit_once('.').map_or(key.as_str(), |(f, _)| f);
            set.push((format!("{filter}.required"), "false".into()));
            set.push((key, String::new()));
        }
    }
    cmd.env("GIT_CONFIG_COUNT", set.len().to_string());
    for (i, (key, value)) in set.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key).env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    // It would lock the index to keep what it learned, and an agent that commits at that moment would fail.
    if what == "status" {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    // A name with brackets is a name, not a pattern for others (`check-ignore` rejects literal pathspecs with exit 128).
    if what != "check-ignore" {
        cmd.env("GIT_LITERAL_PATHSPECS", "1");
    }
    Ok(Limit::of(args))
}

/// `args` with what keeps `diff` and `status` from starting a program: the repository's own way to show a file, and a
/// second git inside a submodule, which has settings of its own.
pub(super) fn shown_plainly<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let (first, rest) = args.split_at(args.len().min(1));
    let more: &[&str] = match first {
        ["diff"] => &["--no-ext-diff", "--no-textconv", "--ignore-submodules=dirty"],
        ["show"] => &["--no-ext-diff", "--no-textconv"],
        ["status"] => &["--ignore-submodules=dirty"],
        _ => &[],
    };
    [first, more, rest].concat()
}

/// The filters and merge programs that the repository's own settings name. Every `diff` and `status` asks, so git is started
/// for it only when the settings, read here each time, could name one and are not those it answered for already.
fn own_programs(place: &[&OsStr]) -> Result<Vec<String>, Fail> {
    let Some(seen) = Settings::at(place) else { return ask_git(place).map(|(found, _)| found) };
    if !seen.have_section(&["filter", "merge", "include"]) {
        return Ok(Vec::new());
    }
    // An included file can change by itself. And of two repositories, which one git takes hangs on more than their settings.
    let [repo] = seen.repos.as_slice() else { return ask_git(place).map(|(found, _)| found) };
    if seen.have_section(&["include"]) {
        return ask_git(place).map(|(found, _)| found);
    }
    // Its hasher has a key of its own in each process, so nobody can write settings that pass for others.
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, (u64, Vec<String>)>>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = known().hasher().hash_one(&seen.files);
    if let Some((_, found)) = known().get(repo).filter(|(then, _)| *then == now) {
        return Ok(found.clone());
    }
    let (found, was_read) = ask_git(place)?;
    // Only what git surely read, and what nobody wrote to while it did.
    if was_read && Settings::at(place).as_ref() == Some(&seen) {
        let mut known = known();
        if known.len() >= KNOWN_MAX {
            known.clear();
        }
        known.insert(repo.clone(), (now, found.clone()));
    }
    Ok(found)
}

/// What git itself says of [`own_programs`], and whether it read a repository's settings for it.
fn ask_git(place: &[&OsStr]) -> Result<(Vec<String>, bool), Fail> {
    let mut look = Command::new("git");
    // The first of these names stands in the settings of every repository that git made.
    look.args(place).args(["config", "--show-scope", "--includes", "-z", "--get-regexp", r"^(core\.repositoryformatversion|filter\..*\.(clean|smudge|process)|merge\..*\.driver)$"]);
    let out = Limit::of(&["config", "--get-regexp"]).output(&mut look, None)?;
    // 1: there are none.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(Fail::Said(format!("git config: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split('\0');
    let (mut found, mut was_read) = (Vec::new(), false);
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "core.repositoryformatversion" {
            was_read |= scope == "local";
        } else if !matches!(scope, "system" | "global") && !LFS.contains(&value) {
            found.push(key.to_string());
        }
    }
    Ok((found, was_read))
}

/// With one of these git looks elsewhere for its repository or its settings.
const ELSEWHERE: [&str; 5] = ["GIT_DIR", "GIT_COMMON_DIR", "GIT_CONFIG", "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS"];
/// A longer settings file is left to git.
const SETTINGS_MAX: u64 = 256 * 1024;
const KNOWN_MAX: usize = 256;

/// The settings of every repository that git could find from a folder. git passes over a `.git` that is not whole and takes
/// the next one further up; instead of judging that as it does, all of them are read.
#[derive(Debug, Default, PartialEq)]
struct Settings {
    repos: Vec<PathBuf>,
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl Settings {
    /// `None` when anything on the way is not plain to see: then git is asked.
    fn at(place: &[&OsStr]) -> Option<Settings> {
        let [how, folder] = place else { return None };
        if *how != "-C" || ELSEWHERE.iter().any(|name| std::env::var_os(name).is_some()) {
            return None;
        }
        let named = lexical_normalize(&strip_verbatim(PathBuf::from(folder.to_str()?)));
        let real = real_folder(&named)?;
        // Through a link, git goes up from the one or the other, by the system.
        let mut starts = vec![named];
        if starts[0] != real {
            starts.push(real);
        }
        let mut seen = Settings::default();
        for folder in starts.iter().flat_map(|start| start.ancestors()) {
            let dot = folder.join(".git");
            match there(std::fs::metadata(&dot))? {
                Some(m) if m.is_dir() => seen.add(&dot)?,
                Some(_) => seen.add(&path_in(small(&dot)??.strip_prefix(b"gitdir: ")?, folder)?)?,
                None => {}
            }
            // A repository without a checkout is the folder itself.
            if there(std::fs::symlink_metadata(folder.join("HEAD")))?.is_some_and(|m| !m.is_dir()) {
                seen.add(folder)?;
            }
        }
        (!seen.repos.is_empty()).then_some(seen)
    }

    fn add(&mut self, repo: &Path) -> Option<()> {
        let real = real_folder(repo)?;
        // A `..` in `commondir` may lead elsewhere from a link than from what it points to.
        for own in [repo, real.as_path()] {
            // A worktree shares the settings of the repository it was made from.
            let common = match small(&own.join("commondir"))? {
                Some(text) => path_in(&text, own)?,
                None => own.to_path_buf(),
            };
            real_folder(&common)?;
            let shared = common.join("config");
            let text = small(&shared)??;
            self.keep(shared, text);
            let worktrees = own.join("config.worktree");
            if let Some(text) = small(&worktrees)? {
                self.keep(worktrees, text);
            }
        }
        if !self.repos.contains(&real) {
            self.repos.push(real);
        }
        Some(())
    }

    fn keep(&mut self, file: PathBuf, text: Vec<u8>) {
        if !self.files.iter().any(|(f, t)| *f == file && *t == text) {
            self.files.push((file, text));
        }
    }

    /// Whether a section's name begins with one of `names`. It follows its bracket at once, in any letter case; a bracket
    /// elsewhere only makes this say yes too often.
    fn have_section(&self, names: &[&str]) -> bool {
        let begins = |text: &[u8]| names.iter().any(|n| text.get(..n.len()).is_some_and(|t| t.eq_ignore_ascii_case(n.as_bytes())));
        self.files.iter().any(|(_, text)| text.split(|b| *b == b'[').skip(1).any(|rest| begins(rest.trim_ascii_start())))
    }
}

/// `Some(None)` when there is no such file, `None` when that cannot be told.
fn there<T>(looked: std::io::Result<T>) -> Option<Option<T>> {
    match looked {
        Ok(it) => Some(Some(it)),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

/// The bytes of a file that may be missing; `None` when it cannot be read or is too long.
fn small(file: &Path) -> Option<Option<Vec<u8>>> {
    let Some(open) = there(std::fs::File::open(file))? else { return Some(None) };
    if !open.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = Vec::new();
    open.take(SETTINGS_MAX + 1).read_to_end(&mut text).ok()?;
    (text.len() as u64 <= SETTINGS_MAX).then_some(Some(text))
}

/// The path that a `.git` file or `commondir` holds, seen from `folder`. `None` for one on another PC, which is not even
/// looked at, for one that begins at the root of a drive it does not name, or for `..` after a normal name (which may
/// cross a link differently than git does).
fn path_in(text: &[u8], folder: &Path) -> Option<PathBuf> {
    let named = Path::new(std::str::from_utf8(text).ok()?.trim_end_matches(['\n', '\r']));
    let mut saw_normal = false;
    for c in named.components() {
        match c {
            Component::Normal(_) => saw_normal = true,
            Component::ParentDir if saw_normal => return None,
            _ => {}
        }
    }
    match named.components().next()? {
        Component::Prefix(_) | Component::RootDir => is_on_this_pc(named).then(|| named.to_path_buf()),
        _ => Some(folder.join(named)),
    }
}

fn real_folder(folder: &Path) -> Option<PathBuf> {
    let real = is_on_this_pc(folder).then(|| std::fs::canonicalize(folder).ok()).flatten()?;
    real.to_str()?;
    Some(strip_verbatim(real)).filter(|real| is_on_this_pc(real))
}

/// A whole path, on Windows with its drive's letter.
fn is_on_this_pc(path: &Path) -> bool {
    let drive = matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    path.is_absolute() && (drive || !cfg!(windows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{git, is_worktree_dirty, session_changes, snapshot, with_cap};
    use std::time::Duration;
    use tempfile::TempDir;

    fn repo(at: &Path) {
        std::fs::create_dir_all(at).unwrap();
        git(at, &["init", "-q", "-b", "main"]).unwrap();
        for (key, value) in [("user.name", "t"), ("user.email", "t@t")] {
            git(at, &["config", key, value]).unwrap();
        }
        std::fs::write(at.join("lib.txt"), "one\n").unwrap();
        git(at, &["add", "."]).unwrap();
        git(at, &["commit", "-q", "-m", "first"]).unwrap();
    }

    /// A command that leaves a mark when it runs, and hands on what it is given.
    fn marks(at: &Path) -> String {
        format!("echo ran > '{}'; cat", at.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn a_folders_own_settings_start_no_program() {
        let tmp = TempDir::new().unwrap();
        let (top, store, marker) = (tmp.path().join("demo"), tmp.path().join("store"), tmp.path().join("ran"));
        repo(&top);
        let inner = top.join("inner");
        repo(&inner);
        git(&top, &["add", "inner"]).unwrap();
        git(&top, &["commit", "-q", "-m", "a repository inside"]).unwrap();
        std::fs::write(inner.join("lib.txt"), "two\n").unwrap();
        // The dot and the `=` in its name are for whoever reads keys by hand.
        std::fs::write(top.join(".gitattributes"), "*.txt filter=x.=y diff=x\n").unwrap();
        let hook = top.join(".git").join("hooks").join("post-index-change");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        let traps = [(&top, "core.fsmonitor"), (&inner, "core.fsmonitor"), (&top, "filter.x.=y.clean"), (&top, "filter.x.=y.process"), (&top, "diff.x.textconv"), (&top, "diff.x.command"), (&top, "diff.external"), (&top, "a hook")];
        let mut ran = Vec::new();
        for (n, (at, key)) in traps.into_iter().enumerate() {
            match key {
                "a hook" => std::fs::write(&hook, format!("#!/bin/sh\n{}\n", marks(&marker))).unwrap(),
                _ => drop(git(at, &["config", key, &marks(&marker)]).unwrap()),
            }
            std::fs::write(top.join("lib.txt"), format!("two {n}\n")).unwrap();
            let mut look = |what: &str| {
                if marker.exists() {
                    ran.push(format!("{key} in {} at {what}", at.file_name().unwrap().to_string_lossy()));
                    std::fs::remove_file(&marker).unwrap();
                }
            };
            look("its own setting");
            snapshot(&top, &store).unwrap();
            look("a turn's snapshot");
            let seen = session_changes(&top, "main").unwrap();
            assert!(seen.files.iter().any(|f| f.path == Path::new("lib.txt")), "{:?}", seen.files);
            crate::git::session_patch(&top, "main", Some(Path::new("lib.txt"))).unwrap();
            look("the changes");
            assert!(is_worktree_dirty(&top).unwrap());
            look("its state");
            if key != "a hook" {
                git(at, &["config", "--unset", key]).unwrap();
            }
        }
        assert!(ran.is_empty(), "{ran:#?}");
    }

    /// The Changes tab looks again and again, also in the moment in which an agent commits there.
    #[test]
    fn looking_at_the_changes_never_writes_the_index() {
        let tmp = TempDir::new().unwrap();
        let top = tmp.path().join("demo");
        repo(&top);
        let index = || std::fs::read(top.join(".git").join("index")).unwrap();
        let was = index();
        // Written again with the same text: git has to read it to know.
        let file = std::fs::OpenOptions::new().write(true).open(top.join("lib.txt")).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        drop(file);
        let seen = session_changes(&top, "main").unwrap();
        assert!(seen.files.is_empty(), "{:?}", seen.files);
        assert_eq!(crate::git::session_patch(&top, "main", Some(Path::new("lib.txt"))).unwrap(), "");
        assert!(index() == was, "the index was written");
    }

    #[test]
    fn a_merge_program_of_the_folder_is_refused_not_run() {
        let tmp = TempDir::new().unwrap();
        let (top, marker) = (tmp.path().join("demo"), tmp.path().join("ran"));
        repo(&top);
        git(&top, &["config", "merge.x.driver", &marks(&marker)]).unwrap();
        let why = git(&top, &["merge-tree", "--write-tree", "main", "main"]).unwrap_err();
        assert!(why.contains("program of its own") && !marker.exists(), "{why}");
        assert!(git(&top, &["status", "--porcelain"]).is_ok(), "everything else goes on");
    }

    #[test]
    fn a_name_with_brackets_stands_for_one_file() {
        let tmp = TempDir::new().unwrap();
        let top = tmp.path().join("demo");
        repo(&top);
        let names = ["[ab].txt", "a.txt", "b.txt"];
        let write = |text: &str| names.iter().for_each(|n| std::fs::write(top.join(n), text).unwrap());
        write("old\n");
        git(&top, &["add", "."]).unwrap();
        git(&top, &["commit", "-q", "-m", "second"]).unwrap();
        write("an hour's work\n");
        let patch = crate::git::session_patch(&top, "HEAD", Some(Path::new("[ab].txt"))).unwrap();
        assert_eq!(patch.lines().filter(|l| l.starts_with("diff --git")).count(), 1);
        // As the changes panel's Revert does.
        git(&top, &["checkout", "--", "[ab].txt"]).unwrap();
        let kept = names.map(|n| std::fs::read_to_string(top.join(n)).unwrap().starts_with("an hour"));
        assert_eq!(kept, [false, true, true]);
    }

    fn asked(at: &Path) -> Result<Vec<String>, Fail> {
        own_programs(&["-C".as_ref(), at.as_os_str()])
    }

    /// The same without git: asking it runs out of time at once.
    fn known(at: &Path) -> Result<Vec<String>, Fail> {
        with_cap("config", Duration::ZERO, || asked(at))
    }

    fn add_to(file: &Path, text: &str) {
        let was = std::fs::read_to_string(file).unwrap_or_default();
        std::fs::write(file, was + text).unwrap();
    }

    const LFS_HERE: &str = "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n";

    #[test]
    fn settings_that_name_no_program_are_read_without_git() {
        let tmp = TempDir::new().unwrap();
        let (top, copy) = (tmp.path().join("demo"), tmp.path().join("copy"));
        repo(&top);
        std::fs::create_dir_all(top.join("src/deep")).unwrap();
        // As in every clone: this `merge` is a key, no section.
        add_to(&top.join(".git/config"), "[remote \"origin\"]\n\turl = x\n[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n");
        git(&top, &["worktree", "add", "-q", "--detach", &copy.to_string_lossy()]).unwrap();
        for at in [top.clone(), top.join("src/deep"), copy] {
            assert_eq!(known(&at), Ok(vec![]), "{}", at.display());
        }
        assert!(matches!(known(tmp.path()), Err(Fail::TimedOut(_))), "no repository in sight: git is asked");
    }

    #[test]
    fn a_program_written_in_a_moment_ago_is_seen() {
        let tmp = TempDir::new().unwrap();
        let top = tmp.path().join("demo");
        repo(&top);
        let config = top.join(".git/config");
        let plain = std::fs::read_to_string(&config).unwrap();
        let time = std::fs::metadata(&config).unwrap().modified().unwrap();
        // Its time stays, so only the text can tell.
        let write = |more: &str| {
            std::fs::write(&config, format!("{plain}{more}")).unwrap();
            std::fs::OpenOptions::new().write(true).open(&config).unwrap().set_modified(time).unwrap();
        };
        for (more, key) in [
            ("[filter \"x\"]\n\tclean = y\n", "filter.x.clean"),
            ("[FILTER \"x\"]\n\tSmudge = y\n", "filter.x.smudge"),
            ("[Filter.x]process=y\n", "filter.x.process"),
            ("[Merge \"x\"]\n\tdriver = y\n", "merge.x.driver"),
        ] {
            write("");
            assert_eq!(known(&top), Ok(vec![]));
            write(more);
            assert!(matches!(known(&top), Err(Fail::TimedOut(_))), "git has to be asked: {more}");
            assert_eq!(asked(&top), Ok(vec![key.to_string()]), "{more}");
            assert_eq!(known(&top), Ok(vec![key.to_string()]), "asked once is enough: {more}");
        }
        write(LFS_HERE);
        assert_eq!((asked(&top), known(&top)), (Ok(vec![]), Ok(vec![])), "a program the person installed");
        let other = LFS_HERE.replace("git-lfs", "git-lfz");
        assert_eq!(other.len(), LFS_HERE.len());
        write(&other);
        assert_eq!(asked(&top), Ok(vec!["filter.lfs.clean".to_string()]));
    }

    #[test]
    fn a_program_in_an_included_file_is_seen() {
        let tmp = TempDir::new().unwrap();
        let top = tmp.path().join("demo");
        repo(&top);
        let (config, more) = (top.join(".git/config"), top.join("more"));
        let plain = std::fs::read_to_string(&config).unwrap();
        for section in ["[include]", "[InClude]", "[includeIf \"onbranch:main\"]"] {
            std::fs::write(&config, format!("{plain}{section}\n\tpath = ../more\n")).unwrap();
            std::fs::write(&more, LFS_HERE).unwrap();
            assert_eq!(asked(&top), Ok(vec![]), "{section}");
            std::fs::write(&more, "[filter \"x\"]\n\tclean = y\n").unwrap();
            assert_eq!(asked(&top), Ok(vec!["filter.x.clean".to_string()]), "{section}");
            assert!(matches!(known(&top), Err(Fail::TimedOut(_))), "never kept: {section}");
        }
    }

    #[test]
    fn a_worktrees_own_settings_are_seen() {
        let tmp = TempDir::new().unwrap();
        let (top, copy) = (tmp.path().join("demo"), tmp.path().join("copy"));
        repo(&top);
        git(&top, &["worktree", "add", "-q", "--detach", &copy.to_string_lossy()]).unwrap();
        git(&top, &["config", "extensions.worktreeConfig", "true"]).unwrap();
        assert_eq!(known(&copy), Ok(vec![]));
        git(&copy, &["config", "--worktree", "filter.x.clean", "y"]).unwrap();
        assert_eq!(asked(&copy), Ok(vec!["filter.x.clean".to_string()]));
        assert_eq!(known(&top), Ok(vec![]), "they are not the others'");
        git(&top, &["config", "filter.z.clean", "y"]).unwrap();
        let mut both = asked(&copy).unwrap();
        both.sort();
        assert_eq!(both, ["filter.x.clean", "filter.z.clean"]);
    }

    /// git passes over a `.git` without a HEAD, and takes the repository around it.
    #[test]
    fn a_harmless_git_folder_does_not_hide_the_one_git_takes() {
        let tmp = TempDir::new().unwrap();
        let top = tmp.path().join("demo");
        repo(&top);
        git(&top, &["config", "filter.x.clean", "y"]).unwrap();
        let sub = top.join("sub");
        std::fs::create_dir_all(sub.join(".git")).unwrap();
        std::fs::write(sub.join(".git/config"), "[core]\n\tbare = false\n").unwrap();
        assert_eq!(asked(&sub), Ok(vec!["filter.x.clean".to_string()]));
        // The same the other way round: whole now, and its own settings count, until it is broken again.
        repo(&sub);
        assert_eq!(asked(&sub), Ok(vec![]));
        std::fs::remove_file(sub.join(".git/HEAD")).unwrap();
        assert_eq!(asked(&sub), Ok(vec!["filter.x.clean".to_string()]));
    }

    #[test]
    fn a_git_file_that_names_another_pc_is_left_to_git() {
        let here = Path::new(if cfg!(windows) { r"C:\demo" } else { "/demo" });
        if cfg!(windows) {
            for far in [r"\\server\share\x", "//server/share/x", r"\\?\UNC\server\share\x", r"\\.\pipe\x", r"\x", "/x", "D:x"] {
                assert_eq!(path_in(far.as_bytes(), here), None, "{far}");
            }
            assert_eq!(path_in(b"D:/x/.git/worktrees/y\r\n", here), Some("D:/x/.git/worktrees/y".into()));
        }
        assert_eq!(path_in(b"../x\n", here), Some(here.join("../x")));
        assert_eq!(path_in(b"\n", here), None);
        let tmp = TempDir::new().unwrap();
        let look = |text: &[u8]| {
            std::fs::write(tmp.path().join(".git"), text).unwrap();
            Settings::at(&["-C".as_ref(), tmp.path().as_os_str()])
        };
        for text in [&b"gitdir: gone\n"[..], b"gitdir:x\n", b"", b"gitdir: \xff\n"] {
            assert_eq!(look(text), None);
        }
    }
}
