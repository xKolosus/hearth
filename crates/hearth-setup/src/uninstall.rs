//! Uninstalling: what [`crate::install`] put there, and nothing else. `~/.claude` and `~/.gemini` are never touched;
//! Hearth's tools in their settings go through the agents' own commands, if this program added them.

use crate::install::{added_tools, remove_leftovers, RUN_VALUE, SETUP};
use crate::payload::PROGRAMS;
use crate::place::{check_folder, Place};
use crate::registry::{self, Value};
use crate::{path_list, running, win};
use std::fs;
use std::path::{Path, PathBuf};

/// What is left once it is done.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Uninstalled {
    pub notes: Vec<String>,
    /// This program runs from the folder, so it cannot delete itself: [`win::delete_after_exit`] does, given these.
    pub own_file: Option<(PathBuf, PathBuf)>,
}

pub fn uninstall(place: &Place, folder: &Path, delete_data: bool) -> Result<Uninstalled, String> {
    check_folder(folder)?;
    running::stop_everything(folder, &place.paths)?;
    // First what may refuse: a locked file leaves the entry in Installed apps, to try again from.
    for name in PROGRAMS {
        remove_file(&folder.join(name))?;
    }
    remove_leftovers(folder);
    let mut out = Uninstalled::default();
    for agent in added_tools(place) {
        if let Err(why) = agent.remove_tools(place) {
            out.notes.push(format!("Hearth's tools are still in {} ({why}).", agent.name()));
        }
    }
    remove_shortcut_and_settings(place, folder)?;
    if delete_data {
        match remove_data(&place.paths.hearth_state_dir) {
            // The keys go with the settings: kept data keeps its keys.
            Ok(()) => out.notes.extend(hearth_core::key_vault::vault().and_then(|v| v.clear().err())),
            Err(why) => out.notes.push(why),
        }
    }
    out.own_file = remove_setup(folder)?;
    registry::delete_tree(&place.uninstall_key)?;
    Ok(out)
}

/// The shortcut, and the sign-in value and the PATH entry if they are this folder's: another Hearth keeps its own.
fn remove_shortcut_and_settings(place: &Place, folder: &Path) -> Result<(), String> {
    remove_file(&place.shortcut())?;
    let starts = registry::get_text(&place.run_key, RUN_VALUE).unwrap_or_default();
    if Path::new(starts.trim_matches('"')).parent() == Some(folder) {
        registry::delete_value(&place.run_key, RUN_VALUE)?;
    }
    let Some(path) = registry::get(&place.environment_key, "Path")? else { return Ok(()) };
    let Some(rest) = path.as_text().and_then(|p| path_list::remove(&p, folder, win::expand)) else { return Ok(()) };
    if rest.is_empty() {
        registry::delete_value(&place.environment_key, "Path")?;
    } else {
        registry::set(&place.environment_key, "Path", &Value::text_as(path.kind, &rest))?;
    }
    place.outside.environment_changed();
    Ok(())
}

/// Hearth's own data, if the folder is really Hearth's: the variable that names it could point anywhere.
fn remove_data(state: &Path) -> Result<(), String> {
    if !state.exists() {
        return Ok(());
    }
    if state.parent().is_none() || !state.join("hearth.db").is_file() {
        return Err(format!("{} was kept: it does not look like Hearth's data.", state.display()));
    }
    if in_use(state) {
        return Err(format!("{} was kept: another Hearth is using it.", state.display()));
    }
    fs::remove_dir_all(state).map_err(|e| format!("Some of {} is still there: {e}", state.display()))
}

/// Whether a Hearth program runs on this data: each holds a lock on a file of its own there.
fn in_use(state: &Path) -> bool {
    ["desktop.lock", "tray.lock", "serve.lock"].iter().any(|name| {
        let file = fs::OpenOptions::new().write(true).open(state.join(name));
        file.is_ok_and(|f| matches!(f.try_lock(), Err(fs::TryLockError::WouldBlock)))
    })
}

fn remove_setup(folder: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let setup = folder.join(SETUP);
    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    if me.is_some() && me == setup.canonicalize().ok() {
        return Ok(Some((step_aside(&setup, folder), folder.into())));
    }
    remove_file(&setup)?;
    // Only an empty folder goes: what the person put in it stays.
    let _ = fs::remove_dir(folder);
    Ok(None)
}

