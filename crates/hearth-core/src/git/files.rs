//! Safe, bounded, read-only repository file browsing and preview helpers for Desktop and Phone.
//!
//! All reads respect `.gitignore`, skip `.git/` internals, verify canonical paths stay inside the repository root
//! (blocking symlink escapes and Windows alias spellings like `.git.` or `ENV~1`), refuse sensitive key/environment
//! files before opening them, and cap output size.

use super::diff::{is_in_repo, top_of};
use super::run::{git, git_output};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Maximum entries returned for one directory listing.
pub const MAX_DIR_ENTRIES: usize = 300;
/// Maximum files returned for a flattened repository tree listing. The listing says when there are more.
pub const MAX_TREE_ENTRIES: usize = 50_000;
/// The most folders looked into below one without git: a session may be opened in a home folder. The listing says when
/// there are more.
const MAX_NON_GIT_DIRS: usize = 2_000;
/// Default maximum bytes read for a file preview.
pub const DEFAULT_PREVIEW_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Untracked,
}

impl FileStatus {
    pub fn code(self) -> &'static str {
        match self {
            FileStatus::Modified => "M",
            FileStatus::Added => "A",
            FileStatus::Untracked => "?",
        }
    }
}

/// One folder or file inside a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoEntry {
    pub name: String,
    /// Repo-relative POSIX path (`/` separators, never absolute).
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub status: Option<FileStatus>,
    /// True for `.env*`, `*.pem`, `*.key`, etc. whose contents are never previewed over the gateway.
    pub sensitive: bool,
}

/// Directory listing with truncation indicator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDirListing {
    pub entries: Vec<RepoEntry>,
    pub truncated: bool,
}

/// Result of reading a bounded read-only file preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreview {
    pub path: String,
    pub text: Option<String>,
    pub binary: bool,
    pub sensitive: bool,
    pub truncated: bool,
    pub size: u64,
}

/// Folders of the assistants, of Hearth and of other programs that keep sign-ins and keys.
const PRIVATE_FOLDERS: [&str; 7] = [".claude", ".gemini", ".t3", ".ssh", ".aws", ".gnupg", ".hearth"];
/// Folders that a listing without git leaves out: no `.gitignore` says so there.
const BUILT_FOLDERS: [&str; 2] = ["node_modules", "target"];

/// Whether a folder or file called `name` is one of `names`. Windows takes `.ssh.` and `.SSH` for `.ssh`.
fn is_one_of(name: &str, names: &[&str]) -> bool {
    let name = name.trim_end_matches(['.', ' ']);
    names.iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// Files whose contents or diff hunks could expose private keys, sign-ins or environment secrets: by their name, or as they
/// lie in one of [`PRIVATE_FOLDERS`]. `rel` starts at the project: a worktree may itself lie in such a folder.
pub fn is_sensitive_file(rel: &str) -> bool {
    if rel.split(['/', '\\']).any(|part| is_one_of(part, &PRIVATE_FOLDERS)) {
        return true;
    }
    let base = rel
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(rel)
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    base.starts_with(".env")
        || base.ends_with(".env")
        || base == ".npmrc"
        || base == ".netrc"
        || base == ".git-credentials"
        || base == ".credentials.json"
        || base == "credentials"
        || base == ".pgpass"
        || base.ends_with(".pem")
        || base.ends_with(".key")
        || base.ends_with(".p12")
        || base.ends_with(".pfx")
        || base.ends_with(".ppk")
        || base.ends_with(".jks")
        || base.ends_with(".keystore")
        || base == "id_rsa"
        || base == "id_ed25519"
        || base == "id_ecdsa"
        || base == "id_dsa"
        || (base.starts_with("id_") && base.ends_with("_sk"))
        || base == "serve.json"
}

fn has_git_component(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(seg) => {
            let s = seg.to_string_lossy();
            s.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git")
        }
        _ => false,
    })
}

