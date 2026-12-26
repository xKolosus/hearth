//! Files named by their place in a copy of a project that Hearth made and has removed since: a boxed agy run's
//! (`agy_box`), or a handed-over task's. The same file is in the project itself.

use crate::db::HearthDb;
use crate::ledger::Ledger;
use crate::path_key::{is_within, path_parts, strip_verbatim};
use crate::paths::HearthPaths;
use std::path::{Component, Path, PathBuf, Prefix};

/// What is left of a file in a removed copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gone {
    /// The project has it too.
    InProject(PathBuf),
    Nowhere,
}

/// Looks for `file` in the project its copy was made from. `None` when it is in no copy, or the copy is still there.
pub fn look_up(paths: &HearthPaths, file: &Path) -> Option<Gone> {
    if file.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let (copy, project) = boxed_copy(paths, file).or_else(|| handed_copy(paths, file))?;
    if copy.exists() {
        return None;
    }
    let rest: PathBuf = file.components().skip(copy.components().count()).collect();
    // A folder called "C:" would lead out of the project once joined to it.
    let inside = rest.components().all(|c| matches!(c, Component::Normal(_)));
    let there = project.filter(|p| inside && is_on_this_pc(p)).map(|p| p.join(rest)).filter(|p| p.exists());
    Some(there.map_or(Gone::Nowhere, Gone::InProject))
}

/// On a drive of this PC. The ledger beside a copy may be anyone's, and only asking for a file on a network share signs in
/// there.
fn is_on_this_pc(folder: &Path) -> bool {
    match folder.components().next() {
        Some(Component::Prefix(p)) => matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        first => cfg!(not(windows)) && first == Some(Component::RootDir),
    }
}

/// The boxed run's copy `file` is in, and its project when the ledger still says. The copy's own place names the state
/// folder, so one made by a Hearth with another state folder is found too.
fn boxed_copy(paths: &HearthPaths, file: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    file.ancestors().find_map(|copy| {
        let name = copy.file_name()?.to_str()?;
        let root = copy.parent()?.parent()?;
        let ours = ["agy-review-", "agy-fix-"].iter().any(|p| name.starts_with(p)) && root.file_name()? == "worktrees";
        let state = root.parent().filter(|_| ours)?;
        let ledger = Ledger::new(HearthPaths { hearth_state_dir: state.to_path_buf(), ..paths.clone() });
        let project = ledger.boxed_run_in(copy).map(|run| run.source).filter(|p| !p.as_os_str().is_empty());
        Some((copy.to_path_buf(), project))
    })
}

fn handed_copy(paths: &HearthPaths, file: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let copies = HearthDb::open_read_only(paths).and_then(|db| db.list_tracked_worktrees(false)).ok()?;
    let parts = path_parts(file);
    let copy = copies.into_iter().find(|w| is_within(&parts, &path_parts(&w.path)))?;
    // The task may have been given for a folder inside the project; the copy is of the whole.
    let top = copy.repo_root.ancestors().find(|d| d.join(".git").exists()).unwrap_or(&copy.repo_root).to_path_buf();
    Some((copy.path, Some(top)))
}

