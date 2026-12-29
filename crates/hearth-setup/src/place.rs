//! Everything an install touches, in one struct: folders, registry keys, and the programs it starts. The real one is
//! [`Place::real`]; the tests build theirs from a temp folder and a throwaway registry key, so they run the whole
//! install without going near the person's own.

use crate::win;
use hearth_core::config::resolve_binary;
use hearth_core::HearthPaths;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Claude Code and agy answer in a second or two; one that hangs must not hold the installer.
const COMMAND_LIMIT: Duration = Duration::from_secs(30);
/// Hearth's window takes a tenth of a second; a slow PC gets this long before the installer closes anyway.
const SHOWN_WITHIN: Duration = Duration::from_secs(8);

/// Programs started and Windows told. Behind a trait so that a test can write down what would have been run.
pub trait Outside: Send + Sync {
    /// Runs `program` hidden and waits for it; an error holds what it said.
    fn run(&self, program: &Path, args: &[&str]) -> Result<(), String>;
    /// Starts `program` hidden and leaves it running.
    fn start(&self, program: &Path, args: &[&str]) -> Result<(), String>;
    /// Starts a program that has a window and waits until that is there, a few seconds at most.
    fn show(&self, program: &Path) -> Result<(), String>;
    /// Tells open programs that the user's environment changed, so new terminals see the new PATH.
    fn environment_changed(&self);
}

pub struct Place {
    /// Where Hearth goes unless another folder is chosen.
    pub folder: PathBuf,
    /// The user's Start menu, its "Programs" folder.
    pub start_menu: PathBuf,
    /// Registry keys under HKCU: what starts at sign-in, Hearth's Installed apps entry, and the user's environment.
    pub run_key: String,
    pub uninstall_key: String,
    pub environment_key: String,
    /// Hearth's own data and where the agents keep their sessions.
    pub paths: HearthPaths,
    pub claude: Option<PathBuf>,
    pub agy: Option<PathBuf>,
    pub outside: Box<dyn Outside>,
}

impl Place {
    /// This user's Windows.
    pub fn real() -> Result<Place, String> {
        assert!(!cfg!(test), "a test must never touch the person's own Windows");
        let find = |names: &[&str]| names.iter().find_map(|n| resolve_binary(n)).map(PathBuf::from);
        Ok(Place {
            folder: win::user_programs()?.join("Hearth"),
            start_menu: win::start_menu()?,
            run_key: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            uninstall_key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Hearth".into(),
            environment_key: "Environment".into(),
            paths: HearthPaths::discover(),
            claude: find(&["claude.exe", "claude.cmd"]),
            agy: find(&["agy.exe", "agy.cmd"]),
            outside: Box::new(System),
        })
    }

    /// Where Hearth is now, as Installed apps has it.
    pub fn installed_folder(&self) -> PathBuf {
        crate::install::installed(self).map_or_else(|| self.folder.clone(), |i| i.folder)
    }

    pub fn shortcut(&self) -> PathBuf {
        self.start_menu.join("Hearth.lnk")
    }
}

struct System;

