//! Installing and updating. The new files are written beside the old ones first, then swapped in by renaming, which
//! works even while an old program runs. Until the last step every change is in a [`Journal`]; a failure or a cancel
//! undoes it, and the version that was there works as before.

use crate::agents::Agent;
use crate::journal::Journal;
use crate::payload::{Payload, PROGRAMS};
use crate::place::{check_folder, Place};
use crate::registry::{self, Value, REG_EXPAND_SZ};
use crate::running::{self, How, Stopped};
use crate::{path_list, version, win};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The copy of this program that Installed apps starts to uninstall.
pub const SETUP: &str = "hearth-setup.exe";
/// The tray's own value name (`hearth-tray/src/win/startup.rs`), so its menu shows the setting and can change it.
pub const RUN_VALUE: &str = "HearthTray";
/// In the uninstall entry: the agents this program added Hearth's tools to, by [`Agent::id`].
pub const ADDED_TOOLS: &str = "HearthAddedTools";

const DESKTOP: &str = PROGRAMS[0];
const HEARTH: &str = PROGRAMS[1];
const TRAY: &str = PROGRAMS[2];

/// The Hearth that Installed apps knows about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub folder: PathBuf,
    pub version: String,
}

/// What Installed apps says, even if some of its files are gone: an uninstall that stopped halfway goes on from it.
pub fn registered(place: &Place) -> Option<Installed> {
    let folder = PathBuf::from(registry::get_text(&place.uninstall_key, "InstallLocation")?);
    let version = registry::get_text(&place.uninstall_key, "DisplayVersion")?;
    Some(Installed { folder, version })
}

/// [`registered`], if its programs are really there.
pub fn installed(place: &Place) -> Option<Installed> {
    registered(place).filter(|i| i.folder.join(DESKTOP).is_file())
}

/// What the person asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub folder: PathBuf,
    /// The tray at sign-in.
    pub startup: bool,
    /// The folder on the user's PATH.
    pub path: bool,
    /// Hearth's tools in Claude Code and Antigravity.
    pub tools: bool,
    /// An update keeps the settings that are there: `startup` and `path` are not looked at.
    pub update: bool,
    /// How an open window is asked to close.
    pub how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Check,
    Copy,
    StartMenu,
    Tray,
    Tools,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Failed(why)
    }
}

/// What the screen shows of a running install, and the person's wish to stop it.
pub struct Progress<'a> {
    /// A step that starts, and how much of the whole is done (0 to 1).
    pub tell: &'a dyn Fn(Step, f32),
    pub cancel: &'a AtomicBool,
}

impl Progress<'_> {
    fn at(&self, step: Step, done: f32) -> Result<(), Stop> {
        if self.cancel.load(Relaxed) {
            return Err(Stop::Cancelled);
        }
        (self.tell)(step, done);
        Ok(())
    }
}

/// Installs or updates. `Ok` holds what did not work but does not matter to Hearth itself, for the last screen.
pub fn install(place: &Place, payload: &Payload, wanted: &Wanted, progress: &Progress) -> Result<Vec<String>, Stop> {
    progress.at(Step::Check, 0.05)?;
    check_folder(&wanted.folder)?;
    let files = payload.unpack().map_err(|e| e.to_string())?;

    let mut journal = Journal::default();
    let mut stopped = Stopped::default();
    let changed = change(place, payload, &files, wanted, progress, &mut journal, &mut stopped);
    if let Err(stop) = changed {
        let undone = journal.undo();
        // What stopped the install is what matters to the person; the tray also starts with Hearth's window.
        let _ = start_again(place, &wanted.folder, stopped);
        return Err(match (stop, undone) {
            (stop, Ok(())) => stop,
            (Stop::Cancelled, Err(left)) => Stop::Failed(format!("Not everything could be put back: {left}")),
            (Stop::Failed(why), Err(left)) => Stop::Failed(format!("{why}. Not everything could be put back: {left}")),
        });
    }
    remove_leftovers(&wanted.folder);
    Ok(finish(place, wanted, progress, stopped))
}

