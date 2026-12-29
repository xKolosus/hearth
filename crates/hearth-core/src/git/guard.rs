//! What keeps a folder's own git settings from running a program. A `.git` can come from anywhere: an archive someone
//! unpacked, a copy an agent wrote in. Hearth runs git there by itself (a turn's snapshot, the changes), so a program that
//! only those settings name is not started. What the person set for all their repositories counts as always.

use super::run::{Fail, Limit};
use std::ffi::OsStr;
use std::process::Command;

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

/// The filters and merge programs that the repository's own settings name.
fn own_programs(place: &[&OsStr]) -> Result<Vec<String>, Fail> {
    let mut look = Command::new("git");
    look.args(place).args(["config", "--show-scope", "--includes", "-z", "--get-regexp", r"^(filter\..*\.(clean|smudge|process)|merge\..*\.driver)$"]);
    let out = Limit::of(&["config", "--get-regexp"]).output(&mut look, None)?;
    // 1: there are none.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(Fail::Said(format!("git config: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split('\0');
    let mut found = Vec::new();
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if !matches!(scope, "system" | "global") && !LFS.contains(&value) {
            found.push(key.to_string());
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use crate::git::{git, is_worktree_dirty, session_changes, snapshot};
    use std::path::Path;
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
}
