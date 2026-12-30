//! The emulators that run on this PC, whoever started them. Each leaves a note named after its process
//! (`pid_<N>.ini`) with its port, its name and the word for its door. One that was ended by force leaves its note behind,
//! and the next emulator gets the same port: a note counts only while its process runs.

use super::link::{Door, Link, VmState};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long an emulator that was paused gets to say that it runs again.
const WAKES_WITHIN: u32 = 20;
const WAKE_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    /// What adb calls it: `emulator-5554`.
    pub serial: String,
    /// What the person called it.
    pub name: String,
    /// Its process on this PC.
    pub pid: u32,
}

pub fn running() -> Vec<Running> {
    let mut all: Vec<Running> = Vec::new();
    for note in notes() {
        let serial = format!("emulator-{}", note.port);
        if !all.iter().any(|r| r.serial == serial) {
            all.push(Running { name: read_name(&note.text).unwrap_or_else(|| serial.clone()), serial, pid: note.pid });
        }
    }
    all.sort_by(|a, b| a.serial.cmp(&b.serial));
    all
}

/// The door of the emulator that adb names `serial`; `None` when it keeps none.
pub fn door(serial: &str) -> Option<Door> {
    Door::of_note(&note_of(notes(), serial)?.text)
}

/// What the person called that emulator, where adb knows only the kind of phone it plays.
pub fn name(serial: &str) -> Option<String> {
    read_name(&note_of(notes(), serial)?.text)
}

/// That emulator's process on this PC.
pub fn pid(serial: &str) -> Option<u32> {
    Some(note_of(notes(), serial)?.pid)
}

/// How its machine runs; `None` for a real phone and where it cannot be asked.
pub fn state(serial: &str) -> Option<VmState> {
    Link::open(&door(serial)?).ok()?.get_vm_state().ok()
}

/// Lets a paused emulator run again. True when it was paused. A phone without a door cannot be paused through one, so there
/// is nothing to do.
pub fn wake(serial: &str) -> Result<bool, String> {
    let Some(door) = door(serial) else { return Ok(false) };
    let mut link = Link::open(&door).map_err(|e| format!("The emulator does not answer: {e}."))?;
    wake_over(&mut link)
}

fn wake_over(link: &mut Link) -> Result<bool, String> {
    let unclear = |e: std::io::Error| format!("The emulator does not answer: {e}.");
    if link.get_vm_state().map_err(unclear)? != VmState::Paused {
        return Ok(false);
    }
    link.set_vm_state(VmState::Running).map_err(unclear)?;
    // Its answer to that says nothing of whether it did.
    for _ in 0..WAKES_WITHIN {
        if link.get_vm_state().map_err(unclear)? == VmState::Running {
            return Ok(true);
        }
        std::thread::sleep(WAKE_POLL);
    }
    Err("The emulator is paused and did not go on.".into())
}

/// Pauses the emulator, and gives the memory it does not need meanwhile back to the PC. False: it did not take it.
pub fn pause(serial: &str) -> bool {
    let is_paused = door(serial).and_then(|d| Link::open(&d).ok()).is_some_and(|mut link| link.set_vm_state(VmState::Paused).is_ok());
    if let (true, Some(pid)) = (is_paused, pid(serial)) {
        trim_working_set(pid);
    }
    is_paused
}

/// Asks the emulator to end as if it was closed by hand, so it keeps its state for a quick next start. True when it was
/// asked: it ends some seconds later.
pub fn shutdown(serial: &str) -> bool {
    door(serial).and_then(|d| Link::open(&d).ok()).is_some_and(|mut link| {
        // A paused one would not get to it.
        let _ = link.set_vm_state(VmState::Running);
        link.set_vm_state(VmState::Shutdown).is_ok()
    })
}

