//! Which `bash` `hearth run` starts. On Windows, System32 comes first on PATH, so a bare `bash` is WSL's launcher,
//! not Git Bash: a gate script then runs in Linux, without the Windows tools it expects. A bare `bash` is therefore
//! resolved to Git Bash; WSL's `bash.exe` (System32's or WindowsApps') runs only when its path is given in full. A
//! bare `sh` is left alone: Windows has no `sh` of WSL's, so whatever PATH finds is what was meant.

use std::path::{Path, PathBuf};

/// Where Git for Windows installs by default.
const GIT_DEFAULT_ROOT: &str = r"C:\Program Files\Git";

/// The program `hearth run` starts, and, when it is not the one named, a line saying which it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProgram {
    pub program: String,
    pub note: Option<String>,
}

impl RunProgram {
    fn as_named(command: &str) -> Self {
        Self { program: command.to_string(), note: None }
    }
}

/// Whether `command` is a bare `bash` (no folder, `.exe` optional, any case).
pub fn is_bare_bash(command: &str) -> bool {
    !command.contains(['/', '\\', ':']) && matches!(command.to_ascii_lowercase().as_str(), "bash" | "bash.exe")
}

/// Whether `path` is one of Windows's WSL launchers: a `bash.exe` under `Windows\System32` (or `SysWOW64`,
/// `Sysnative`) or under `WindowsApps`.
pub fn is_wsl_launcher(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    ["\\windows\\system32\\", "\\windows\\syswow64\\", "\\windows\\sysnative\\", "\\windowsapps\\"]
        .iter()
        .any(|dir| p.contains(dir))
}

/// Whether `root` is a Git for Windows folder: it has `git-bash.exe` or `cmd\git.exe`.
fn is_git_root(root: &Path, exists: &dyn Fn(&Path) -> bool) -> bool {
    exists(&root.join("git-bash.exe")) || exists(&root.join("cmd").join("git.exe"))
}