/// Windows does not delete a program that runs, but it moves it: out of the folder, so that Hearth's folder goes now and
/// not after the window has closed. Where the program is from now on.
fn step_aside(setup: &Path, folder: &Path) -> PathBuf {
    let temp = std::env::temp_dir();
    // The folder a program was started in stays until it ends.
    let _ = std::env::set_current_dir(&temp);
    let aside = temp.join(format!("hearth-uninstall-{}.exe", std::process::id()));
    // The temporary folder may be on another drive.
    if fs::rename(setup, &aside).is_err() {
        return setup.into();
    }
    let _ = fs::remove_dir(folder);
    aside
}

fn remove_file(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not delete {}: {e}", path.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::{everything, go, wanted};
    use crate::install::Wanted;
    use crate::place::tests::TestPlace;
    use crate::registry::REG_EXPAND_SZ;

    #[test]
    fn it_takes_away_what_the_install_put_there() {
        let t = TestPlace::new();
        let p = &t.place;
        registry::set(&p.environment_key, "Path", &Value::text_as(REG_EXPAND_SZ, r"%A%\bin")).unwrap();
        registry::set(&p.run_key, "Other", &Value::text("theirs")).unwrap();
        fs::create_dir_all(p.folder.parent().unwrap()).unwrap();
        let before = everything(&t);
        go(p, "0.2.0", &Wanted { tools: true, ..wanted(p) }).unwrap();
        t.said();
        assert_eq!(uninstall(p, &p.folder, false), Ok(Uninstalled::default()));
        assert_eq!(everything(&t), before);
        assert!(!registry::key_exists(&p.uninstall_key));
        assert_eq!(registry::get_text(&p.run_key, "Other").unwrap(), "theirs");
        let said = t.said();
        assert_eq!(said.iter().filter(|s| s.contains("mcp remove")).count(), 2, "{said:?}");
    }

    #[test]
    fn a_program_that_runs_moves_aside_and_its_folder_goes_at_once() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hearth");
        fs::create_dir(&folder).unwrap();
        let setup = folder.join(SETUP);
        let ping = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\ping.exe");
        fs::copy(ping, &setup).unwrap();
        let mut running = std::process::Command::new(&setup).args(["127.0.0.1", "-n", "60"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(fs::remove_file(&setup).is_err(), "Windows keeps a program that runs");
        let aside = step_aside(&setup, &folder);
        let (gone, there) = (!folder.exists(), aside.exists());
        running.kill().unwrap();
        running.wait().unwrap();
        win::delete_after_exit(&aside, &folder);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while aside.exists() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(gone && there && !aside.exists());
    }

    #[test]
    fn it_leaves_what_is_not_its_own() {
        let t = TestPlace::new();
        let p = &t.place;
        go(p, "0.2.0", &wanted(p)).unwrap();
        fs::write(p.folder.join("mine.txt"), "x").unwrap();
        // Another Hearth took over the sign-in value since.
        let other = Value::text(r#""D:\tools\hearth\bin\hearth-tray.exe""#);
        registry::set(&p.run_key, RUN_VALUE, &other).unwrap();
        t.said();
        uninstall(p, &p.folder, false).unwrap();
        assert_eq!(fs::read_dir(&p.folder).unwrap().count(), 1, "only the person's own file");
        assert_eq!(registry::get(&p.run_key, RUN_VALUE), Ok(Some(other)));
        assert!(!t.said().iter().any(|s| s.contains("mcp")), "it had not added the tools");
        assert!(p.paths.hearth_state_dir.is_dir());
    }

    #[test]
    fn hearths_data_goes_only_when_asked_and_when_it_is_hearths() {
        let t = TestPlace::new();
        let p = &t.place;
        let state = &p.paths.hearth_state_dir;
        fs::write(state.join("something.txt"), "x").unwrap();
        go(p, "0.2.0", &wanted(p)).unwrap();
        assert_eq!(uninstall(p, &p.folder, true).unwrap().notes.len(), 1);
        assert!(state.join("something.txt").is_file(), "no hearth.db: it may be anyone's folder");

        fs::write(state.join("hearth.db"), "x").unwrap();
        go(p, "0.2.0", &wanted(p)).unwrap();
        let lock = fs::File::create(state.join("tray.lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(uninstall(p, &p.folder, true).unwrap().notes.len(), 1, "another Hearth uses it");
        assert!(state.is_dir());
        drop(lock);
        go(p, "0.2.0", &wanted(p)).unwrap();
        assert_eq!(uninstall(p, &p.folder, true).unwrap().notes, Vec::<String>::new());
        assert!(!state.exists());
    }
}
