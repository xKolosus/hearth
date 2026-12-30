//! Hearth's programs that run from the install folder: whether an agent works in its window, and ending them. A
//! program is only ever known by the path of its file, so another Hearth elsewhere on the PC is never touched.
//!
//! The desktop marks its window with a property that holds one more than the agent runs in it
//! (`hearth_core::desktop_window`), so other programs can tell. Which sessions those are is found from Claude Code's
//! own list of running sessions and Hearth's index; an Antigravity run is counted but cannot be named.

use hearth_core::claude::live::{same_session, scan_live};
use hearth_core::desktop_window::{CLOSE_IF_KEPT, CLOSE_NOW};
use hearth_core::model::LiveStatus;
use hearth_core::serve::{Client, Endpoint, Request};
use hearth_core::{HearthDb, HearthPaths};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DESKTOP: &str = "hearth-desktop.exe";
const TRAY: &str = "hearth-tray.exe";
/// How the mark's name starts; a Hearth on another state folder adds to it.
const MARK: &str = "HearthDesktop";
const CLOSE_WAIT: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

const WM_CLOSE: u32 = 0x0010;
const WM_QUIT: u32 = 0x0012;
const TH32CS_SNAPPROCESS: u32 = 2;
const PROCESS_TERMINATE: u32 = 1;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

type WindowProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;
type PropProc = unsafe extern "system" fn(*mut c_void, *const u16, *mut c_void, usize) -> i32;

/// `PROCESSENTRY32W`. Windows fills it; only the two ids are read.
#[repr(C)]
#[allow(dead_code)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(each: WindowProc, data: isize) -> i32;
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn EnumPropsExW(hwnd: *mut c_void, each: PropProc, data: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> i32;
    fn PostThreadMessageW(thread: u32, msg: u32, wp: usize, lp: isize) -> i32;
}

/// A running program and who started it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Process {
    pid: u32,
    parent: u32,
}

/// What runs in an install folder that an update has to know about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Window {
    #[default]
    Closed,
    /// Open with no agent in it.
    Idle,
    /// Agents answer in it: how many, and what the ones it can name work on ("orchard: Fix the search order").
    Working { agents: usize, on: Vec<String> },
    /// Open, but it does not say (it is still starting): it may be working.
    Unknown,
}

impl Window {
    /// Whether closing it now could cut an agent off.
    pub fn may_be_working(&self) -> bool {
        matches!(self, Window::Working { .. } | Window::Unknown)
    }
}

/// Looks at Hearth's window from `folder`.
pub fn look(folder: &Path, paths: &HearthPaths) -> Window {
    let all = processes();
    let desktops = named(&all, folder, DESKTOP);
    if desktops.is_empty() {
        return Window::Closed;
    }
    let marks: Vec<usize> = windows_of(&desktops).into_iter().filter_map(|w| mark(w.hwnd)).collect();
    if marks.is_empty() {
        return Window::Unknown;
    }
    match marks.iter().map(|m| m.saturating_sub(1)).sum() {
        0 => Window::Idle,
        agents => Window::Working { agents, on: working_on(&all, &desktops, paths) },
    }
}

/// The sessions Claude Code runs under one of `desktops`, as "project: title".
fn working_on(all: &[Process], desktops: &[u32], paths: &HearthPaths) -> Vec<String> {
    let live: Vec<_> = scan_live(&paths.claude_sessions_dir())
        .into_iter()
        .filter(|l| l.status == LiveStatus::Busy && started_by(all, l.pid, desktops))
        .collect();
    if live.is_empty() {
        return Vec::new();
    }
    let known = HearthDb::open_read_only(paths).and_then(|db| db.load_fast_snapshot(paths)).ok().flatten();
    let sessions = known.map(|k| k.all_sessions).unwrap_or_default();
    live.iter()
        .filter_map(|l| match sessions.iter().find(|s| same_session(&s.id, &l.session_id)) {
            Some(s) => Some(format!("{}: {}", s.repo, s.display_title())),
            None => l.cwd.as_ref()?.file_name().map(|n| n.to_string_lossy().to_string()),
        })
        .collect()
}