/// Where Git Bash may be, in order: under Git for Windows' default folder, then under the Git folder the `git`
/// found on PATH sits in (`<root>\cmd\git.exe`, `<root>\bin\git.exe` or `<root>\mingw64\bin\git.exe`). A folder
/// counts only if it is confirmed a Git root (it has `git-bash.exe` or `cmd\git.exe`), so a shim such as Scoop's
/// `shims\git.exe` leads nowhere. Each root offers `bin\bash.exe`, then `usr\bin\bash.exe`.
pub fn git_bash_candidates(
    default_root: Option<&Path>,
    git_exe: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = default_root.map(Path::to_path_buf).into_iter().collect();
    let git_dir = git_exe.and_then(Path::parent);
    // <root>\cmd\git.exe or <root>\bin\git.exe.
    roots.extend(git_dir.and_then(Path::parent).map(Path::to_path_buf));
    // <root>\mingw64\bin\git.exe.
    if let Some(dir) = git_dir.filter(|d| d.ends_with(Path::new("mingw64").join("bin"))) {
        roots.extend(dir.parent().and_then(Path::parent).map(Path::to_path_buf));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for root in roots.iter().filter(|r| is_git_root(r, exists)) {
        for candidate in [root.join("bin").join("bash.exe"), root.join("usr").join("bin").join("bash.exe")] {
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

/// What `hearth run` starts for `command`, given the Git Bash candidates and a way to test that a file exists. A
/// bare `bash` becomes the first candidate that exists and is not a WSL launcher, or an error saying to name the
/// shell in full; anything else runs as named.
pub fn resolve_with(command: &str, candidates: &[PathBuf], exists: &dyn Fn(&Path) -> bool) -> Result<RunProgram, String> {
    if !is_bare_bash(command) {
        return Ok(RunProgram::as_named(command));
    }
    match candidates.iter().find(|c| !is_wsl_launcher(c) && exists(c)) {
        Some(path) => {
            let program = path.to_string_lossy().to_string();
            let note = format!("`{command}` runs as Git Bash: {program}");
            Ok(RunProgram { program, note: Some(note) })
        }
        None => {
            let looked = if candidates.is_empty() {
                "no Git for Windows folder was found".to_string()
            } else {
                let listed: Vec<String> = candidates.iter().map(|c| c.display().to_string()).collect();
                format!("none of {} exists", listed.join(", "))
            };
            Err(format!(
                "`{command}` would start WSL's bash (System32 comes first on PATH), and Git Bash was not found: {looked}. \
                 Name the bash to use in full, e.g. \"C:/Program Files/Git/bin/bash.exe\""
            ))
        }
    }
}

/// What `hearth run` starts for `command` on this machine. Only Windows resolves a bare `bash`; elsewhere the
/// command runs as named.
pub fn resolve_run_program(command: &str) -> Result<RunProgram, String> {
    if !cfg!(windows) || !is_bare_bash(command) {
        return Ok(RunProgram::as_named(command));
    }
    let git = crate::config::resolve_binary("git").map(PathBuf::from);
    let is_file = |p: &Path| p.is_file();
    let candidates = git_bash_candidates(Some(Path::new(GIT_DEFAULT_ROOT)), git.as_deref(), &is_file);
    resolve_with(command, &candidates, &is_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    /// A file system that has exactly these files.
    fn only(files: &[&str]) -> impl Fn(&Path) -> bool {
        let files: Vec<PathBuf> = files.iter().map(|f| p(f)).collect();
        move |path: &Path| files.iter().any(|f| f == path)
    }

    #[test]
    fn only_a_bare_bash_is_resolved_and_sh_is_left_alone() {
        for bare in ["bash", "BASH", "bash.exe", "Bash.EXE"] {
            assert!(is_bare_bash(bare), "{bare}");
        }
        for named in [
            "sh",
            "sh.exe",
            "C:/Windows/System32/bash.exe",
            r"C:\Program Files\Git\bin\bash.exe",
            "./bash",
            "bin/bash",
            "zsh",
            "bashful",
            "cargo",
            "",
        ] {
            assert!(!is_bare_bash(named), "{named}");
        }
        let fs = only(&[r"C:\Program Files\Git\bin\bash.exe"]);
        let candidates = vec![p(r"C:\Program Files\Git\bin\bash.exe")];
        assert_eq!(resolve_with("sh", &candidates, &fs).unwrap(), RunProgram { program: "sh".into(), note: None });
    }

    #[test]
    fn wsl_launchers_are_recognised_whatever_the_slashes_and_case() {
        assert!(is_wsl_launcher(&p(r"C:\Windows\System32\bash.exe")));
        assert!(is_wsl_launcher(&p("c:/WINDOWS/system32/bash.exe")));
        assert!(is_wsl_launcher(&p(r"C:\Windows\Sysnative\bash.exe")));
        assert!(is_wsl_launcher(&p(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe")));
        assert!(!is_wsl_launcher(&p(r"C:\Program Files\Git\bin\bash.exe")));
        assert!(!is_wsl_launcher(&p(r"D:\tools\git\bin\bash.exe")));
    }

    #[test]
    fn a_wsl_launcher_is_never_picked_for_a_bare_bash_even_as_a_candidate() {
        let candidates = vec![p(r"C:\Windows\System32\bash.exe"), p(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe")];
        let fs = only(&[r"C:\Windows\System32\bash.exe", r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe"]);
        let err = resolve_with("bash", &candidates, &fs).unwrap_err();
        assert!(err.contains("WSL's bash") && err.contains("Name the bash to use in full"), "{err}");
    }

    #[test]
    fn a_shell_named_in_full_runs_as_named_wsl_included() {
        let candidates = vec![p(r"C:\Program Files\Git\bin\bash.exe")];
        let fs = only(&[r"C:\Program Files\Git\bin\bash.exe"]);
        for named in [r"C:\Windows\System32\bash.exe", "C:/Program Files/Git/usr/bin/bash.exe", "cargo"] {
            assert_eq!(resolve_with(named, &candidates, &fs).unwrap(), RunProgram { program: named.into(), note: None });
        }
    }

    #[test]
    fn with_no_git_folder_a_bare_bash_is_refused_not_left_to_wsl() {
        let err = resolve_with("bash", &[], &only(&[])).unwrap_err();
        assert!(err.contains("no Git for Windows folder was found"), "{err}");
    }

    #[test]
    fn off_windows_or_for_anything_else_the_command_runs_as_named() {
        if !cfg!(windows) {
            assert_eq!(resolve_run_program("bash").unwrap().program, "bash");
        }
        assert_eq!(resolve_run_program("cargo").unwrap(), RunProgram { program: "cargo".into(), note: None });
        assert_eq!(resolve_run_program("sh").unwrap(), RunProgram { program: "sh".into(), note: None });
    }

    // Windows paths: these read `\` as a separator only on Windows.

    #[cfg(windows)]
    #[test]
    fn the_default_folder_comes_first_when_it_is_a_git_root() {
        let fs = only(&[
            r"C:\Program Files\Git\git-bash.exe",
            r"C:\Program Files\Git\bin\bash.exe",
            r"D:\tools\git\cmd\git.exe",
            r"D:\tools\git\bin\bash.exe",
            r"C:\Windows\System32\bash.exe",
        ]);
        let candidates = git_bash_candidates(Some(&p(r"C:\Program Files\Git")), Some(&p(r"D:\tools\git\cmd\git.exe")), &fs);
        assert_eq!(
            candidates,
            vec![
                p(r"C:\Program Files\Git\bin\bash.exe"),
                p(r"C:\Program Files\Git\usr\bin\bash.exe"),
                p(r"D:\tools\git\bin\bash.exe"),
                p(r"D:\tools\git\usr\bin\bash.exe"),
            ]
        );
        let got = resolve_with("bash", &candidates, &fs).unwrap();
        assert_eq!(got.program, r"C:\Program Files\Git\bin\bash.exe");
        assert_eq!(got.note.as_deref(), Some(r"`bash` runs as Git Bash: C:\Program Files\Git\bin\bash.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn a_portable_git_in_tools_is_found_by_its_cmd_git() {
        // D:\tools\git\cmd\git.exe on PATH, no install under Program Files; only usr\bin has bash.
        let fs = only(&[r"D:\tools\git\cmd\git.exe", r"D:\tools\git\usr\bin\bash.exe"]);
        let candidates = git_bash_candidates(Some(&p(r"C:\Program Files\Git")), Some(&p(r"D:\tools\git\cmd\git.exe")), &fs);
        assert_eq!(candidates, vec![p(r"D:\tools\git\bin\bash.exe"), p(r"D:\tools\git\usr\bin\bash.exe")]);
        assert_eq!(resolve_with("bash.exe", &candidates, &fs).unwrap().program, r"D:\tools\git\usr\bin\bash.exe");
    }

    #[cfg(windows)]
    #[test]
    fn a_git_in_mingw64_bin_leads_to_its_root() {
        let fs = only(&[r"E:\Git\git-bash.exe", r"E:\Git\bin\bash.exe"]);
        let candidates = git_bash_candidates(None, Some(&p(r"E:\Git\mingw64\bin\git.exe")), &fs);
        assert_eq!(candidates, vec![p(r"E:\Git\bin\bash.exe"), p(r"E:\Git\usr\bin\bash.exe")]);
    }

    #[cfg(windows)]
    #[test]
    fn a_scoop_shim_is_not_taken_for_a_git_root() {
        // Scoop puts a shim in ~\scoop\shims; its parent is no Git root, and the folder above it is never guessed.
        let shim = r"C:\Users\me\scoop\shims\git.exe";
        let fs = only(&[shim, r"C:\Users\me\scoop\bin\bash.exe", r"C:\Users\bin\bash.exe", r"C:\Windows\System32\bash.exe"]);
        let candidates = git_bash_candidates(Some(&p(r"C:\Program Files\Git")), Some(&p(shim)), &fs);
        assert!(candidates.is_empty(), "{candidates:?}");
        let err = resolve_with("bash", &candidates, &fs).unwrap_err();
        assert!(err.contains("no Git for Windows folder was found"), "{err}");
        // Scoop's real Git folder, once found, is a root like any other.
        let app = r"C:\Users\me\scoop\apps\git\current";
        let fs = only(&[r"C:\Users\me\scoop\apps\git\current\git-bash.exe", r"C:\Users\me\scoop\apps\git\current\bin\bash.exe"]);
        let candidates = git_bash_candidates(None, Some(&p(&format!(r"{app}\cmd\git.exe"))), &fs);
        assert_eq!(resolve_with("bash", &candidates, &fs).unwrap().program, format!(r"{app}\bin\bash.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_with_a_bash_but_no_git_is_not_a_root() {
        let fs = only(&[r"C:\Program Files\Git\bin\bash.exe"]);
        assert!(git_bash_candidates(Some(&p(r"C:\Program Files\Git")), None, &fs).is_empty());
    }
}