impl Outside for System {
    fn run(&self, program: &Path, args: &[&str]) -> Result<(), String> {
        let name = program.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let mut child = hidden(program, args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{name}: {e}"))?;
        let until = Instant::now() + COMMAND_LIMIT;
        while child.try_wait().map_err(|e| format!("{name}: {e}"))?.is_none() {
            if Instant::now() >= until {
                let _ = child.kill();
                return Err(format!("{name} did not answer"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let out = child.wait_with_output().map_err(|e| format!("{name}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let said = [out.stderr, out.stdout].iter().map(|o| String::from_utf8_lossy(o).trim().to_string()).find(|s| !s.is_empty());
        Err(format!("{name}: {}", said.as_deref().and_then(|s| s.lines().next()).unwrap_or("it failed")))
    }

    fn start(&self, program: &Path, args: &[&str]) -> Result<(), String> {
        leave_running(command(program, args)).map(drop).map_err(|e| format!("Could not start {}: {e}", program.display()))
    }

    /// Windows lets a new window come to the front only while the one that started it is there: closed too soon, whatever
    /// lay behind it came forward instead, and covered Hearth.
    fn show(&self, program: &Path) -> Result<(), String> {
        let mut child = leave_running(command(program, &[])).map_err(|e| format!("Could not start {}: {e}", program.display()))?;
        win::let_come_forward(child.id());
        let deadline = Instant::now() + SHOWN_WITHIN;
        while Instant::now() < deadline && !crate::running::has_window(child.id()) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    }

    fn environment_changed(&self) {
        win::environment_changed();
    }
}

/// One that outlives the installer: in its own folder, with nowhere to write.
fn command(program: &Path, args: &[&str]) -> Command {
    let mut cmd = hidden(program, args);
    if let Some(dir) = program.parent() {
        cmd.current_dir(dir);
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Starts one that outlives the installer, as far apart from it as Windows allows: whoever waits for the installer and all
/// it started, or ends them together, should not wait for `hearth serve` or end it.
fn leave_running(mut cmd: Command) -> std::io::Result<Child> {
    // Nowhere to write is not enough: a pipe the installer was given would still go to its children.
    hearth_core::os::keep_handles_from_children();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        apart(|flags| cmd.creation_flags(flags).spawn())
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

/// Calls `spawn` with the flags for a program of its own: no console window, no Ctrl+C from here, and out of the installer's
/// job. A job may forbid that last one, and the program then starts inside it: PowerShell's `Start-Process -Wait` makes such
/// a job, and still waits for all that is in it.
#[cfg(windows)]
fn apart<T>(mut spawn: impl FnMut(u32) -> std::io::Result<T>) -> std::io::Result<T> {
    const ERROR_ACCESS_DENIED: i32 = 5;
    match spawn(OWN_GROUP | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => spawn(OWN_GROUP),
        done => done,
    }
}

/// `CREATE_NO_WINDOW` and `CREATE_NEW_PROCESS_GROUP`.
#[cfg(windows)]
const OWN_GROUP: u32 = 0x0800_0000 | 0x0000_0200;
#[cfg(windows)]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

fn hidden(program: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null());
    hearth_core::hide_console_window(&mut cmd);
    cmd
}

/// A folder Hearth may be installed in, from what the person chose; the error says what is wrong with it.
pub fn check_folder(dir: &Path) -> Result<(), String> {
    let text = dir.to_string_lossy();
    let drive = text.as_bytes().get(1) == Some(&b':') && text.as_bytes().get(2).is_some_and(|c| matches!(c, b'\\' | b'/'));
    if !drive || dir.file_name().is_none() {
        return Err("Choose a folder on this PC, not a whole drive.".into());
    }
    // PATH separates folders with the first and fills in names between two of the second.
    if text.contains([';', '%', '"']) {
        return Err("Choose a folder without ; or % in its name.".into());
    }
    Ok(())
}

/// The folder Hearth goes in when the person picks `picked`: one of its own, never among other files.
pub fn own_folder(picked: &Path) -> PathBuf {
    if picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case("hearth")) {
        picked.into()
    } else {
        picked.join("Hearth")
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::registry;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// A made-up user in a temp folder and under `HKCU\Software\HearthSetupTest-<pid>-<n>`, both removed when dropped.
    pub struct TestPlace {
        pub place: Arc<Place>,
        pub said: Arc<Mutex<Vec<String>>>,
        root: String,
        pub dir: tempfile::TempDir,
    }

    /// Writes down what would have been started. A program whose name holds "broken" fails.
    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Recorder {
        fn note(&self, how: &str, program: &Path, args: &[&str]) -> Result<(), String> {
            let name = program.file_name().unwrap().to_string_lossy().to_string();
            self.0.lock().unwrap().push(format!("{how} {name} {}", args.join(" ")).trim_end().to_string());
            if name.contains("broken") { Err(format!("{name}: no")) } else { Ok(()) }
        }
    }

    impl Outside for Recorder {
        fn run(&self, program: &Path, args: &[&str]) -> Result<(), String> {
            self.note("run", program, args)
        }
        fn start(&self, program: &Path, args: &[&str]) -> Result<(), String> {
            self.note("start", program, args)
        }
        fn show(&self, program: &Path) -> Result<(), String> {
            self.note("show", program, &[])
        }
        fn environment_changed(&self) {
            self.0.lock().unwrap().push("environment changed".into());
        }
    }

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    impl TestPlace {
        pub fn new() -> TestPlace {
            TestPlace::with(|_| {})
        }

        pub fn with(change: impl FnOnce(&mut Place)) -> TestPlace {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            let start_menu = home.join("Start Menu");
            std::fs::create_dir_all(&start_menu).unwrap();
            std::fs::create_dir_all(home.join(".hearth")).unwrap();
            let root = format!(r"Software\HearthSetupTest-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let said = Arc::new(Mutex::new(Vec::new()));
            let mut place = Place {
                folder: home.join(r"AppData\Local\Programs\Hearth"),
                start_menu,
                run_key: format!(r"{root}\Run"),
                uninstall_key: format!(r"{root}\Uninstall\Hearth"),
                environment_key: format!(r"{root}\Environment"),
                paths: HearthPaths {
                    agy_brain_dir: home.join(r".gemini\antigravity-cli\brain"),
                    claude_projects_dir: home.join(r".claude\projects"),
                    hearth_state_dir: home.join(".hearth"),
                    code_roots: Vec::new(),
                },
                claude: Some(home.join("claude.exe")),
                agy: Some(home.join("agy.exe")),
                outside: Box::new(Recorder(Arc::clone(&said))),
            };
            change(&mut place);
            TestPlace { place: Arc::new(place), said, root, dir }
        }

        pub fn said(&self) -> Vec<String> {
            std::mem::take(&mut self.said.lock().unwrap())
        }
    }

    impl Drop for TestPlace {
        fn drop(&mut self) {
            registry::delete_tree(&self.root).unwrap();
        }
    }

    /// What `apart` asks for when Windows answers each try with `answers`, and what comes of it.
    #[cfg(windows)]
    fn tries(answers: &[Result<(), i32>]) -> (Vec<u32>, Result<(), Option<i32>>) {
        let mut asked = Vec::new();
        let done = apart(|flags| {
            asked.push(flags);
            answers[asked.len() - 1].map_err(std::io::Error::from_raw_os_error)
        });
        (asked, done.map_err(|e| e.raw_os_error()))
    }

    #[cfg(windows)]
    #[test]
    fn what_stays_leaves_the_installers_job_or_starts_inside_one_that_forbids_it() {
        const OUT_OF_THE_JOB: u32 = 0x0900_0200;
        const INSIDE: u32 = 0x0800_0200;
        assert_eq!(tries(&[Ok(())]), (vec![OUT_OF_THE_JOB], Ok(())));
        assert_eq!(tries(&[Err(5), Ok(())]), (vec![OUT_OF_THE_JOB, INSIDE], Ok(())));
        assert_eq!(tries(&[Err(5), Err(5)]), (vec![OUT_OF_THE_JOB, INSIDE], Err(Some(5))), "what the second try says is told");
        assert_eq!(tries(&[Err(2)]), (vec![OUT_OF_THE_JOB], Err(Some(2))), "a program that is not there is not tried again");
    }

    #[test]
    fn hearth_gets_a_folder_of_its_own_on_a_drive() {
        assert!(check_folder(Path::new(r"D:\tools\Hearth")).is_ok());
        for bad in [r"D:\", "D:", r"\\server\share\Hearth", "Hearth", r"D:\a;b\Hearth", r"D:\%TEMP%\Hearth"] {
            assert!(check_folder(Path::new(bad)).is_err(), "{bad}");
        }
        assert_eq!(own_folder(Path::new(r"D:\tools")), Path::new(r"D:\tools\Hearth"));
        assert_eq!(own_folder(Path::new(r"D:\tools\hearth")), Path::new(r"D:\tools\hearth"));
        assert_eq!(own_folder(Path::new(r"D:\")), Path::new(r"D:\Hearth"));
    }
}