/// Whether one of `roots` started `pid`, itself or through others.
fn started_by(all: &[Process], pid: u32, roots: &[u32]) -> bool {
    let mut at = pid;
    // A reused id could make a loop; nothing real is this deep.
    for _ in 0..32 {
        if roots.contains(&at) {
            return true;
        }
        match all.iter().find(|p| p.pid == at) {
            Some(p) => at = p.parent,
            None => return false,
        }
    }
    false
}

/// How Hearth's window is asked to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Only if every agent goes on without it: one that would end with the window finishes first, and then this fails.
    WhenIdle,
    /// Now, with any agent in it.
    Now,
}

/// What ran and was ended, to be started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stopped {
    pub tray: bool,
    pub serve: bool,
}

/// Closes Hearth's window, its tray and its background service in `folder`, and sends away the programs that only wait for
/// a next message: they would go on in the old version. An answer that is being written goes on. So
/// do builds that run under `hearth run` and the agents' `hearth-mcp`: their files are moved aside, not taken away. The
/// queue is kept in Hearth's data.
pub fn stop(folder: &Path, paths: &HearthPaths, how: How) -> Result<Stopped, String> {
    close_window(folder, how)?;
    // The tray before the service: it starts one again the moment it finds none.
    let tray = stop_tray(folder)?;
    hearth_core::holder::leave_all(paths);
    Ok(Stopped { serve: stop_serve(folder, paths)?, tray })
}

/// Ends everything that still runs from `folder`: before its files are deleted.
pub fn stop_everything(folder: &Path, paths: &HearthPaths) -> Result<(), String> {
    stop(folder, paths, How::Now)?;
    let rest = inside(&processes(), folder);
    end(&rest, folder)
}

fn close_window(folder: &Path, how: How) -> Result<(), String> {
    let desktops = named(&processes(), folder, DESKTOP);
    let wparam = if how == How::Now { CLOSE_NOW } else { CLOSE_IF_KEPT };
    for w in windows_of(&desktops).iter().filter(|w| mark(w.hwnd).is_some()) {
        // SAFETY: a plain message; a window that closed meanwhile only makes it fail.
        unsafe { PostMessageW(w.hwnd, WM_CLOSE, wparam, 0) };
    }
    if gone(&desktops, folder) {
        return Ok(());
    }
    match how {
        How::Now => end(&desktops, folder),
        How::WhenIdle => Err("Hearth's window did not close. Close it, then try again.".into()),
    }
}

/// Ends the background service of `folder`; whether one ran.
pub fn stop_serve(folder: &Path, paths: &HearthPaths) -> Result<bool, String> {
    let Some(pid) = Endpoint::read(paths).map(|e| e.pid).filter(|&pid| runs_from(pid, folder)) else { return Ok(false) };
    if let Ok(mut serve) = Client::connect(paths) {
        // It answers, then ends; that the answer got lost on the way changes nothing.
        let _ = serve.call(Request::Shutdown);
    }
    if !gone(&[pid], folder) {
        end(&[pid], folder)?;
    }
    Ok(true)
}

fn stop_tray(folder: &Path) -> Result<bool, String> {
    let trays = named(&processes(), folder, TRAY);
    for w in windows_of(&trays) {
        // The end of its message loop, so it takes its icon away; ended from outside it would leave it behind.
        // SAFETY: a plain message to a thread; one that ended meanwhile only makes it fail.
        unsafe { PostThreadMessageW(w.thread, WM_QUIT, 0, 0) };
    }
    if !gone(&trays, folder) {
        end(&trays, folder)?;
    }
    Ok(!trays.is_empty())
}

/// Waits a while for `pids` to end; true once none runs from `folder` any more.
fn gone(pids: &[u32], folder: &Path) -> bool {
    let until = Instant::now() + CLOSE_WAIT;
    while pids.iter().any(|&p| runs_from(p, folder)) {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    true
}

/// Ends `pids`, each only if its file is in `folder` when it is asked again through the handle that ends it.
fn end(pids: &[u32], folder: &Path) -> Result<(), String> {
    for &pid in pids {
        let Some(process) = Handle::open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION) else { continue };
        if process.image().is_some_and(|i| is_in(&i, folder)) {
            // SAFETY: an open handle with the right to end it.
            unsafe { TerminateProcess(process.0, 1) };
        }
    }
    if gone(pids, folder) { Ok(()) } else { Err("A Hearth program is still running. Close it, then try again.".into()) }
}