/// Everything that can be undone.
fn change(
    place: &Place,
    payload: &Payload,
    files: &[crate::payload::File],
    wanted: &Wanted,
    progress: &Progress,
    journal: &mut Journal,
    stopped: &mut Stopped,
) -> Result<(), Stop> {
    let folder = &wanted.folder;
    journal.make_folder(folder)?;
    let all: Vec<(&str, &[u8])> =
        files.iter().map(|f| (f.name.as_str(), f.bytes.as_slice())).chain([(SETUP, payload.program())]).collect();
    for (i, (name, bytes)) in all.iter().enumerate() {
        progress.at(Step::Copy, 0.2 + 0.1 * i as f32)?;
        journal.write_new(&folder.join(format!("{name}.new")), bytes)?;
    }
    progress.at(Step::Copy, 0.7)?;
    *stopped = running::stop(folder, &place.paths, wanted.how)?;
    for (name, _) in &all {
        swap_in(folder, name, journal)?;
    }

    progress.at(Step::StartMenu, 0.8)?;
    let link = place.shortcut();
    journal.keep_file(&link);
    win::shortcut(&link, &folder.join(DESKTOP), "One place for the AI agents working on this PC")?;
    register(place, payload, folder, journal)?;
    if !wanted.update {
        if wanted.startup {
            journal.set_value(&place.run_key, RUN_VALUE, &Value::text(&quoted(&folder.join(TRAY))))?;
        }
        if wanted.path {
            add_to_path(place, folder, journal)?;
        }
    }
    // The last moment a cancel counts.
    progress.at(Step::StartMenu, 0.9)
}

/// What comes after the point of no return: nothing here can fail the install.
fn finish(place: &Place, wanted: &Wanted, progress: &Progress, mut stopped: Stopped) -> Vec<String> {
    let mut notes = Vec::new();
    // An agent's hearth-mcp may have started the old service again while the files changed place; it would go on
    // answering, and writing, as the version before.
    match running::stop_serve(&wanted.folder, &place.paths) {
        Ok(ran) => stopped.serve |= ran,
        Err(_) => notes.push("The version before still runs in the background. Restart the PC to end it.".into()),
    }
    let tray = if wanted.update { stopped.tray } else { wanted.startup || stopped.tray };
    if tray {
        (progress.tell)(Step::Tray, 0.95);
    }
    if start_again(place, &wanted.folder, Stopped { tray, ..stopped }).is_err() {
        notes.push("The tray icon did not start. It starts with Hearth.".into());
    }
    if wanted.path && !wanted.update {
        place.outside.environment_changed();
    }
    if wanted.tools {
        (progress.tell)(Step::Tools, 0.97);
        notes.extend(add_tools(place, &wanted.folder));
    }
    notes.extend(crate::elsewhere::notes(place, &wanted.folder));
    notes
}

/// Starts the background service and the tray of `folder` again, those that ran. The service goes first: a tray that
/// finds none starts one of its own.
fn start_again(place: &Place, folder: &Path, stopped: Stopped) -> Result<(), String> {
    let serve = if stopped.serve { place.outside.start(&folder.join(HEARTH), &["serve"]) } else { Ok(()) };
    let tray = if stopped.tray { place.outside.start(&folder.join(TRAY), &[]) } else { Ok(()) };
    serve.and(tray)
}

/// `name.new` becomes `name`; an old `name` is moved aside, which a running program allows.
fn swap_in(folder: &Path, name: &str, journal: &mut Journal) -> Result<(), String> {
    let at = folder.join(name);
    if at.exists() {
        let aside = (1..).map(|n| folder.join(format!("{name}.old-{n}"))).find(|p| !p.exists()).expect("a free number");
        journal.rename(&at, &aside)?;
    }
    journal.rename(&folder.join(format!("{name}.new")), &at)
}

