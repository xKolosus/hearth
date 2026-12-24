//! The Windows calls of an installer: the user's folders, a shortcut, the folder dialog, and small things about its
//! own window.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Programs, FOLDERID_UserProgramFiles, FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW, SHChangeNotify,
    SHCreateItemFromParsingName, SHGetKnownFolderPath, ShellLink, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, KF_FLAG_DONT_VERIFY,
    SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_IDLIST, SHCNF_PATHW, SIGDN_FILESYSPATH,
};

#[link(name = "user32")]
extern "system" {
    fn SendMessageTimeoutW(hwnd: *mut c_void, msg: u32, wp: usize, lp: *const u16, flags: u32, ms: u32, result: *mut usize) -> isize;
    fn AllowSetForegroundWindow(pid: u32) -> i32;
    fn GetWindowRect(hwnd: *mut c_void, rect: *mut [i32; 4]) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, notify: u32) -> i32;
    fn SetWindowPos(hwnd: *mut c_void, after: *mut c_void, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
    fn CallWindowProcW(prev: isize, hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(pid: u32) -> i32;
    fn ExpandEnvironmentStringsW(src: *const u16, dst: *mut u16, len: u32) -> u32;
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// `%LOCALAPPDATA%\Programs`, or where the user moved it.
pub fn user_programs() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_UserProgramFiles)
}

pub fn start_menu() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_Programs)
}

/// Where Windows keeps a folder, also when nobody has made it yet: a new Windows has no `Programs` folder.
fn known_folder(id: &GUID) -> Result<PathBuf, String> {
    // SAFETY: the string Windows returns is copied, then freed as its documentation asks.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).map_err(|e| format!("Could not find a Windows folder: {e}"))?;
        let path = PathBuf::from(text.to_hstring().to_os_string());
        CoTaskMemFree(Some(text.0 as *const c_void));
        Ok(path)
    }
}

/// Runs `f` with COM ready on this thread.
fn with_com<T>(f: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: paired with CoUninitialize when it succeeded; a thread that has COM already keeps it.
    let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = f();
    if ready {
        unsafe { CoUninitialize() };
    }
    result
}

/// Writes a shortcut at `link` that opens `target` in its own folder.
pub fn shortcut(link: &Path, target: &Path, says: &str) -> Result<(), String> {
    with_com(|| unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(&HSTRING::from(target.as_os_str()))?;
        shell.SetWorkingDirectory(&HSTRING::from(target.parent().unwrap_or(target).as_os_str()))?;
        shell.SetDescription(&HSTRING::from(says))?;
        shell.cast::<IPersistFile>()?.Save(&HSTRING::from(link.as_os_str()), true)
    })
    .map_err(|e| format!("Could not write the shortcut {}: {}", link.display(), e.message()))?;
    look_again(&[target, link]);
    Ok(())
}

/// Windows remembers a program's icon, and the taskbar kept showing the old one after an update.
fn look_again(files: &[&Path]) {
    for file in files {
        let name = HSTRING::from(file.as_os_str());
        // SAFETY: a NUL-terminated string that outlives the call, which copies it.
        unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(name.as_ptr() as *const c_void), None) };
    }
    // SAFETY: this event takes no data.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Windows' own folder dialog over `owner`; `None` when it is cancelled. `start` is the nearest folder that exists.
pub fn pick_folder(owner: *mut c_void, title: &str, start: &Path) -> Option<PathBuf> {
    with_com(|| unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        if let Some(near) = start.ancestors().find(|d| d.is_dir()) {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(near.as_os_str()), None)?;
            dialog.SetFolder(&item)?;
        }
        dialog.Show(Some(HWND(owner)))?;
        let chosen = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(chosen.to_hstring().to_os_string());
        CoTaskMemFree(Some(chosen.0 as *const c_void));
        Ok(path)
    })
    .ok()
}

/// Lets the program `pid` put its window in front, a right this one has while the person uses it.
pub fn let_come_forward(pid: u32) {
    // SAFETY: a number in, and a refusal changes nothing.
    unsafe { AllowSetForegroundWindow(pid) };
}

