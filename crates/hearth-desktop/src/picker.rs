//! Zero-dependency native Windows multi-file picker (`GetOpenFileNameW`) for attaching
//! images, code, logs, PDFs, or any other files directly inside the Hearth composer.

use std::path::PathBuf;

#[cfg(windows)]
/// `owner`: the window it opens over, and that waits for it.
pub fn pick_files_multi(owner: isize) -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct OPENFILENAMEW {
        lStructSize: u32,
        hwndOwner: *mut core::ffi::c_void,
        hInstance: *mut core::ffi::c_void,
        lpstrFilter: *const u16,
        lpstrCustomFilter: *mut u16,
        nMaxCustFilter: u32,
        nFilterIndex: u32,
        lpstrFile: *mut u16,
        nMaxFile: u32,
        lpstrFileTitle: *mut u16,
        nMaxFileTitle: u32,
        lpstrInitialDir: *const u16,
        lpstrTitle: *const u16,
        Flags: u32,
        nFileOffset: u16,
        nFileExtension: u16,
        lpstrDefExt: *const u16,
        lCustData: isize,
        lpfnHook: *mut core::ffi::c_void,
        lpTemplateName: *const u16,
        pvReserved: *mut core::ffi::c_void,
        dwReserved: u32,
        FlagsEx: u32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
    }

    const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let filter: Vec<u16> = "All Files (*.*)\0*.*\0Images (*.png;*.jpg;*.jpeg;*.webp)\0*.png;*.jpg;*.jpeg;*.webp\0Code & Text (*.rs;*.ts;*.js;*.py;*.md;*.json;*.toml;*.txt;*.log)\0*.rs;*.ts;*.js;*.py;*.md;*.json;*.toml;*.txt;*.log\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Attach files or images to Hearth prompt\0"
        .encode_utf16()
        .collect();
    let mut buf: Vec<u16> = vec![0u16; 32_768];

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as *mut core::ffi::c_void,
        hInstance: std::ptr::null_mut(),
        lpstrFilter: filter.as_ptr(),
        lpstrCustomFilter: std::ptr::null_mut(),
        nMaxCustFilter: 0,
        nFilterIndex: 1,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrFileTitle: std::ptr::null_mut(),
        nMaxFileTitle: 0,
        lpstrInitialDir: std::ptr::null(),
        lpstrTitle: title.as_ptr(),
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR,
        nFileOffset: 0,
        nFileExtension: 0,
        lpstrDefExt: std::ptr::null(),
        lCustData: 0,
        lpfnHook: std::ptr::null_mut(),
        lpTemplateName: std::ptr::null(),
        pvReserved: std::ptr::null_mut(),
        dwReserved: 0,
        FlagsEx: 0,
    };

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }

    // Parse NUL-separated strings: either single full path `[path, ""]`
    // or multi-select `[dir, file1, file2, ..., ""]`.
    let mut parts: Vec<OsString> = Vec::new();
    let mut start = 0usize;
    for (i, &u) in buf.iter().enumerate() {
        if u == 0 {
            if i == start {
                break;
            }
            parts.push(OsString::from_wide(&buf[start..i]));
            start = i + 1;
        }
    }

    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|f| dir.join(f)).collect()
        }
    }
}

#[cfg(not(windows))]
pub fn pick_files_multi(_owner: isize) -> Vec<PathBuf> {
    Vec::new()
}

/// The window in front when a dialog is asked for: the dialog opens over it.
#[cfg(windows)]
pub fn front_window() -> isize {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
    }
    // SAFETY: takes nothing and changes nothing.
    unsafe { GetForegroundWindow() }
}

/// Whether `window` is neither hidden nor minimised. Another window may still cover it.
pub fn is_on_screen(window: isize) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn IsWindowVisible(window: isize) -> i32;
            fn IsIconic(hwnd: *mut std::ffi::c_void) -> i32;
        }
        // SAFETY: both only read the state of a window; a wrong handle answers 0.
        unsafe { IsWindowVisible(window) != 0 && IsIconic(window as *mut std::ffi::c_void) == 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        true
    }
}

/// Whether `window` is the one the person has in front.
pub fn is_in_front(window: isize) -> bool {
    #[cfg(windows)]
    return front_window() == window;
    #[cfg(not(windows))]
    {
        let _ = window;
        true
    }
}

/// Windows' own folder dialog, over `owner`. Waits for the person: never on the UI thread. `None` when they cancel.
#[cfg(windows)]
pub fn pick_folder(owner: isize) -> Option<PathBuf> {
    open_dialog(owner, "Choose the folder to work in", None)
}

/// Windows' own file dialog for one picture, over `owner`. Waits for the person: never on the UI thread. It offers the
/// types Hearth can draw (`project_icons::can_show`). `None` when they cancel.
#[cfg(windows)]
pub fn pick_image(owner: isize) -> Option<PathBuf> {
    open_dialog(owner, "Choose a picture for the project", Some(("Pictures (*.png;*.jpg;*.jpeg;*.ico;*.svg)", "*.png;*.jpg;*.jpeg;*.ico;*.svg")))
}