/// Deletes the old programs that were moved aside, those that do not run any more; the next update or the uninstall
/// takes the others.
pub fn remove_leftovers(folder: &Path) {
    let ours = |file: &str| {
        PROGRAMS.iter().chain([&SETUP]).any(|p| file.strip_prefix(p).is_some_and(|rest| rest == ".new" || rest.starts_with(".old-")))
    };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if ours(&entry.file_name().to_string_lossy()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The entry in Installed apps.
fn register(place: &Place, payload: &Payload, folder: &Path, journal: &mut Journal) -> Result<(), String> {
    let uninstall = format!("{} --uninstall", quoted(&folder.join(SETUP)));
    let kilobytes = u32::try_from(payload.installed_size() / 1024).unwrap_or(u32::MAX);
    let values = [
        ("DisplayName", Value::text("Hearth")),
        ("DisplayVersion", Value::text(payload.version())),
        ("DisplayIcon", Value::text(&folder.join(DESKTOP).to_string_lossy())),
        ("Publisher", Value::text("Hearth")),
        ("InstallLocation", Value::text(&folder.to_string_lossy())),
        ("UninstallString", Value::text(&uninstall)),
        ("QuietUninstallString", Value::text(&format!("{uninstall} --silent"))),
        ("EstimatedSize", Value::number(kilobytes)),
        ("NoModify", Value::number(1)),
        ("NoRepair", Value::number(1)),
    ];
    values.iter().try_for_each(|(name, value)| journal.set_value(&place.uninstall_key, name, value))
}

fn add_to_path(place: &Place, folder: &Path, journal: &mut Journal) -> Result<(), String> {
    let old = registry::get(&place.environment_key, "Path")?;
    let (kind, text) = match &old {
        None => (REG_EXPAND_SZ, String::new()),
        Some(v) => (v.kind, v.as_text().ok_or("Your PATH is not text in the registry, so it was left alone")?),
    };
    match path_list::add(&text, folder, win::expand) {
        Some(new) => journal.set_value(&place.environment_key, "Path", &Value::text_as(kind, &new)),
        None => Ok(()),
    }
}

/// Adds Hearth's tools to the agents that are here and remembers where, for the uninstall. Returns what went wrong.
fn add_tools(place: &Place, folder: &Path) -> Vec<String> {
    let mut added: Vec<&str> = added_tools(place).iter().map(|a| a.id()).collect();
    let mut notes = Vec::new();
    for (agent, _) in crate::agents::found(place) {
        match agent.add_tools(place, folder) {
            Ok(true) if !added.contains(&agent.id()) => added.push(agent.id()),
            Ok(_) => {}
            Err(why) => notes.push(format!("Hearth's tools were not added to {} ({why}).", agent.name())),
        }
    }
    if !added.is_empty() {
        let _ = registry::set(&place.uninstall_key, ADDED_TOOLS, &Value::text(&added.join(",")));
    }
    notes
}

/// The agents this program added Hearth's tools to.
pub fn added_tools(place: &Place) -> Vec<Agent> {
    let ids = registry::get_text(&place.uninstall_key, ADDED_TOOLS).unwrap_or_default();
    Agent::ALL.into_iter().filter(|a| ids.split(',').any(|id| id == a.id())).collect()
}

pub fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// What this installer can do on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Install,
    Update { from: Installed },
    /// The same version again, to repair it.
    Repair { from: Installed },
    /// A newer Hearth is here: its data may be in a form this one cannot read.
    TooOld { from: Installed },
}

pub fn plan(place: &Place, version: &str) -> Plan {
    match installed(place) {
        None => Plan::Install,
        Some(from) if version::newer(&from.version, version) => Plan::TooOld { from },
        Some(from) if from.version == version => Plan::Repair { from },
        Some(from) => Plan::Update { from },
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::payload::tests::packed;
    use crate::place::tests::TestPlace;
    use std::cell::RefCell;

    pub fn wanted(place: &Place) -> Wanted {
        Wanted { folder: place.folder.clone(), startup: true, path: true, tools: false, update: false, how: How::WhenIdle }
    }

    fn payload(version: &str) -> Payload {
        Payload::open(packed(version)).unwrap()
    }

    /// Installs and returns the steps it told of.
    pub fn go(place: &Place, version: &str, wanted: &Wanted) -> Result<(Vec<Step>, Vec<String>), Stop> {
        go_until(place, version, wanted, None)
    }

    /// [`go`], cancelled when `cancel_at` has started for the `n`th time.
    fn go_until(place: &Place, version: &str, wanted: &Wanted, cancel_at: Option<(Step, usize)>) -> Result<(Vec<Step>, Vec<String>), Stop> {
        let (steps, cancel) = (RefCell::new(Vec::new()), AtomicBool::new(false));
        let tell = |step, _: f32| {
            steps.borrow_mut().push(step);
            let times = steps.borrow().iter().filter(|&&s| s == step).count();
            if cancel_at == Some((step, times)) {
                cancel.store(true, Relaxed);
            }
        };
        let notes = install(place, &payload(version), wanted, &Progress { tell: &tell, cancel: &cancel })?;
        let mut steps = steps.into_inner();
        steps.dedup();
        Ok((steps, notes))
    }

    /// Every file and registry value of a test place, to compare before and after.
    pub fn everything(t: &TestPlace) -> Vec<String> {
        fn files(dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                if e.is_dir() {
                    out.push(e.display().to_string());
                    files(&e, out);
                } else {
                    let bytes = fs::read(&e).unwrap();
                    out.push(format!("{} {:?}", e.display(), hearth_core::gateway::sha256(&bytes)));
                }
            }
        }
        let mut out = Vec::new();
        files(t.dir.path(), &mut out);
        out.sort();
        let p = &t.place;
        for (key, name) in [
            (&p.run_key, RUN_VALUE),
            (&p.environment_key, "Path"),
            (&p.uninstall_key, "DisplayVersion"),
            (&p.uninstall_key, "UninstallString"),
        ] {
            out.push(format!("{key} {} {name} {:?}", registry::key_exists(key), registry::get(key, name)));
        }
        out
    }

    #[test]
    fn a_first_install_puts_everything_in_its_place() {
        let t = TestPlace::new();
        let p = &t.place;
        registry::set(&p.environment_key, "Path", &Value::text_as(REG_EXPAND_SZ, r"%USERPROFILE%\bin;C:\a;")).unwrap();
        let (steps, notes) = go(p, "0.2.0", &wanted(p)).unwrap();
        assert_eq!(steps, [Step::Check, Step::Copy, Step::StartMenu, Step::Tray]);
        assert_eq!(notes, Vec::<String>::new());

        let mut names: Vec<String> = fs::read_dir(&p.folder).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["hearth-desktop.exe", "hearth-mcp.exe", "hearth-setup.exe", "hearth-tray.exe", "hearth.exe"]);
        assert!(p.shortcut().is_file());
        let dir = p.folder.display().to_string();
        let text = |name: &str| registry::get_text(&p.uninstall_key, name).unwrap();
        assert_eq!(text("DisplayName"), "Hearth");
        assert_eq!(text("DisplayVersion"), "0.2.0");
        assert_eq!(text("InstallLocation"), dir);
        assert_eq!(text("DisplayIcon"), format!(r"{dir}\hearth-desktop.exe"));
        assert_eq!(text("UninstallString"), format!("\"{dir}\\hearth-setup.exe\" --uninstall"));
        // As `hearth-tray` writes it: its menu compares the whole text.
        assert_eq!(registry::get(&p.run_key, RUN_VALUE), Ok(Some(Value::text(&format!("\"{dir}\\hearth-tray.exe\"")))));
        let path = Value::text_as(REG_EXPAND_SZ, &format!(r"%USERPROFILE%\bin;C:\a;{dir}"));
        assert_eq!(registry::get(&p.environment_key, "Path"), Ok(Some(path)));
        assert_eq!(t.said(), ["start hearth-tray.exe", "environment changed"]);
        // The copy left to uninstall with carries no programs.
        assert!(Payload::open(fs::read(p.folder.join(SETUP)).unwrap()).is_err());
    }

    #[test]
    fn an_update_keeps_the_settings_and_replaces_running_files() {
        let t = TestPlace::new();
        let p = &t.place;
        go(p, "0.1.0", &Wanted { startup: false, path: false, ..wanted(p) }).unwrap();
        t.said();
        let old = fs::read(p.folder.join(HEARTH)).unwrap();
        // Windows keeps a running program open like this: it can be renamed, not written or deleted.
        use std::os::windows::fs::OpenOptionsExt;
        let running = fs::OpenOptions::new().read(true).share_mode(1 | 4).open(p.folder.join(HEARTH)).unwrap();
        let update = Wanted { update: true, ..wanted(p) };
        go(p, "0.2.0", &update).unwrap();
        drop(running);
        assert_ne!(fs::read(p.folder.join(HEARTH)).unwrap(), old);
        assert_eq!(installed(p).unwrap().version, "0.2.0");
        assert_eq!(registry::get(&p.run_key, RUN_VALUE), Ok(None), "it was off and stays off");
        assert_eq!(registry::get(&p.environment_key, "Path"), Ok(None));
        assert_eq!(t.said(), Vec::<String>::new(), "no tray ran, so none is started");
        go(p, "0.3.0", &update).unwrap();
        assert_eq!(fs::read_dir(&p.folder).unwrap().count(), 5, "old files are gone once nothing uses them");
    }

    #[test]
    fn an_old_service_started_during_the_update_is_ended() {
        let t = TestPlace::new();
        let p = &t.place;
        go(p, "0.1.0", &Wanted { startup: false, path: false, ..wanted(p) }).unwrap();
        t.said();
        let late = RefCell::new(None);
        // The files are in their place by now: only what started since still runs the old one.
        let tell = |step, _: f32| {
            if step == Step::StartMenu && late.borrow().is_none() {
                let old = running::tests::stand_in(&p.folder, "hearth.exe.old-9");
                fs::create_dir_all(&p.paths.hearth_state_dir).unwrap();
                hearth_core::serve::Endpoint { port: 1, token: "none".into(), pid: old.id() }.write(&p.paths).unwrap();
                late.replace(Some(old));
            }
        };
        let update = Wanted { update: true, ..wanted(p) };
        let notes = install(p, &payload("0.2.0"), &update, &Progress { tell: &tell, cancel: &AtomicBool::new(false) }).unwrap();
        assert_eq!(notes, Vec::<String>::new());
        assert!(!late.into_inner().unwrap().wait().unwrap().success(), "ended, not run out");
        assert_eq!(t.said(), ["start hearth.exe serve"]);
    }

    #[test]
    fn a_cancel_at_any_moment_leaves_everything_as_it_was() {
        let moments = [(Step::Check, 1), (Step::Copy, 1), (Step::Copy, 4), (Step::Copy, 6), (Step::StartMenu, 1), (Step::StartMenu, 2)];
        for installed_before in [false, true] {
            let t = TestPlace::new();
            let p = &t.place;
            if installed_before {
                go(p, "0.1.0", &wanted(p)).unwrap();
            }
            let before = everything(&t);
            for at in moments {
                let result = go_until(p, "0.2.0", &Wanted { update: installed_before, ..wanted(p) }, Some(at));
                // The last word was told after the last moment a cancel counts.
                if at == (Step::StartMenu, 2) {
                    assert!(result.is_ok());
                } else {
                    assert_eq!(result, Err(Stop::Cancelled), "{at:?}");
                    assert_eq!(everything(&t), before, "{at:?}, installed before: {installed_before}");
                }
            }
        }
    }

    #[test]
    fn a_failure_halfway_leaves_the_old_version_working() {
        let t = TestPlace::new();
        let p = &t.place;
        go(p, "0.1.0", &wanted(p)).unwrap();
        // The last program cannot be replaced: a folder in its place's way that is not ours.
        fs::remove_file(p.folder.join(SETUP)).unwrap();
        fs::create_dir(p.folder.join(format!("{SETUP}.new"))).unwrap();
        let before = everything(&t);
        let result = go(p, "0.2.0", &Wanted { update: true, ..wanted(p) });
        assert!(matches!(result, Err(Stop::Failed(_))), "{result:?}");
        assert_eq!(everything(&t), before);

        // And one after the files are in place: PATH is of a type that is not text.
        let t = TestPlace::new();
        registry::set(&t.place.environment_key, "Path", &Value::number(1)).unwrap();
        let before = everything(&t);
        let result = go(&t.place, "0.2.0", &wanted(&t.place));
        assert!(matches!(&result, Err(Stop::Failed(why)) if why.contains("PATH")), "{result:?}");
        assert_eq!(everything(&t), before);
    }

    #[test]
    fn tools_are_added_when_asked_and_never_fail_the_install() {
        let t = TestPlace::with(|p| p.agy = Some(r"C:\broken-agy.exe".into()));
        let p = &t.place;
        let (steps, notes) = go(p, "0.2.0", &Wanted { tools: true, ..wanted(p) }).unwrap();
        assert_eq!(steps.last(), Some(&Step::Tools));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("Antigravity"));
        assert_eq!(added_tools(p), [Agent::ClaudeCode]);
    }

    #[test]
    fn a_running_tray_is_replaced_and_started_again() {
        let t = TestPlace::new();
        let p = &t.place;
        go(p, "0.1.0", &Wanted { startup: false, ..wanted(p) }).unwrap();
        t.said();
        let mut tray = crate::running::tests::stand_in(&p.folder, TRAY);
        go(p, "0.2.0", &Wanted { update: true, ..wanted(p) }).unwrap();
        assert!(tray.wait().is_ok());
        assert_eq!(t.said(), ["start hearth-tray.exe"]);
    }
}