/// `text` with every path into `copy` leading into `project` instead, written as it was: as a link, or with either
/// slash.
pub fn lead_home(text: &str, copy: &Path, project: &Path) -> String {
    let forward = |p: &Path| strip_verbatim(p.to_path_buf()).to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string();
    let (copy, project) = (forward(copy).to_ascii_lowercase(), forward(project));
    let (mut out, mut done) = (String::new(), 0);
    for (at, _) in text.char_indices() {
        if at < done || copy.is_empty() {
            continue;
        }
        let Some(len) = path_at(&text[at..], &copy) else { continue };
        let (before, found, after) = (&text[..at], &text[at..at + len], &text[at + len..]);
        if after.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        let word = before.rsplit(|c: char| c.is_whitespace() || c == '(').next().unwrap_or_default().to_ascii_lowercase();
        out.push_str(&text[done..at]);
        if word.ends_with("file:///") || word.ends_with("file://localhost/") || before.ends_with("](") || found.contains('%') {
            // A space or a bracket would end the link.
            out.push_str(&percent_encoded(&project));
        } else if found.contains(r"\\") {
            out.push_str(&project.replace('/', r"\\"));
        } else if found.contains('\\') {
            out.push_str(&project.replace('/', r"\"));
        } else {
            out.push_str(&project);
        }
        done = at + len;
    }
    out + &text[done..]
}

/// How much of `text` is `path` (lower case, forward slashes) at its start: in either case, with either slash, one
/// written twice as in JSON, or percent-encoded.
fn path_at(text: &str, path: &str) -> Option<usize> {
    let text = text.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16);
    let mut at = 0;
    for want in path.bytes() {
        let (byte, len) = match text.get(at..at + 3) {
            Some(&[b'%', a, b]) if hex(a).is_some() && hex(b).is_some() => ((hex(a)? * 16 + hex(b)?) as u8, 3),
            _ => (*text.get(at)?, 1),
        };
        let byte = if byte == b'\\' { b'/' } else { byte.to_ascii_lowercase() };
        if byte != want {
            return None;
        }
        at += len;
        if text[at - 1] == b'\\' && text.get(at) == Some(&b'\\') {
            at += 1;
        }
    }
    Some(at)
}

fn percent_encoded(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~/:".contains(&b);
    path.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{TrackedWorktree, WorktreeStatus};
    use crate::model::LedgerRun;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn a_path_into_the_copy_leads_into_the_project_however_it_is_written() {
        let copy = Path::new(r"D:/my state\worktrees\pear\agy-review-1-ab");
        let home = |text: &str| lead_home(text, copy, Path::new("E:/code/a pear"));
        for (said, meant) in [
            ("[a](file:///D:/my%20state/worktrees/pear/agy-review-1-ab/src/a.rs#L35-L46).", "[a](file:///E:/code/a%20pear/src/a.rs#L35-L46)."),
            ("file:///d%3A/my%20state/worktrees/pear/agy-review-1-ab/a.rs", "file:///E:/code/a%20pear/a.rs"),
            ("file:///D:/my state/worktrees/pear/agy-review-1-ab/a.rs", "file:///E:/code/a%20pear/a.rs"),
            ("[a](D:/my%20state/worktrees/pear/agy-review-1-ab/a.rs:3)", "[a](E:/code/a%20pear/a.rs:3)"),
            (r"é `d:\My State\worktrees\pear\agy-review-1-ab\src\a.rs`", r"é `E:\code\a pear\src\a.rs`"),
            (r#"{"p":"D:\\my state\\worktrees\\pear\\agy-review-1-ab\\a.rs"}"#, r#"{"p":"E:\\code\\a pear\\a.rs"}"#),
            ("In D:/my state/worktrees/pear/agy-review-1-ab, and on", "In E:/code/a pear, and on"),
        ] {
            assert_eq!(home(said), meant);
        }
        for other in ["D:/my state/worktrees/pear/agy-review-1-abc/a.rs", "D:/code/b.rs, 100% é", "D:/my state/worktrees/pear", ""] {
            assert_eq!(home(other), other);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_project_on_a_network_share_is_never_asked_for() {
        for (folder, ours) in [(r"C:\code", true), (r"\\?\C:\code", true), (r"\\host\share\code", false), (r"\\?\UNC\host\share", false), (r"\\.\pipe\x", false), ("code", false)] {
            assert_eq!(is_on_this_pc(Path::new(folder)), ours, "{folder}");
        }
    }

    /// A state folder and a project with `src/a.rs`.
    fn places(tmp: &TempDir) -> (HearthPaths, PathBuf) {
        let project = tmp.path().join("code/pear");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::write(project.join("src/a.rs"), "a").unwrap();
        fs::write(tmp.path().join("code/secret.txt"), "s").unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("state"),
            code_roots: Vec::new(),
        };
        (paths, project)
    }

    #[test]
    fn a_file_of_a_removed_review_copy_is_found_in_its_project_and_never_outside_it() {
        let tmp = TempDir::new().unwrap();
        let (paths, project) = places(&tmp);
        let copy = paths.hearth_state_dir.join("worktrees/pear/agy-review-1-ab");
        let run: LedgerRun = serde_json::from_value(serde_json::json!({
            "run_id": "r", "timestamp": "2026-12-26T20:16:07Z", "provider": "google", "session_id": "s", "repo": "pear",
            "tag": null, "model": "m", "prompt": "p", "response_preview": "", "status": "SUCCESS", "duration_secs": 1.0,
            "tokens": {"input": 0, "output": 0, "thinking": 0, "cache_read": 0, "cache_creation": 0}, "images": [],
            "handoff_from": null, "boxed": {"mode": "review", "worktree": copy, "source": project},
        }))
        .unwrap();
        Ledger::new(paths.clone()).append_run(&run).unwrap();
        assert_eq!(look_up(&paths, &copy.join("src/a.rs")), Some(Gone::InProject(project.join("src").join("a.rs"))));
        assert_eq!(look_up(&paths, &copy.join("src/new.rs")), Some(Gone::Nowhere));
        assert_eq!(look_up(&paths, &copy.join("../../../../code/pear/src/a.rs")), None);
        assert_eq!(look_up(&paths, &copy.join("src/../../secret.txt")), None);
        let drive = PathBuf::from(format!("{}/C:/Windows", copy.display()));
        assert!(!matches!(look_up(&paths, &drive), Some(Gone::InProject(_))));
        let unknown = copy.with_file_name("agy-review-2-cd").join("src/a.rs");
        assert_eq!(look_up(&paths, &unknown), Some(Gone::Nowhere), "no record says where it came from");
        assert_eq!(look_up(&paths, &project.join("src/new.rs")), None);
        fs::create_dir_all(&copy).unwrap();
        assert_eq!(look_up(&paths, &copy.join("src/a.rs")), None, "a copy that is there is looked at as it is");
    }

    #[test]
    fn a_file_of_a_tidied_task_copy_is_found_from_the_top_of_its_project() {
        let tmp = TempDir::new().unwrap();
        let (paths, project) = places(&tmp);
        let copy = tmp.path().join("copies/pear/count-apples");
        let made = TrackedWorktree {
            path: copy.clone(),
            repo_name: "pear".into(),
            repo_root: project.join("src"),
            branch: "hearth/count-apples".into(),
            slug: "count-apples".into(),
            session_id: None,
            provider: None,
            status: WorktreeStatus::Cleaned,
            created_at: chrono::Utc::now(),
            cleaned_at: None,
        };
        HearthDb::open(&paths).unwrap().register_worktree(&made).unwrap();
        let Some(Gone::InProject(found)) = look_up(&paths, &copy.join("src/a.rs")) else { panic!("not found") };
        assert_eq!(path_parts(&found), path_parts(&project.join("src/a.rs")));
    }
}