/// One file of the kind `files` names (what the list of kinds says, and its patterns); without it, one folder.
#[cfg(windows)]
fn open_dialog(owner: isize, title: &str, files: Option<(&str, &str)>) -> Option<PathBuf> {
    use core::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;

    /// An object of Windows': it begins with the place of its table of functions.
    type Com = *mut *const *const c_void;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    const FILE_OPEN_DIALOG: Guid = Guid(0xDC1C5A9C, 0xE88A, 0x4DDE, [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7]);
    const IFILE_OPEN_DIALOG: Guid = Guid(0xD57C7288, 0xD4AD, 0x4768, [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60]);
    const IN_PROCESS: u32 = 1;
    const ONE_THREAD: u32 = 2;
    const KEEP_CURRENT_FOLDER: u32 = 0x8;
    const PICK_FOLDERS: u32 = 0x20;
    const ON_DISK_ONLY: u32 = 0x40;
    const MUST_EXIST: u32 = 0x800 | 0x1000;
    const FILE_PATH: u32 = 0x8005_8000;
    // Places in the interfaces' tables of functions (shobjidl_core.h).
    const RELEASE: usize = 2;
    const SHOW: usize = 3;
    const SET_FILE_TYPES: usize = 4;
    const SET_OPTIONS: usize = 9;
    const GET_OPTIONS: usize = 10;
    const SET_TITLE: usize = 17;
    const GET_RESULT: usize = 20;
    const ITEM_NAME: usize = 5;

    /// A kind of file: what the dialog calls it, and its patterns.
    #[repr(C)]
    struct FileKind(*const u16, *const u16);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, how: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(class: *const Guid, outer: *mut c_void, context: u32, interface: *const Guid, out: *mut Com) -> i32;
        fn CoTaskMemFree(memory: *mut c_void);
    }

    unsafe fn entry(com: Com, at: usize) -> *const c_void {
        *(*com).add(at)
    }

    unsafe fn release(com: Com) {
        let f: unsafe extern "system" fn(Com) -> u32 = std::mem::transmute(entry(com, RELEASE));
        f(com);
    }

    unsafe fn ask(dialog: Com, owner: isize, title: &str, files: Option<(&str, &str)>) -> Option<PathBuf> {
        let get_options: unsafe extern "system" fn(Com, *mut u32) -> i32 = std::mem::transmute(entry(dialog, GET_OPTIONS));
        let set_options: unsafe extern "system" fn(Com, u32) -> i32 = std::mem::transmute(entry(dialog, SET_OPTIONS));
        let set_title: unsafe extern "system" fn(Com, *const u16) -> i32 = std::mem::transmute(entry(dialog, SET_TITLE));
        let show: unsafe extern "system" fn(Com, isize) -> i32 = std::mem::transmute(entry(dialog, SHOW));
        let get_result: unsafe extern "system" fn(Com, *mut Com) -> i32 = std::mem::transmute(entry(dialog, GET_RESULT));
        let mut options = 0;
        let wanted = if files.is_some() { MUST_EXIST | KEEP_CURRENT_FOLDER } else { PICK_FOLDERS } | ON_DISK_ONLY;
        if get_options(dialog, &mut options) < 0 || set_options(dialog, options | wanted) < 0 {
            return None;
        }
        if let Some((name, patterns)) = files {
            let set_kinds: unsafe extern "system" fn(Com, u32, *const FileKind) -> i32 = std::mem::transmute(entry(dialog, SET_FILE_TYPES));
            let (name, patterns) = (wide(name), wide(patterns));
            // The dialog copies both. Refused, it lists every file, and the choice is looked at afterwards anyway.
            set_kinds(dialog, 1, &FileKind(name.as_ptr(), patterns.as_ptr()));
        }
        let title = wide(title);
        set_title(dialog, title.as_ptr());
        let mut item: Com = std::ptr::null_mut();
        if show(dialog, owner) < 0 || get_result(dialog, &mut item) < 0 || item.is_null() {
            return None;
        }
        let name_of: unsafe extern "system" fn(Com, u32, *mut *mut u16) -> i32 = std::mem::transmute(entry(item, ITEM_NAME));
        let mut name: *mut u16 = std::ptr::null_mut();
        let got = name_of(item, FILE_PATH, &mut name) >= 0 && !name.is_null();
        let path = got.then(|| {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(name, len));
            CoTaskMemFree(name.cast());
            PathBuf::from(path)
        });
        release(item);
        path
    }

    // SAFETY: Windows' documented way to open its dialog, on a thread of its own; each object is released once, and only
    // the functions named above are called, with the types their header gives.
    unsafe {
        let begun = CoInitializeEx(std::ptr::null_mut(), ONE_THREAD) >= 0;
        let mut dialog: Com = std::ptr::null_mut();
        let made = CoCreateInstance(&FILE_OPEN_DIALOG, std::ptr::null_mut(), IN_PROCESS, &IFILE_OPEN_DIALOG, &mut dialog) >= 0;
        let mut path = None;
        if made && !dialog.is_null() {
            path = ask(dialog, owner, title, files);
            release(dialog);
        }
        if begun {
            CoUninitialize();
        }
        path
    }
}

#[cfg(not(windows))]
pub fn front_window() -> isize {
    0
}

#[cfg(not(windows))]
pub fn pick_folder(_owner: isize) -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn pick_image(_owner: isize) -> Option<PathBuf> {
    None
}
