use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct KnownRepo {
    pub name: String,
    pub path: PathBuf,
    pub remote: Option<String>,
}

/// Discover git repositories in the configured code roots.
/// Worktrees that share a canonical repo prefix (e.g. `hyperpane-engine-sky`) map back
/// to their base repo if the base repo exists, while direct checkouts appear as first-class repos.
pub fn discover_repos(code_roots: &[PathBuf]) -> Vec<KnownRepo> {
    let mut by_name: BTreeMap<String, KnownRepo> = BTreeMap::new();
    for root in code_roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let git_marker = path.join(".git");
            if !git_marker.exists() {
                continue;
            }
            // Skip worktrees (where `.git` is a file pointing to another repo's `.git/worktrees/...`)
            // so the sidebar stays clean with primary repositories.
            if git_marker.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let remote = read_origin_remote(&git_marker);
            by_name.entry(name.clone()).or_insert_with(|| KnownRepo {
                name,
                path,
                remote,
            });
        }
    }
    by_name.into_values().collect()
}

/// The main folder of the repository `dir` is in: the same one from every worktree and every folder of it. `None`
/// outside a repository. Reads git's own files, so no git is started.
pub fn main_folder(dir: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let dir = crate::path_key::canonical_path(&dir);
    let top = dir.ancestors().find(|d| d.join(".git").exists())?;
    let marker = top.join(".git");
    if marker.is_dir() {
        return Some(top.to_path_buf());
    }
    // A worktree's `.git` is a file naming its own git folder, whose `commondir` names the repository's. A submodule's
    // has no `commondir`: it is a repository of its own.
    let own = std::fs::read_to_string(&marker).ok()?;
    let own = top.join(own.trim().strip_prefix("gitdir:")?.trim());
    let Ok(common) = std::fs::read_to_string(own.join("commondir")) else { return Some(top.to_path_buf()) };
    let common = crate::path_key::canonical_path(&own.join(common.trim()));
    if common.file_name().is_some_and(|n| n == ".git") {
        common.parent().map(Path::to_path_buf)
    } else {
        Some(common)
    }
}

fn read_origin_remote(git_dir: &Path) -> Option<String> {
    let cfg = std::fs::read_to_string(git_dir.join("config")).ok()?;
    let mut in_origin = false;
    for line in cfg.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_origin = trimmed.eq_ignore_ascii_case("[remote \"origin\"]");
            continue;
        }
        if in_origin {
            if let Some(rest) = trimmed.strip_prefix("url") {
                if let Some(val) = rest.trim_start().strip_prefix('=') {
                    return Some(val.trim().to_string());
                }
            }
        }
    }
    None
}

/// What stands for the project of a session that has none Hearth can tell.
const NO_PROJECT: &str = "(unassigned)";

/// The project of a session read before as one of `before`: that one while it is known, else a known one found now (a
/// worktree's project), else what it was called.
pub fn settled_repo_name(before: Option<String>, cwd: Option<&Path>, hint_text: Option<&str>, known: &[KnownRepo]) -> String {
    let is_known = |name: &str| known.iter().any(|r| r.name == name);
    match before.filter(|r| !r.is_empty() && r != NO_PROJECT) {
        Some(name) if is_known(&name) || cwd.is_none() => name,
        Some(name) => Some(resolve_repo_name(cwd, None, known)).filter(|n| is_known(n)).unwrap_or(name),
        None => resolve_repo_name(cwd, hint_text, known),
    }
}

