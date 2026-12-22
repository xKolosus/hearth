//! Which `bash` `hearth run` starts. On Windows, System32 comes first on PATH, so a bare `bash` is WSL's launcher,
//! not Git Bash: a gate script then runs in Linux, without the Windows tools it expects. A bare `bash` is therefore
//! resolved to Git Bash; WSL's `bash.exe` (System32's or WindowsApps') runs only when its path is given in full. A
//! bare `sh` is left alone: Windows has no `sh` of WSL's, so whatever PATH finds is what was meant.
//!
//! Windows starts only `.exe` files by their short name, where a shell also finds `forge.cmd` or `gradlew.bat`: those
//! are looked up here as a shell would, and a name found nowhere is refused before anything waits in the queue.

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

/// The endings a shell tries for a name without one, in Windows' own order (PATHEXT).
const ENDINGS: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];

/// What `command` starts on Windows, looking in `dirs` in order as a shell does: the first folder that has it wins. An
/// `.exe` runs as named. A bare name found in none of them is an error.
pub fn resolve_in(command: &str, dirs: &[PathBuf], exists: &dyn Fn(&Path) -> bool) -> Result<RunProgram, String> {
    let bare = !command.contains(['/', '\\', ':']);
    let ended = command.rsplit(['/', '\\']).next().is_some_and(|name| name.contains('.'));
    let endings: &[&str] = if ended { &[""] } else { &ENDINGS };
    let here = [PathBuf::new()];
    for dir in if bare { dirs } else { &here[..] } {
        for ending in endings {
            let file = dir.join(format!("{command}{ending}"));
            if !exists(&file) {
                continue;
            }
            if ended || *ending == ".exe" {
                return Ok(RunProgram::as_named(command));
            }
            let program = file.to_string_lossy().replace('/', "\\");
            let note = format!("`{command}` runs as {program}");
            return Ok(RunProgram { program, note: Some(note) });
        }
    }
    if bare {
        return Err(format!(
            "`{command}` is not on PATH, so nothing was queued. Name it in full, or add its folder to PATH."
        ));
    }
    Ok(RunProgram::as_named(command))
}

/// Where Windows looks for a program: PATH, and the folders it adds by itself.
fn program_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)));
    if let Some(root) = std::env::var_os("SystemRoot").map(PathBuf::from) {
        dirs.extend([root.join("System32"), root]);
    }
    dirs
}

/// What `hearth run` starts for `command` on this machine. Only Windows resolves a name; elsewhere the command runs as
/// named.
pub fn resolve_run_program(command: &str) -> Result<RunProgram, String> {
    if !cfg!(windows) {
        return Ok(RunProgram::as_named(command));
    }
    if !is_bare_bash(command) {
        // A Store app's alias (winget, python) is a link that cannot be followed, but it starts.
        let there = |p: &Path| p.is_file() || p.symlink_metadata().is_ok_and(|m| !m.is_dir());
        return resolve_in(command, &program_dirs(), &there);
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
        let named: &[&str] = if cfg!(windows) { &["cmd", "cmd.exe"] } else { &["bash", "cargo", "sh"] };
        for command in named {
            assert_eq!(resolve_run_program(command).unwrap(), RunProgram::as_named(command));
        }
    }

    // Windows paths: these read `\` as a separator only on Windows.

    #[cfg(windows)]
    #[test]
    fn a_short_name_finds_a_cmd_or_bat_as_a_shell_does() {
        let dirs = [p(r"C:\one"), p(r"C:\two")];
        let fs = only(&[r"C:\one\forge.cmd", r"C:\two\forge.exe", r"C:\two\node.exe", r"C:\two\node.cmd", r"C:\two\mode.com"]);
        let program = |command: &str| resolve_in(command, &dirs, &fs).map(|r| r.program);
        assert_eq!(program("forge").as_deref(), Ok(r"C:\one\forge.cmd"), "the first folder wins");
        assert_eq!(program("forge.cmd").as_deref(), Ok("forge.cmd"));
        assert_eq!(program("node").as_deref(), Ok("node"), "an .exe comes before a .cmd");
        assert_eq!(program("mode").as_deref(), Ok(r"C:\two\mode.com"));
        assert!(resolve_in("forge", &dirs, &fs).unwrap().note.unwrap().contains("forge.cmd"));
        let missing = program("frge").unwrap_err();
        assert!(missing.contains("`frge` is not on PATH") && missing.contains("nothing was queued"), "{missing}");

        // Named with its folder: only its ending is looked for, and what is not found is left for Windows to refuse.
        let fs = only(&["tools/gradlew.bat"]);
        assert_eq!(resolve_in("tools/gradlew", &dirs, &fs).unwrap().program, r"tools\gradlew.bat");
        assert_eq!(resolve_in("tools/other", &dirs, &fs).unwrap(), RunProgram::as_named("tools/other"));
    }

    #[cfg(windows)]
    #[test]
    fn a_cmd_found_by_its_short_name_starts_and_its_exit_code_comes_back() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("made-up-tool.cmd"), "@if \"%~1\"==\"two words\" exit /b 3\r\n@exit /b 4\r\n").unwrap();
        let found = resolve_in("made-up-tool", &[dir.path().to_path_buf()], &|f| f.is_file()).unwrap();
        let status = std::process::Command::new(&found.program).arg("two words").status().unwrap();
        assert_eq!(status.code(), Some(3), "started, with its argument whole");
    }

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