/// Validates a repo-relative path (`sub` may be empty when `allow_empty` is true).
/// Rejects `..`, absolute paths, drive prefixes, control characters, trailing dots/spaces (Windows aliases), and `.git`.
pub fn clean_repo_rel_path(raw: &str, allow_empty: bool) -> Result<String, String> {
    let trimmed = raw.trim_matches(['/', '\\']);
    if trimmed.is_empty() {
        return if allow_empty { Ok(String::new()) } else { Err("path is empty".into()) };
    }
    if trimmed.len() > 300 || trimmed.chars().any(|c| c.is_control() || c == ':') {
        return Err("path must stay inside the project".into());
    }
    let mut parts = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.ends_with('.') || s.ends_with(' ') {
                    return Err("path must stay inside the project".into());
                }
                if s.eq_ignore_ascii_case(".git") {
                    return Err("git metadata is not browsable".into());
                }
                parts.push(s.into_owned());
            }
            _ => return Err("path must stay inside the project".into()),
        }
    }
    if parts.is_empty() {
        return Err("path is empty".into());
    }
    Ok(parts.join("/"))
}

/// Resolves `rel` under `top`, verifies the canonical target stays strictly inside `canonical_top` (blocks symlink
/// escapes), and returns `(canon_top, canon_target, canonical_rel_posix)` after rejecting `.git` on the canonical path.
fn resolve_inside(top: &Path, rel: &str) -> Result<(PathBuf, PathBuf, String), String> {
    let canon_top = std::fs::canonicalize(top).map_err(|e| format!("could not open project folder: {e}"))?;
    let target = if rel.is_empty() { top.to_path_buf() } else { top.join(rel) };
    let canon_target = std::fs::canonicalize(&target).map_err(|_| "path not found".to_string())?;
    let stripped = canon_target
        .strip_prefix(&canon_top)
        .map_err(|_| "path escapes the project folder".to_string())?;
    if has_git_component(stripped) {
        return Err("git metadata is not browsable".into());
    }
    let canon_rel = stripped
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    Ok((canon_top, canon_target, canon_rel))
}

/// Parses `git status --porcelain -z` into a map of repo-relative POSIX paths to their status.
fn status_map(top: &Path) -> HashMap<String, FileStatus> {
    let mut map = HashMap::new();
    let Ok(out) = git(top, &["status", "--porcelain", "-z"]) else {
        return map;
    };
    let mut iter = out.split('\0');
    while let Some(entry) = iter.next() {
        if entry.len() < 4 {
            continue;
        }
        let code = &entry[..2];
        let rel = entry[3..].replace('\\', "/");
        if code.contains('R') || code.contains('C') {
            let _ = iter.next();
        }
        if rel.is_empty() {
            continue;
        }
        let st = if code == "??" {
            FileStatus::Untracked
        } else if code.starts_with('A') {
            FileStatus::Added
        } else {
            FileStatus::Modified
        };
        map.insert(rel, st);
    }
    map
}

/// Batch-checks which of `rels` are gitignored in a single `git check-ignore` invocation.
/// Exit 0 and 1 are valid answers (matches / no matches); any other exit code (such as 128 in a submodule) fails closed.
fn ignored_set(top: &Path, rels: &[String]) -> Result<HashSet<String>, String> {
    if rels.is_empty() {
        return Ok(HashSet::new());
    }
    let mut stdin = String::new();
    for r in rels {
        stdin.push_str(r);
        stdin.push('\0');
    }
    let out = git_output(top, &["check-ignore", "--stdin", "-z"], &[], Some(&stdin))?;
    match out.status.code() {
        Some(0 | 1) => Ok(String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').replace('\\', "/"))
            .collect()),
        _ => Err("could not check gitignore rules".into()),
    }
}