/// Explorer and open terminals read the user's environment again when they hear this.
pub fn environment_changed() {
    const HWND_BROADCAST: *mut c_void = 0xFFFF as *mut c_void;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 2;
    let name = wide("Environment");
    let mut result = 0;
    // SAFETY: a NUL-terminated string that outlives the call; at most a second per window that does not answer.
    unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, name.as_ptr(), SMTO_ABORTIFHUNG, 1000, &mut result) };
}

/// `text` with the `%NAMES%` in it filled in.
pub fn expand(text: &str) -> String {
    let src = wide(text);
    // SAFETY: the first call asks for the size, the second writes at most that much.
    unsafe {
        let len = ExpandEnvironmentStringsW(src.as_ptr(), null_mut(), 0);
        let mut out = vec![0u16; len as usize];
        ExpandEnvironmentStringsW(src.as_ptr(), out.as_mut_ptr(), len);
        String::from_utf16_lossy(&out).trim_end_matches('\0').to_string()
    }
}

/// Lets `--silent` and `pack` write to the terminal they were started from: a windowed program has none of its own.
pub fn attach_console() {
    const PARENT: u32 = u32::MAX;
    // SAFETY: no memory involved; without a parent console it fails and nothing changes.
    unsafe { AttachConsole(PARENT) };
}

/// Says in a plain Windows box why no window opened: started with a double-click, there is no terminal to read.
pub fn say_in_a_box(why: &str) {
    const ERROR_ICON: u32 = 0x10;
    let (why, title) = (HSTRING::from(why), HSTRING::from("Hearth Setup"));
    // SAFETY: both strings end in a zero and outlive the call.
    unsafe { MessageBoxW(null_mut(), why.as_ptr(), title.as_ptr(), ERROR_ICON) };
}

/// Set while closing the window would cut an install in half.
static HOLD_OPEN: AtomicBool = AtomicBool::new(false);
/// The close button, Alt+F4 or the taskbar asked to close meanwhile.
static CLOSE_ASKED: AtomicBool = AtomicBool::new(false);
static NEXT_PROC: AtomicIsize = AtomicIsize::new(0);

/// While on, closing the window is only noted ([`close_asked`]): the install is cancelled and undone first.
pub fn hold_open(on: bool) {
    HOLD_OPEN.store(on, Relaxed);
    CLOSE_ASKED.store(false, Relaxed);
}

/// True once after a close that was held.
pub fn close_asked() -> bool {
    CLOSE_ASKED.swap(false, Relaxed)
}

/// Makes the window one size, as an installer's is, in the middle of the screen, and puts the close guard in front of Hyperpane's procedure; once.
pub fn prepare_window(hwnd: *mut c_void) {
    const GWL_STYLE: i32 = -16;
    const GWLP_WNDPROC: i32 = -4;
    const WS_THICKFRAME: isize = 0x0004_0000;
    const WS_MAXIMIZEBOX: isize = 0x0001_0000;
    if NEXT_PROC.load(Relaxed) != 0 {
        return;
    }
    let guard: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize = guard;
    // SAFETY: this process's own window, on its own thread; the procedure replaced still gets every other message.
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_STYLE, GetWindowLongPtrW(hwnd, GWL_STYLE) & !(WS_THICKFRAME | WS_MAXIMIZEBOX));
        NEXT_PROC.store(SetWindowLongPtrW(hwnd, GWLP_WNDPROC, guard as usize as isize), Relaxed);
    }
    center(hwnd);
}

/// Puts the window in the middle of the main screen, above the taskbar. Windows itself puts it near a corner.
fn center(hwnd: *mut c_void) {
    const SPI_GETWORKAREA: u32 = 0x0030;
    const NO_SIZE_ORDER_OR_FOCUS: u32 = 0x0001 | 0x0004 | 0x0010;
    let (mut window, mut screen) = ([0i32; 4], [0i32; 4]);
    // SAFETY: this process's own window; both calls fill a RECT, which is four i32.
    unsafe {
        if GetWindowRect(hwnd, &mut window) == 0 || SystemParametersInfoW(SPI_GETWORKAREA, 0, screen.as_mut_ptr().cast(), 0) == 0 {
            return;
        }
        let (x, y) = middle(window, screen);
        SetWindowPos(hwnd, null_mut(), x, y, 0, 0, NO_SIZE_ORDER_OR_FOCUS);
    }
}