/// Asks Windows to take the memory that a paused emulator does not use at the moment.
#[cfg(windows)]
pub fn trim_working_set(pid: u32) -> bool {
    use std::ffi::c_void;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn SetProcessWorkingSetSize(process: *mut c_void, min: usize, max: usize) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    // SAFETY: the handle is checked for null, used for one call and closed once.
    unsafe {
        let handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
pub fn trim_working_set(_pid: u32) -> bool {
    false
}

struct Note {
    pid: u32,
    /// The port in its name with adb.
    port: u16,
    text: String,
}

fn notes() -> Vec<Note> {
    running_folder().map(|folder| notes_in(&folder, crate::os::pid_state)).unwrap_or_default()
}

/// The notes of the emulators that run, the newest first: a process that ended long ago can have given its number to
/// another program, and its note would then stand beside the right one.
fn notes_in(folder: &Path, pid_state: impl Fn(u32) -> Option<bool>) -> Vec<Note> {
    let read = |path: PathBuf| {
        let pid = pid_from_filename(path.file_name()?.to_str()?).filter(|pid| pid_state(*pid) != Some(false))?;
        let written = path.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        let text = std::fs::read_to_string(path).ok()?;
        let port = note_value(&text, "port.serial")?.parse().ok()?;
        Some((written, Note { pid, port, text }))
    };
    let mut all: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| read(e.path())).collect();
    all.sort_by_key(|(written, _)| std::cmp::Reverse(*written));
    all.into_iter().map(|(_, note)| note).collect()
}

fn note_of(notes: Vec<Note>, serial: &str) -> Option<Note> {
    let port: u16 = serial.strip_prefix("emulator-")?.parse().ok()?;
    notes.into_iter().find(|n| n.port == port)
}

fn pid_from_filename(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.strip_suffix(".ini")?.parse().ok()
}

fn running_folder() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let own = if cfg!(windows) { env("LOCALAPPDATA").map(|d| d.join("Temp")) } else { env("XDG_RUNTIME_DIR") };
    own.map(|d| d.join("avd").join("running")).filter(|d| d.is_dir())
}

/// What a line `key=…` of a note says.
pub(super) fn note_value<'a>(note: &'a str, key: &str) -> Option<&'a str> {
    note.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).map(str::trim)
}

fn read_name(note: &str) -> Option<String> {
    let cleaned: String = note_value(note, "avd.name")?
        .chars()
        .map(|c| if c == '_' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::link::fake;
    use super::*;

    #[test]
    fn a_note_is_read_by_the_port_adb_names() {
        let note = |port, text: &str| Note { pid: 1, port, text: text.into() };
        let both = || vec![note(5554, "avd.name=Pixel_9"), note(5556, "avd.name=\n")];
        assert_eq!(note_of(both(), "emulator-5554").and_then(|n| read_name(&n.text)).as_deref(), Some("Pixel 9"));
        assert!(note_of(both(), "emulator-5556").is_some_and(|n| read_name(&n.text).is_none()));
        assert!(note_of(both(), "emulator-5558").is_none() && note_of(both(), "ZY22").is_none());
        assert_eq!((pid_from_filename("pid_47184.ini"), pid_from_filename("other.ini")), (Some(47184), None));
        assert!(door("ZY22").is_none(), "a real phone has none");
    }

    /// An emulator that was ended by force left its note, with a word that opens nothing any more, for the same port.
    #[test]
    fn the_note_of_an_emulator_that_is_gone_is_passed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |pid: u32, name: &str| {
            let text = format!("port.serial=5554\navd.name={name}\ngrpc.port=8554\n");
            std::fs::write(tmp.path().join(format!("pid_{pid}.ini")), text).unwrap();
        };
        write(200, "Alive");
        // Written last, and first by name: neither saves it.
        write(100, "Gone");
        std::fs::write(tmp.path().join("pid_300.ini"), "port.serial=5554; reboot\n").unwrap();
        std::fs::write(tmp.path().join("other.ini"), "port.serial=5554\n").unwrap();
        let found = |state: fn(u32) -> Option<bool>| note_of(notes_in(tmp.path(), state), "emulator-5554").map(|n| (n.pid, read_name(&n.text).unwrap()));
        assert_eq!(found(|pid| Some(pid != 100)), Some((200, "Alive".into())));
        assert_eq!(found(|pid| (pid == 100).then_some(false)), Some((200, "Alive".into())), "one that cannot be asked about may run");
        assert!(found(|_| Some(false)).is_none());
        assert_eq!(notes_in(tmp.path(), |_| Some(true)).len(), 2);
        assert!(notes_in(&tmp.path().join("no"), |_| None).is_empty());
    }

    #[test]
    fn a_paused_emulator_is_woken_and_asked_whether_it_runs() {
        let (running, paused) = (vec![0x08, 1], vec![0x08, 3]);
        let (door, phone) = fake::emulator(vec![paused.clone(), vec![], paused.clone(), running.clone()]);
        assert_eq!(wake_over(&mut Link::open(&door).unwrap()), Ok(true));
        let asked = phone.join().unwrap();
        assert_eq!(asked.iter().map(|(method, _)| method.as_str()).collect::<Vec<_>>(), ["getVmState", "setVmState", "getVmState", "getVmState"]);
        assert_eq!(asked[1].1, running);

        let (door, phone) = fake::emulator(vec![running]);
        assert_eq!(wake_over(&mut Link::open(&door).unwrap()), Ok(false));
        assert_eq!(phone.join().unwrap().len(), 1, "one that runs is left alone");

        let (door, _phone) = fake::emulator(vec![paused]);
        assert!(wake_over(&mut Link::open(&door).unwrap()).is_err());
    }
}