struct Handle(*mut c_void);

impl Handle {
    fn open(pid: u32, access: u32) -> Option<Handle> {
        // SAFETY: the handle is checked and closed once, by `Drop`.
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Handle(h))
    }

    /// The file this process runs; `None` once it ended.
    fn image(&self) -> Option<PathBuf> {
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        // SAFETY: `len` is the buffer's size.
        let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, name.as_mut_ptr(), &mut len) } != 0;
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&name[..len as usize])))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by this struct.
        unsafe { CloseHandle(self.0) };
    }
}

fn image(pid: u32) -> Option<PathBuf> {
    Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?.image()
}

/// The folder of the background service that runs now, whichever Hearth's it is.
pub fn serve_folder(paths: &HearthPaths) -> Option<PathBuf> {
    let pid = Endpoint::read(paths)?.pid;
    image(pid).filter(|i| program_name(i).starts_with("hearth"))?.parent().map(Path::to_path_buf)
}

fn runs_from(pid: u32, folder: &Path) -> bool {
    hearth_core::os::is_pid_alive(pid) && image(pid).is_some_and(|i| is_in(&i, folder))
}

/// Whether `file` is directly in `folder`, however either is written.
fn is_in(file: &Path, folder: &Path) -> bool {
    match (file.parent().map(Path::canonicalize), folder.canonicalize()) {
        (Some(Ok(a)), Ok(b)) => a == b,
        _ => false,
    }
}

/// The processes that run one of Hearth's programs from `folder`, this one left out. Their names are looked at first:
/// this is asked every second while a window waits, and resolving every path on the PC would show.
fn inside(all: &[Process], folder: &Path) -> Vec<u32> {
    let ours = |i: &Path| program_name(i).starts_with("hearth") && is_in(i, folder);
    all.iter().map(|p| p.pid).filter(|&p| p != std::process::id() && image(p).is_some_and(|i| ours(&i))).collect()
}

