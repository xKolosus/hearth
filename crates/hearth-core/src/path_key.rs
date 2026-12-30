//! One way to compare paths: the artifacts index, its privacy flag and the gateway's project allow-list all use it,
//! so a file reached through `..`, a junction, a symlink or another letter case is still the same file and still
//! inside the same project.

use crate::machine::MachineProject;
use std::path::{Component, Path, PathBuf, Prefix};

/// `.` dropped and `..` applied without touching the disk. A `..` above the root is dropped.
pub fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out: Vec<Component<'_>> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(c),
            },
            other => out.push(other),
        }
    }
    out.iter().map(|c| c.as_os_str()).collect()
}

/// `\\?\C:\x` becomes `C:\x` and `\\?\UNC\host\share` becomes `\\host\share`; anything else is unchanged.
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    p
}

/// The file's real path: `..` resolved, then links, junctions and Windows 8.3 short names followed when it exists
/// (`fs::canonicalize`), without the `\\?\` prefix. When a path does not exist yet (or was deleted), its longest
/// existing ancestor is canonicalized and the remaining tail is kept.
pub fn canonical_path(p: &Path) -> PathBuf {
    let lexical = lexical_normalize(p);
    if let Ok(real) = std::fs::canonicalize(&lexical) {
        return strip_verbatim(real);
    }
    if !lexical.is_absolute() {
        return lexical;
    }
    let mut cur = lexical.as_path();
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    while let Some(name) = cur.file_name() {
        let Some(parent) = cur.parent().filter(|p| !p.as_os_str().is_empty()) else {
            break;
        };
        tail.push(name);
        cur = parent;
        if let Ok(real) = std::fs::canonicalize(cur) {
            let mut out = strip_verbatim(real);
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
    }
    lexical
}

/// A path as comparable components: `.` dropped, `..` applied, a drive prefix as `c:` (plain or `\\?\`), and case
/// folded (Unicode) on Windows. Empty for an empty path.
pub fn path_parts(p: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(pre) => {
                let t = match pre.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", (d as char).to_ascii_lowercase()),
                    _ => fold(&pre.as_os_str().to_string_lossy()),
                };
                out.push(t);
            }
            other => out.push(fold(&other.as_os_str().to_string_lossy())),
        }
    }
    out
}

fn fold(t: &str) -> String {
    if cfg!(windows) {
        t.to_lowercase()
    } else {
        t.to_string()
    }
}

/// True when `dir` is `root` or inside it, by whole components (never a string prefix).
pub fn is_within(dir: &[String], root: &[String]) -> bool {
    !root.is_empty() && dir.starts_with(root)
}

/// The project whose folder holds `path` (whole components; the longest project path wins). Projects with no path
/// never match. Both sides are compared as given: callers that can, pass canonical paths
/// ([`canonical_project_parts`]).
pub fn project_for_path<'a>(path: &Path, projects: &'a [MachineProject]) -> Option<&'a MachineProject> {
    let dir = path_parts(path);
    projects
        .iter()
        .filter(|p| !p.path.trim().is_empty())
        .filter_map(|p| {
            let pp = path_parts(Path::new(p.path.trim()));
            is_within(&dir, &pp).then_some((pp.len(), p))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

/// Each project's folder as canonical components, for many lookups in one pass.
pub fn canonical_project_parts(projects: &[MachineProject]) -> Vec<(Vec<String>, &MachineProject)> {
    projects
        .iter()
        .filter(|p| !p.path.trim().is_empty())
        .map(|p| (path_parts(&canonical_path(Path::new(p.path.trim()))), p))
        .filter(|(pp, _)| !pp.is_empty())
        .collect()
}

/// [`project_for_path`] against precomputed [`canonical_project_parts`].
pub fn project_in<'a>(parts: &[String], projects: &[(Vec<String>, &'a MachineProject)]) -> Option<&'a MachineProject> {
    projects.iter().filter(|(pp, _)| is_within(parts, pp)).max_by_key(|(pp, _)| pp.len()).map(|(_, p)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proj(path: &str, private: bool) -> MachineProject {
        MachineProject { path: path.into(), private, ..MachineProject::default() }
    }

    #[test]
    fn dot_dot_is_applied_and_whole_components_match() {
        let projects = [proj("/code/app", false), proj("/code/vault", true), proj("/code/app/inner", false)];
        let hit = |p: &str| project_for_path(Path::new(p), &projects).map(|p| p.display_name());
        assert_eq!(hit("/code/app/../vault/x.md").as_deref(), Some("vault"));
        assert_eq!(hit("/code/app/inner/y.md").as_deref(), Some("inner"));
        assert_eq!(hit("/code/application/y.md"), None, "a string prefix is not a folder");
        assert_eq!(hit("/elsewhere/z.md"), None);
        assert_eq!(lexical_normalize(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(lexical_normalize(Path::new("/../a")), PathBuf::from("/a"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_case_drive_and_verbatim_forms_are_one_path() {
        let projects = [proj(r"D:\Code\Vault", true)];
        for p in [r"d:\code\VAULT\Plan.md", r"\\?\D:\code\vault\plan.md", r"D:\code\app\..\Vault\plan.md"] {
            assert!(project_for_path(Path::new(p), &projects).is_some_and(|p| p.private), "{p}");
        }
        assert_eq!(path_parts(Path::new(r"D:\ÄB")), path_parts(Path::new(r"d:\äb")), "Unicode case folding");
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\C:\x")), PathBuf::from(r"C:\x"));
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\UNC\h\s\x")), PathBuf::from(r"\\h\s\x"));
    }

    #[test]
    fn canonical_path_resolves_existing_ancestor_for_missing_leaf() {
        let dir = tempfile::tempdir().unwrap();
        let real_root = canonical_path(dir.path());
        let missing = dir.path().join("missing_dir").join("deleted.txt");
        assert_eq!(canonical_path(&missing), real_root.join("missing_dir").join("deleted.txt"));
        #[cfg(windows)]
        assert_eq!(path_parts(&canonical_path(Path::new("/code/shop"))), path_parts(Path::new("/code/shop")));
    }
}