/// Where `window` goes to be in the middle of `screen` (left, top, right, bottom); its title bar is never above it.
fn middle(window: [i32; 4], screen: [i32; 4]) -> (i32, i32) {
    let at = |i: usize| (screen[i] + (screen[i + 2] - screen[i] - (window[i + 2] - window[i])) / 2).max(screen[i]);
    (at(0), at(1))
}

unsafe extern "system" fn guard(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    const WM_CLOSE: u32 = 0x0010;
    if msg == WM_CLOSE && HOLD_OPEN.load(Relaxed) {
        CLOSE_ASKED.store(true, Relaxed);
        return 0;
    }
    CallWindowProcW(NEXT_PROC.load(Relaxed), hwnd, msg, wp, lp)
}

/// Deletes `file`, then `dir` if it is empty, a moment after this process ends: a running program cannot delete itself.
/// Both come from [`crate::place::check_folder`], so nothing in them means something to `cmd`.
pub fn delete_after_exit(file: &Path, dir: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Tried again for half a minute: the program may take a moment to end, or a virus scanner may be reading it.
    let (file, dir) = (file.display(), dir.display());
    let script = format!("(for /L %i in (1,1,30) do @if exist \"{file}\" (ping 127.0.0.1 -n 2 >nul & del /f /q \"{file}\")) & rmdir \"{dir}\"");
    let _ = std::process::Command::new("cmd.exe")
        .raw_arg("/D /C")
        .raw_arg(script)
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_opens_in_the_middle_and_stays_on_the_screen() {
        assert_eq!(middle([0, 0, 560, 370], [0, 0, 1920, 1040]), (680, 335));
        assert_eq!(middle([30, 30, 590, 400], [60, 0, 1500, 760]), (500, 195), "a taskbar at the left");
        assert_eq!(middle([0, 0, 900, 900], [0, 0, 800, 600]), (0, 0), "bigger than the screen");
    }

    #[test]
    fn a_folder_nobody_made_yet_still_has_a_place() {
        // "Original Images", which hardly any Windows has.
        let id = GUID::from_u128(0x2c36c0aa_5812_4b87_bfd0_4cd0dfb19b39);
        assert!(known_folder(&id).unwrap().is_absolute());
        assert!(user_programs().unwrap().is_absolute() && start_menu().unwrap().is_absolute());
    }

    #[test]
    fn a_shortcut_opens_its_program_and_windows_names_are_filled_in() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, link) = (dir.path().join("hearth-desktop.exe"), dir.path().join("Hearth.lnk"));
        std::fs::write(&exe, "x").unwrap();
        shortcut(&link, &exe, "Hearth").unwrap();
        let bytes = std::fs::read(&link).unwrap();
        let name: Vec<u8> = "hearth-desktop.exe".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        assert!(bytes.windows(name.len()).any(|w| w == name), "the shortcut names its program");
        assert!(shortcut(&dir.path().join("no folder").join("Hearth.lnk"), &exe, "Hearth").is_err());

        assert_eq!(expand(r"%SystemRoot%\x"), format!(r"{}\x", std::env::var("SystemRoot").unwrap()));
        assert_eq!(expand(""), "");
    }

    #[test]
    fn a_program_that_ended_is_deleted_with_its_empty_folder() {
        let root = tempfile::tempdir().unwrap();
        let (gone, kept) = (root.path().join("My Hearth"), root.path().join("full"));
        for d in [&gone, &kept] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("hearth-setup.exe"), "x").unwrap();
        }
        std::fs::write(kept.join("mine.txt"), "x").unwrap();
        delete_after_exit(&gone.join("hearth-setup.exe"), &gone);
        delete_after_exit(&kept.join("hearth-setup.exe"), &kept);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while (gone.exists() || kept.join("hearth-setup.exe").exists()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!gone.exists());
        assert!(!kept.join("hearth-setup.exe").exists() && kept.join("mine.txt").exists());
    }
}