fn program_name(image: &Path) -> String {
    image.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// [`inside`], of one program. An update moves a running program's file aside, so its name may have more after it.
fn named(all: &[Process], folder: &Path, program: &str) -> Vec<u32> {
    inside(all, folder).into_iter().filter(|&p| image(p).is_some_and(|i| program_name(&i).starts_with(program))).collect()
}

fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: the entry says its own size, as Windows asks; the snapshot is closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == -1 {
            return out;
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            out.push(Process { pid: entry.pid, parent: entry.parent });
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out
}

struct TopWindow {
    hwnd: *mut c_void,
    thread: u32,
}

/// The top-level windows, shown or hidden, of `pids`.
fn windows_of(pids: &[u32]) -> Vec<TopWindow> {
    unsafe extern "system" fn each(hwnd: *mut c_void, data: isize) -> i32 {
        (*(data as *mut Vec<*mut c_void>)).push(hwnd);
        1
    }
    let mut all: Vec<*mut c_void> = Vec::new();
    // SAFETY: the callback runs during the call only, with the vector it is given.
    unsafe { EnumWindows(each, &mut all as *mut _ as isize) };
    all.into_iter()
        .filter_map(|hwnd| {
            let mut pid = 0;
            // SAFETY: a stale handle gives thread 0.
            let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            (thread != 0 && pids.contains(&pid)).then_some(TopWindow { hwnd, thread })
        })
        .collect()
}

/// Whether the program `pid` has a window on screen.
pub fn has_window(pid: u32) -> bool {
    // SAFETY: a stale handle is not visible.
    windows_of(&[pid]).iter().any(|w| unsafe { IsWindowVisible(w.hwnd) } != 0)
}

/// The value of Hearth's mark on a window: the agents in it, plus one.
fn mark(hwnd: *mut c_void) -> Option<usize> {
    unsafe extern "system" fn each(_hwnd: *mut c_void, name: *const u16, value: *mut c_void, data: usize) -> i32 {
        // A name below 64K is an atom, not a string: none of Hearth's.
        if name as usize > 0xFFFF && MARK.encode_utf16().enumerate().all(|(i, c)| *name.add(i) == c) {
            *(data as *mut usize) = value as usize;
            return 0;
        }
        1
    }
    let mut value = 0usize;
    // SAFETY: the callback runs during the call only. It stops at the first character that differs, so it never reads
    // past a name's NUL.
    unsafe { EnumPropsExW(hwnd, each, &mut value as *mut usize as isize) };
    (value != 0).then_some(value)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    fn paths(home: &Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: home.join("brain"),
            claude_projects_dir: home.join("projects"),
            hearth_state_dir: home.join(".hearth"),
            code_roots: Vec::new(),
        }
    }

    /// Windows' own `ping`, copied as `name` into `folder`, waiting half a minute.
    pub fn stand_in(folder: &Path, name: &str) -> Child {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        std::fs::copy(system.join("PING.EXE"), folder.join(name)).unwrap();
        Command::new(folder.join(name)).args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn only_programs_in_the_folder_are_found_and_ended() {
        let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut ours = stand_in(here.path(), "hearth-tray.exe");
        let mut other = stand_in(there.path(), "hearth-tray.exe");
        assert_eq!(named(&processes(), here.path(), TRAY), [ours.id()]);
        assert_eq!(named(&processes(), here.path(), DESKTOP), Vec::<u32>::new());
        assert!(processes().iter().any(|p| p.pid == ours.id() && p.parent == std::process::id()));

        // Asked to end both, it ends the one in the folder.
        assert_eq!(end(&[ours.id(), other.id()], here.path()), Ok(()));
        ours.wait().unwrap();
        assert_eq!(other.try_wait().unwrap(), None, "the other Hearth goes on");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    fn a_window_that_does_not_say_may_be_working() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(look(home.path(), &paths(home.path())), Window::Closed);
        let mut desktop = stand_in(home.path(), DESKTOP);
        let seen = look(home.path(), &paths(home.path()));
        assert_eq!(seen, Window::Unknown);
        assert!(seen.may_be_working() && !Window::Idle.may_be_working());
        assert!(close_window(home.path(), How::WhenIdle).is_err(), "never ended while it may be working");
        assert_eq!(desktop.try_wait().unwrap(), None);
        stop_everything(home.path(), &paths(home.path())).unwrap();
        assert!(desktop.wait().is_ok());
    }

    #[test]
    fn the_desktops_own_mark_is_read() {
        #[link(name = "user32")]
        extern "system" {
            fn CreateWindowExW(
                ex: u32,
                class: *const u16,
                title: *const u16,
                style: u32,
                x: i32,
                y: i32,
                w: i32,
                h: i32,
                parent: *mut c_void,
                menu: *mut c_void,
                module: *mut c_void,
                data: *mut c_void,
            ) -> *mut c_void;
            fn DestroyWindow(hwnd: *mut c_void) -> i32;
        }
        /// A window only for messages: Hearth's tray looks for the mark on real ones, so it never sees this one.
        const HWND_MESSAGE: *mut c_void = -3isize as *mut c_void;
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let none = std::ptr::null_mut();
        // SAFETY: a system class and a window this test destroys.
        unsafe {
            let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, none, none, none);
            assert_eq!(mark(hwnd), None);
            hearth_core::desktop_window::set_mark(hwnd, 2);
            assert_eq!(mark(hwnd), Some(3), "two agents, plus one");
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn a_session_belongs_to_the_window_that_started_it() {
        let all = [Process { pid: 10, parent: 1 }, Process { pid: 20, parent: 10 }, Process { pid: 30, parent: 20 }, Process { pid: 40, parent: 1 }];
        assert!(started_by(&all, 30, &[10]));
        assert!(!started_by(&all, 40, &[10]));
        let looped = [Process { pid: 5, parent: 6 }, Process { pid: 6, parent: 5 }];
        assert!(!started_by(&looped, 5, &[10]));
    }
}
