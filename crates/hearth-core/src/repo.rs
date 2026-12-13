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
        // Parrots-specific lookdev asset prefixes (e.g. p1_tree, k3_alley, v1_parked, f1_hatch, e3_roofs)
        if lower.contains("moncada")
            || lower.contains("panot")
            || lower.contains("chelva")
            || lower.contains("p1_tree")
            || lower.contains("p2_street")
            || lower.contains("p3_facade")
            || lower.contains("v1_parked")
            || lower.contains("k1b_street")
            || lower.contains("k3_alley")
            || lower.contains("k3b_alley")
            || lower.contains("k5_evening")
            || lower.contains("u1_title")
            || lower.contains("c2-cloth")
            || lower.contains("f1_hatch")
            || lower.contains("f2_saloon")
            || lower.contains("f3_crossover")
            || lower.contains("f4_van")
            || lower.contains("e3_roofs")
            || lower.contains("e5_chelva")
            || lower.contains("t1_plane")
            || lower.contains("x1_plaster")
            || lower.contains("x2_plinth")
        {
            if known.iter().any(|r| r.name == "parrots") {
                return "parrots".to_string();
            }
        }
        // Historical codename `relay` -> `hearth`
        if (lower.contains("/code/relay") || lower.contains("crates/relay"))
            && known.iter().any(|r| r.name == "hearth")
        {
            return "hearth".to_string();
        }
    }

    "(unassigned)".to_string()
}

pub fn normalize_path_key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Decode Claude Code's encoded project directory name (e.g. `D--code-lore` -> `D:\code\lore`).
pub fn decode_claude_project_dir(encoded: &str) -> Option<PathBuf> {
    if encoded.len() >= 3 && encoded.as_bytes()[0].is_ascii_alphabetic() && &encoded[1..3] == "--" {
        let drive = encoded.as_bytes()[0] as char;
        let rest = &encoded[3..];
        // Best-effort reconstruction; callers prefer the explicit `cwd` field inside JSONL when present.
        let path = format!("{drive}:\\{}", rest.replace('-', "\\"));
        return Some(PathBuf::from(path));
    }
    None
}