/// Lists one directory inside `repo` (`sub == ""` for repo root), applying `allow` BEFORE status rollup and BEFORE the
/// `MAX_DIR_ENTRIES` cap so private subfolders never leak into parent status badges or entry counts.
pub fn list_repo_dir_filtered(
    repo: &Path,
    sub: &str,
    allow: impl Fn(&Path) -> bool,
) -> Result<RepoDirListing, String> {
    let top = top_of(repo);
    let clean_sub = clean_repo_rel_path(sub, true)?;
    let (canon_top, canon_target, canon_sub) = resolve_inside(&top, &clean_sub)?;
    if !canon_target.is_dir() {
        return Err("folder not found".into());
    }
    if !canon_sub.is_empty() && !allow(&top.join(&canon_sub)) {
        return Err("folder not found".into());
    }
    let rd = std::fs::read_dir(&canon_target).map_err(|e| format!("could not read folder: {e}"))?;
    let mut raw_entries: Vec<(String, String, bool, Option<u64>, bool)> = Vec::new();
    let mut check_paths: Vec<String> = Vec::new();
    // Bound filesystem inspection before canonicalizing huge directories (2x cap allows ignored/filtered entries).
    const MAX_SCAN: usize = MAX_DIR_ENTRIES * 4;
    let mut hit_scan_limit = false;
    for (idx, entry) in rd.flatten().enumerate() {
        if idx >= MAX_SCAN {
            hit_scan_limit = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git") {
            continue;
        }
        let entry_path = entry.path();
        let Ok(canon_entry) = std::fs::canonicalize(&entry_path) else {
            continue;
        };
        let Ok(stripped) = canon_entry.strip_prefix(&canon_top) else {
            continue;
        };
        if has_git_component(stripped) {
            continue;
        }
        let canon_rel = stripped
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        let Ok(meta) = std::fs::metadata(&canon_entry) else {
            continue;
        };
        let is_dir = meta.is_dir();
        let rel = if canon_sub.is_empty() { name.clone() } else { format!("{canon_sub}/{name}") };
        if !allow(&top.join(&rel)) || !allow(&top.join(&canon_rel)) {
            continue;
        }
        let sensitive = !is_dir && (is_sensitive_file(&rel) || is_sensitive_file(&canon_rel));
        check_paths.push(if is_dir { format!("{rel}/") } else { rel.clone() });
        raw_entries.push((name, rel, is_dir, (!is_dir).then_some(meta.len()), sensitive));
    }
    let ignored = ignored_set(&top, &check_paths)?;
    let statuses: HashMap<String, FileStatus> = status_map(&top)
        .into_iter()
        .filter(|(p, _)| allow(&top.join(p)))
        .collect();
    let mut out: Vec<RepoEntry> = raw_entries
        .into_iter()
        .filter(|(_, rel, _, _, _)| !ignored.contains(rel))
        .map(|(name, rel, is_dir, size, sensitive)| {
            let status = if is_dir {
                let prefix = format!("{rel}/");
                let mut agg: Option<FileStatus> = None;
                for (p, st) in &statuses {
                    if p.starts_with(&prefix) {
                        agg = match (agg, *st) {
                            (Some(FileStatus::Modified), _) | (_, FileStatus::Modified) => Some(FileStatus::Modified),
                            (Some(FileStatus::Added), _) | (_, FileStatus::Added) => Some(FileStatus::Added),
                            _ => Some(FileStatus::Untracked),
                        };
                    }
                }
                agg
            } else {
                statuses.get(&rel).copied()
            };
            RepoEntry { name, path: rel, is_dir, size, status, sensitive }
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    let truncated = hit_scan_limit || out.len() > MAX_DIR_ENTRIES;
    out.truncate(MAX_DIR_ENTRIES);
    Ok(RepoDirListing { entries: out, truncated })
}

/// Lists one directory inside `repo` (`sub == ""` for repo root), respecting `.gitignore` and skipping `.git/`.
pub fn list_repo_dir(repo: &Path, sub: &str) -> Result<Vec<RepoEntry>, String> {
    list_repo_dir_filtered(repo, sub, |_| true).map(|l| l.entries)
}

/// Every file under `top`, a folder without git, the ones nearest to it first. Links are not followed: one may lead out,
/// or round in a circle. Private folders and what programs build are left out. True beside them when there are more than
/// `cap` files, or more than [`MAX_NON_GIT_DIRS`] folders to look into.
fn files_without_git(top: &Path, cap: usize) -> (Vec<String>, bool) {
    let mut files = Vec::new();
    let mut folders = std::collections::VecDeque::from([String::new()]);
    let mut looked_into = 0;
    while let Some(folder) = folders.pop_front() {
        if looked_into == MAX_NON_GIT_DIRS {
            return (files, true);
        }
        looked_into += 1;
        for entry in std::fs::read_dir(top.join(&folder)).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let left_out = kind.is_dir() && (is_one_of(&name, &[".git"]) || is_one_of(&name, &PRIVATE_FOLDERS) || is_one_of(&name, &BUILT_FOLDERS));
            let rel = if folder.is_empty() { name } else { format!("{folder}/{name}") };
            if kind.is_dir() && !left_out {
                folders.push_back(rel);
            } else if kind.is_file() {
                if files.len() == cap {
                    return (files, true);
                }
                files.push(rel);
            }
        }
    }
    (files, false)
}

/// Lists tracked + untracked non-ignored files in `repo` (filtered by optional case-insensitive substring `filter`),
/// tagged with git status (`M`/`A`/`?`) and capped at `max_entries`. A folder without git lists
/// what [`files_without_git`] finds. `size` stays empty: reading it for each file is what takes long.
pub fn list_repo_tree(repo: &Path, filter: &str, max_entries: usize) -> Result<RepoDirListing, String> {
    let top = top_of(repo);
    let ((names, more), statuses) = if is_in_repo(&top) {
        std::thread::scope(|threads| {
            let statuses = threads.spawn(|| status_map(&top));
            let out = git(&top, &["ls-files", "-co", "--exclude-standard", "-z"])?;
            Ok::<_, String>(((out.split('\0').map(str::to_string).collect::<Vec<_>>(), false), statuses.join().unwrap_or_default()))
        })?
    } else if top.is_dir() {
        (files_without_git(&top, MAX_TREE_ENTRIES), HashMap::new())
    } else {
        return Err(format!("{} is not there.", top.display()));
    };
    let needle = filter.trim().to_ascii_lowercase();
    let cap = max_entries.min(MAX_TREE_ENTRIES);
    let mut seen: HashSet<String> = HashSet::new();
    let mut files: Vec<RepoEntry> = Vec::new();
    for raw in names {
        if raw.is_empty() {
            continue;
        }
        let rel = raw.replace('\\', "/");
        if !seen.insert(rel.clone()) {
            continue;
        }
        if !needle.is_empty() && !rel.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let status = statuses.get(&rel).copied();
        let sensitive = is_sensitive_file(&rel);
        files.push(RepoEntry { name, path: rel, is_dir: false, size: None, status, sensitive });
    }
    files.sort_by_cached_key(|f| f.path.to_ascii_lowercase());
    let truncated = more || files.len() > cap;
    files.truncate(cap);
    Ok(RepoDirListing { entries: files, truncated })
}

/// Reads a bounded, read-only preview of repo-relative `rel` inside `repo`.
/// Checks canonical path against `.git`, `.gitignore`, and `is_sensitive_file` BEFORE opening the file,
/// detects binary files, and caps at `max_bytes`.
pub fn read_repo_file(repo: &Path, rel: &str, max_bytes: usize) -> Result<FilePreview, String> {
    let top = top_of(repo);
    let clean = clean_repo_rel_path(rel, false)?;
    let (_, canon_target, canon_rel) = resolve_inside(&top, &clean)?;
    let meta = std::fs::metadata(&canon_target).map_err(|_| "file not found".to_string())?;
    if !meta.is_file() {
        return Err("path is not a file".into());
    }
    let size = meta.len();
    // Check both requested and canonical relative path so Windows aliases (`ENV~1`, `server.key.`) and internal symlinks
    // can never bypass sensitive-file or gitignore protection.
    if is_sensitive_file(&clean) || is_sensitive_file(&canon_rel) {
        return Ok(FilePreview { path: canon_rel, text: None, binary: false, sensitive: true, truncated: false, size });
    }
    // Without git nothing is ignored. Inside a repository, a git that cannot tell still refuses.
    let ignored = if is_in_repo(&top) { ignored_set(&top, &[clean.clone(), canon_rel.clone()])? } else { HashSet::new() };
    if ignored.contains(&clean) || ignored.contains(&canon_rel) {
        return Err("file is gitignored".into());
    }
    let limit = max_bytes.max(1);
    let mut file = File::open(&canon_target).map_err(|e| format!("could not read file: {e}"))?;
    let mut buf = Vec::with_capacity((size as usize).min(limit + 1));
    file.by_ref()
        .take((limit + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read file: {e}"))?;
    let truncated = buf.len() > limit;
    if truncated {
        buf.truncate(limit);
    }
    if buf.iter().take(8192).any(|&b| b == 0) {
        return Ok(FilePreview { path: canon_rel, text: None, binary: true, sensitive: false, truncated: false, size });
    }
    let text = match std::str::from_utf8(&buf) {
        Ok(s) => s.to_string(),
        Err(e) if truncated && buf.len().saturating_sub(e.valid_up_to()) <= 3 => {
            std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or_default().to_string()
        }
        Err(_) => {
            return Ok(FilePreview { path: canon_rel, text: None, binary: true, sensitive: false, truncated: false, size });
        }
    };
    Ok(FilePreview { path: canon_rel, text: Some(text), binary: false, sensitive: false, truncated, size })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let g = |args: &[&str]| git(dir, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t")] {
            g(&["config", k, v]);
        }
        std::fs::write(dir.join(".gitignore"), "ignored.log\ntarget/\nlocal-secrets.json\n").unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        g(&["add", ".gitignore", "src/main.rs"]);
        g(&["commit", "-q", "-m", "init"]);
    }

    #[test]
    fn dir_and_tree_respect_gitignore_tag_status_and_protect_sensitive_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        init_repo(&repo);
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/out.bin"), [0u8, 1, 2]).unwrap();
        std::fs::write(repo.join("ignored.log"), "noise").unwrap();
        std::fs::write(repo.join("local-secrets.json"), "{\"k\":\"v\"}").unwrap();
        std::fs::write(repo.join("src/main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=123\n").unwrap();
        std::fs::write(repo.join(".envrc"), "export FOO=bar\n").unwrap();
        std::fs::write(repo.join("server.key"), "PRIVATE\n").unwrap();
        std::fs::write(repo.join("icon.png"), [0x89, 0x50, 0x4E, 0x47, 0x00, 0x01]).unwrap();

        let root = list_repo_dir(&repo, "").unwrap();
        let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
        assert!(!names.contains(&"target") && !names.contains(&"ignored.log") && !names.contains(&".git"), "{names:?}");
        let src = root.iter().find(|e| e.name == "src").unwrap();
        assert!(src.is_dir && src.status == Some(FileStatus::Modified));
        let env = root.iter().find(|e| e.name == ".env").unwrap();
        assert!(env.sensitive);

        // Sensitive variants (.env, .envrc, .key) are hidden without returning text.
        for s in [".env", ".envrc", "server.key"] {
            let p = read_repo_file(&repo, s, 1024).unwrap();
            assert!(p.sensitive && p.text.is_none(), "{s} must be sensitive");
        }
        // Gitignored files cannot be read by name either (M2).
        assert!(read_repo_file(&repo, "local-secrets.json", 1024).is_err());

        let bin_preview = read_repo_file(&repo, "icon.png", 1024).unwrap();
        assert!(bin_preview.binary && bin_preview.text.is_none());

        let src_preview = read_repo_file(&repo, "src/main.rs", 1024).unwrap();
        assert!(src_preview.text.as_deref().unwrap().contains("println!"));

        let tree = list_repo_tree(&repo, "main", 100).unwrap().entries;
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].path, "src/main.rs");
        assert_eq!(tree[0].status, Some(FileStatus::Modified));

        // Traversal, .git, and Windows trailing-dot/space aliases are rejected (B1).
        for bad in ["../outside", ".git/config", ".git./config", "server.key.", "file ", "C:/Windows/win.ini"] {
            assert!(clean_repo_rel_path(bad, false).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn keys_and_the_folders_of_programs_are_sensitive_wherever_they_lie() {
        for hidden in [
            ".credentials.json", "sub/.credentials.json", "credentials", "sub/Credentials", ".pgpass", "prod.env", "deploy/Prod.ENV",
            "id_ed25519", "id_ed25519_sk", "keys/id_ecdsa_sk", ".claude/settings.json", r"sub\.Claude\a.md", ".gemini/a.json",
            ".t3/userdata/a.txt", ".ssh/id_ed25519", ".ssh/config", ".ssh./config", ".aws/config", ".gnupg/a", ".hearth/config.json",
        ] {
            assert!(is_sensitive_file(hidden), "{hidden}");
        }
        for open in [
            "src/main.rs", "environment.md", "env", "src/env.rs", "credentials/mod.rs", "credentials.rs", "id_ed25519.pub", "id_ed25519_sk.pub",
            "task_sk", "claude/a.md", "ssh/a.rs", ".github/workflows/a.yml", ".claude-plugin/a.json",
        ] {
            assert!(!is_sensitive_file(open), "{open}");
        }
    }

    #[test]
    fn a_secret_is_never_read_with_or_without_git() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, plain) = (tmp.path().join("repo"), tmp.path().join("plain"));
        init_repo(&repo);
        for top in [&repo, &plain] {
            for file in [".credentials.json", "prod.env", ".claude/settings.json", ".ssh/id_ed25519"] {
                std::fs::create_dir_all(top.join(file).parent().unwrap()).unwrap();
                std::fs::write(top.join(file), "SECRET\n").unwrap();
                let read = read_repo_file(top, file, 1024).unwrap();
                assert!(read.sensitive && read.text.is_none(), "{file}");
            }
        }
    }

    /// The name that was asked for says nothing; where it leads does.
    #[cfg(windows)]
    #[test]
    fn a_link_to_a_private_folder_does_not_open_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
        std::fs::write(tmp.path().join(".claude/settings.json"), "SECRET\n").unwrap();
        let mut link = std::process::Command::new("cmd.exe");
        link.args(["/C", "mklink", "/J"]).arg(tmp.path().join("plain")).arg(tmp.path().join(".claude"));
        crate::model::hide_console_window(&mut link);
        assert!(link.output().unwrap().status.success());
        let read = read_repo_file(tmp.path(), "plain/settings.json", 1024).unwrap();
        assert_eq!((read.path.as_str(), read.sensitive, read.text), (".claude/settings.json", true, None));
    }

    #[test]
    fn a_folder_without_git_leaves_out_private_and_built_folders() {
        let tmp = tempfile::tempdir().unwrap();
        for folder in [".Claude", ".gemini", ".t3", ".ssh", ".aws", ".gnupg", ".hearth", "node_modules", "target", "src"] {
            for at in [folder.to_string(), format!("app/{folder}")] {
                std::fs::create_dir_all(tmp.path().join(&at)).unwrap();
                std::fs::write(tmp.path().join(at).join("a.txt"), "").unwrap();
            }
        }
        // A project below it that has git.
        std::fs::create_dir_all(tmp.path().join("app/.git")).unwrap();
        std::fs::write(tmp.path().join("app/.git/config"), "").unwrap();
        // A file of that name is no folder.
        std::fs::write(tmp.path().join("app/src/target"), "").unwrap();
        let tree = list_repo_tree(tmp.path(), "", MAX_TREE_ENTRIES).unwrap();
        assert_eq!(tree.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["app/src/a.txt", "app/src/target", "src/a.txt"]);
        assert!(!tree.truncated);
    }

    #[test]
    fn a_folder_without_git_is_looked_through_only_so_far_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("near.txt"), "").unwrap();
        // The folder itself is one of them.
        for i in 1..MAX_NON_GIT_DIRS {
            std::fs::create_dir(tmp.path().join(format!("d{i:04}"))).unwrap();
        }
        let listed = |filter: &str| {
            let tree = list_repo_tree(tmp.path(), filter, MAX_TREE_ENTRIES).unwrap();
            (tree.entries.len(), tree.truncated)
        };
        assert_eq!(listed(""), (1, false));
        std::fs::create_dir(tmp.path().join("one-more")).unwrap();
        assert_eq!(listed(""), (1, true));
        assert_eq!(listed("no such name"), (0, true), "it may be in a folder that was not looked into");
    }

    #[test]
    fn a_folder_without_git_with_too_many_files_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            std::fs::write(tmp.path().join(name), "").unwrap();
        }
        assert_eq!(files_without_git(tmp.path(), 3).0.len(), 3);
        assert!(!files_without_git(tmp.path(), 3).1);
        let (some, more) = files_without_git(tmp.path(), 2);
        assert_eq!((some.len(), more), (2, true));
    }

    /// The first 2,000 names were taken before they were sorted, and nobody was told that more were left out.
    #[test]
    fn a_long_listing_leaves_nothing_out_unsaid() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        for i in 0..2_100 {
            std::fs::write(tmp.path().join(format!("f{i:04}")), "").unwrap();
        }
        let all = list_repo_tree(tmp.path(), "", MAX_TREE_ENTRIES).unwrap();
        assert_eq!((all.entries.len(), all.truncated), (2_102, false));
        assert!(all.entries.iter().any(|e| e.path == "src/main.rs"));
        let some = list_repo_tree(tmp.path(), "", 10).unwrap();
        assert_eq!((some.entries.len(), some.truncated), (10, true));
    }

    #[test]
    fn a_folder_without_git_lists_and_shows_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("notes/old")).unwrap();
        std::fs::write(tmp.path().join("notes/old/a.md"), "hello\n").unwrap();
        std::fs::write(tmp.path().join(".env"), "SECRET=1\n").unwrap();
        let tree = list_repo_tree(tmp.path(), "", MAX_TREE_ENTRIES).unwrap();
        assert_eq!(tree.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), [".env", "notes/old/a.md"]);
        assert_eq!(read_repo_file(tmp.path(), "notes/old/a.md", 100).unwrap().text.as_deref(), Some("hello\n"));
        assert!(read_repo_file(tmp.path(), ".env", 100).unwrap().text.is_none());
        assert!(read_repo_file(tmp.path(), "../x", 100).is_err());
    }
}