/// Map a working directory, encoded path, or prompt hint to one of the known repos.
pub fn resolve_repo_name(
    cwd: Option<&Path>,
    hint_text: Option<&str>,
    known: &[KnownRepo],
) -> String {
    if let Some(dir) = cwd {
        let dir_norm = normalize_path_key(dir);
        // Longest prefix match against known repo paths first
        let mut best: Option<(&str, usize)> = None;
        for repo in known {
            let repo_norm = normalize_path_key(&repo.path);
            if dir_norm == repo_norm
                || dir_norm.starts_with(&format!("{repo_norm}/"))
                || dir_norm.starts_with(&format!("{repo_norm}-"))
            {
                let len = repo_norm.len();
                if best.map(|(_, l)| len > l).unwrap_or(true) {
                    best = Some((repo.name.as_str(), len));
                }
            }
        }
        if let Some((name, _)) = best {
            return name.to_string();
        }
        // A worktree lies outside its repository (Hearth's, T3 Code's and Orca's do): it belongs to that project.
        if let Some(main) = main_folder(dir) {
            let main_norm = normalize_path_key(&main);
            if let Some(repo) = known.iter().find(|r| normalize_path_key(&r.path) == main_norm) {
                return repo.name.clone();
            }
            if let Some(name) = main.file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
        if let Some(leaf) = dir.file_name().and_then(|n| n.to_str()) {
            // Check if a worktree leaf starts with `<repo>-`
            let leaf_low = leaf.to_ascii_lowercase();
            let mut best_prefix: Option<(&str, usize)> = None;
            for repo in known {
                let rn = repo.name.to_ascii_lowercase();
                if leaf_low == rn || leaf_low.starts_with(&format!("{rn}-")) {
                    if best_prefix.map(|(_, l)| rn.len() > l).unwrap_or(true) {
                        best_prefix = Some((repo.name.as_str(), rn.len()));
                    }
                }
            }
            if let Some((name, _)) = best_prefix {
                return name.to_string();
            }
            if !leaf.is_empty() {
                return leaf.to_string();
            }
        }
    }

    if let Some(text) = hint_text {
        let lower = text.to_ascii_lowercase().replace('\\', "/");
        // Check explicit path mentions like `d:/code/<repo>` first
        for repo in known {
            let pat = format!("/{}", repo.name.to_ascii_lowercase());
            if lower.contains(&format!("{pat}/"))
                || lower.contains(&format!("code{pat}"))
                || lower.contains(&format!("tools{pat}"))
            {
                return repo.name.clone();
            }
        }
        // Check distinct repo name mentions
        let mut best: Option<(&str, usize)> = None;
        for repo in known {
            let rn = repo.name.to_ascii_lowercase();
            if rn.len() >= 4 && lower.contains(&rn) {
                if best.map(|(_, l)| rn.len() > l).unwrap_or(true) {
                    best = Some((repo.name.as_str(), rn.len()));
                }
            }
        }
        if let Some((name, _)) = best {
            return name.to_string();
        }
        // Historical codename `relay` -> `hearth`
        if (lower.contains("/code/relay") || lower.contains("crates/relay"))
            && known.iter().any(|r| r.name == "hearth")
        {
            return "hearth".to_string();
        }
    }

    NO_PROJECT.to_string()
}

pub fn normalize_path_key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Decode Claude Code's encoded project directory name (e.g. `D--code-lore` -> `D:\code\lore`).
pub fn decode_claude_project_dir(encoded: &str) -> Option<PathBuf> {
    if encoded.len() >= 3 && encoded.as_bytes()[0].is_ascii_alphabetic() && encoded.get(1..3) == Some("--") {
        let drive = encoded.as_bytes()[0] as char;
        let rest = &encoded[3..];
        // Best-effort reconstruction; callers prefer the explicit `cwd` field inside JSONL when present.
        let path = format!("{drive}:\\{}", rest.replace('-', "\\"));
        return Some(PathBuf::from(path));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn any_folder_name_among_claudes_projects_can_be_read() {
        assert_eq!(decode_claude_project_dir("a-\u{20ac}uro"), None);
        assert_eq!(decode_claude_project_dir("D--code-lore"), Some(PathBuf::from("D:\\code\\lore")));
    }

    #[test]
    fn every_worktree_and_folder_of_a_repository_leads_to_its_main_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = crate::path_key::canonical_path(tmp.path());
        let main = root.join("shop");
        let own = main.join(".git").join("worktrees").join("till");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(main.join("src")).unwrap();
        fs::write(own.join("commondir"), "../..\n").unwrap();
        let tree = root.join("elsewhere").join("till");
        fs::create_dir_all(tree.join("src")).unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        for dir in [main.clone(), main.join("src"), tree.clone(), tree.join("src")] {
            assert_eq!(main_folder(&dir), Some(main.clone()), "{}", dir.display());
        }
        // A submodule is a repository of its own.
        let module = main.join("engine");
        fs::create_dir_all(main.join(".git").join("modules").join("engine")).unwrap();
        fs::create_dir_all(&module).unwrap();
        fs::write(module.join(".git"), "gitdir: ../.git/modules/engine\n").unwrap();
        assert_eq!(main_folder(&module), Some(module.clone()));

        // A session in a worktree is one of its project's, wherever another app put the worktree.
        let known = [KnownRepo { name: "shop".into(), path: main.clone(), remote: None }];
        assert_eq!(resolve_repo_name(Some(&tree), None, &known), "shop");
        assert_eq!(resolve_repo_name(Some(&tree.join("src")), None, &[]), "shop", "also of one that is not listed");
        // One read before under the worktree's own name moves there; what it is called stays once the folder is gone.
        let settled = |before: &str, dir: &Path| settled_repo_name(Some(before.into()), Some(dir), None, &known);
        assert_eq!(settled("till", &tree), "shop");
        assert_eq!(settled("t3-68dd", &root.join("gone")), "t3-68dd");
        assert_eq!(settled("shop", &root.join("gone")), "shop");
    }
}
