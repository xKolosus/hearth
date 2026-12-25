//! Opens a file in the program Windows has set for its type, and at its line when that is an editor known here. The
//! paths come from conversations, so only types that are read (documents, pictures, data) go to whatever is set; code
//! goes to an editor or nowhere, as the program set for a script may run it. Only local files that exist are opened,
//! and only on a click.

use crate::format::is_safe_local_path;
use std::path::{Path, PathBuf};

/// Types no program runs.
const READ: [&str; 41] = [
    "md", "markdown", "txt", "log", "json", "jsonl", "toml", "yaml", "yml", "csv", "tsv", "xml", "html", "htm", "svg", "pdf", "png", "jpg",
    "jpeg", "gif", "webp", "bmp", "ico", "avif", "tif", "tiff", "mp4", "webm", "mov", "mkv", "mp3", "wav", "ogg", "flac", "docx", "xlsx",
    "pptx", "odt", "ods", "odp", "rtf",
];
/// Whose editor is taken for code that has none set, in this order.
const TEXT_TYPES: [&str; 3] = [".md", ".json", ".txt"];
/// Editors that can be chosen for code, and are looked for when none is set for text either: the name, and where it
/// installs itself.
pub const EDITORS: [(&str, &str); 3] = [("VS Code", "Microsoft VS Code/Code.exe"), ("Cursor", "cursor/Cursor.exe"), ("Zed", "Zed/Zed.exe")];

/// A program for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// `None` opens the file the way Windows would.
    editor: Option<Editor>,
}

/// An editor that takes "file:line", and what goes before that.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Editor {
    exe: PathBuf,
    flag: Option<&'static str>,
}

/// What Windows has set for a type: the program's name, and its file unless it is a Store app.
type Set = (Option<String>, Option<PathBuf>);

/// Where the editor called `name` is, installed for this user or for everyone.
pub fn find_editor(name: &str) -> Option<PathBuf> {
    let (_, exe) = EDITORS.iter().find(|(n, _)| *n == name)?;
    let mine = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs"));
    let all = std::env::var_os("ProgramFiles").map(PathBuf::from);
    [mine, all].into_iter().flatten().map(|dir| dir.join(exe)).find(|exe| exe.is_file())
}

/// The program for `path`, if one is sure to show it and not run it. `editor`: the one chosen for code, or blank.
pub fn app_for(path: &Path, editor: &str) -> Option<App> {
    let installed = || EDITORS.iter().find_map(|(name, _)| Some((name.to_string(), find_editor(name)?)));
    let chosen = || Some((editor.to_string(), find_editor(editor)?));
    choose(path, &chosen, &windows::set_for, &kind, &installed)
}

fn choose(
    path: &Path,
    chosen: &dyn Fn() -> Option<(String, PathBuf)>,
    set_for: &dyn Fn(&str) -> Set,
    kind: &dyn Fn(PathBuf) -> Option<Editor>,
    installed: &dyn Fn() -> Option<(String, PathBuf)>,
) -> Option<App> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let editor_for = |ext: &str| match set_for(ext) {
        (Some(name), Some(exe)) => Some(App { name, editor: Some(kind(exe)?) }),
        _ => None,
    };
    let dotted = format!(".{ext}");
    // Only for code: a page, a picture or a list keeps the program Windows has for it.
    if !READ.contains(&ext.as_str()) && crate::ui::is_text_previewable(path) {
        if let Some((name, exe)) = chosen() {
            if let Some(editor) = kind(exe) {
                return Some(App { name, editor: Some(editor) });
            }
        }
    }
    if let Some(app) = editor_for(&dotted) {
        return Some(app);
    }
    if READ.contains(&ext.as_str()) {
        if let (Some(name), _) = set_for(&dotted) {
            return Some(App { name, editor: None });
        }
    }
    if !crate::ui::is_text_previewable(path) {
        return None;
    }
    TEXT_TYPES.iter().find_map(|t| editor_for(t)).or_else(|| {
        let (name, exe) = installed()?;
        Some(App { name, editor: Some(kind(exe)?) })
    })
}

/// How the editor at `exe` is told a line; `None` if it is not one known here.
fn kind(exe: PathBuf) -> Option<Editor> {
    // VS Code, and everything built from it.
    let code = exe.parent()?.join("resources/app/product.json").is_file();
    let zed = exe.file_name()?.eq_ignore_ascii_case("Zed.exe");
    (code || zed).then_some(Editor { exe, flag: code.then_some("--goto") })
}

impl App {
    pub fn open(&self, path: &Path, line: Option<u32>) -> Result<(), String> {
        check(path)?;
        let Some(Editor { exe, flag }) = &self.editor else { return windows::open(path) };
        let at = line.map_or_else(|| path.display().to_string(), |line| format!("{}:{line}", path.display()));
        let started = std::process::Command::new(exe).args(*flag).arg(at).spawn();
        started.map(|_| ()).map_err(|e| format!("{} did not start: {e}", self.name))
    }
}

/// Shows Windows' own "Open with" list for a file, which can also set the program for its type.
pub fn choose_app(path: &Path) -> Result<(), String> {
    check(path)?;
    windows::choose_app(path)
}

fn check(path: &Path) -> Result<(), String> {
    if !is_safe_local_path(path) {
        return Err("Refused to open non-local or UNC path.".into());
    }
    if !path.is_file() {
        return Err(format!("Not found: {}", path.display()));
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::Set;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};

    const ASSOCF_INIT_IGNOREUNKNOWN: u32 = 0x400;
    const ASSOCSTR_EXECUTABLE: u32 = 2;
    const ASSOCSTR_FRIENDLYAPPNAME: u32 = 4;
    const OAIF_ALLOW_REGISTRATION: u32 = 1;
    const OAIF_EXEC: u32 = 4;
    const COINIT_APARTMENTTHREADED: u32 = 2;
    const SW_SHOWNORMAL: i32 = 1;

    #[repr(C)]
    struct OpenAsInfo {
        file: *const u16,
        class: *const u16,
        flags: u32,
    }

    #[link(name = "shlwapi")]
    extern "system" {
        fn AssocQueryStringW(flags: u32, what: u32, assoc: *const u16, extra: *const u16, out: *mut u16, len: *mut u32) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(hwnd: *mut c_void, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
        fn SHOpenWithDialog(hwnd: *mut c_void, info: *const OpenAsInfo) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, how: u32) -> i32;
        fn CoUninitialize();
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    pub fn set_for(ext: &str) -> Set {
        let ext = wide(ext.as_ref());
        let ask = |what: u32| {
            let mut out = [0u16; 1024];
            let mut len = out.len() as u32;
            // SAFETY: `ext` ends in a zero, and `len` is the room in `out`.
            let got = unsafe { AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN, what, ext.as_ptr(), null(), out.as_mut_ptr(), &mut len) };
            let text = String::from_utf16_lossy(&out[..out.iter().position(|&c| c == 0).unwrap_or(0)]);
            (got == 0 && !text.is_empty()).then_some(text)
        };
        (ask(ASSOCSTR_FRIENDLYAPPNAME), ask(ASSOCSTR_EXECUTABLE).map(PathBuf::from))
    }

    /// Runs `work` on a thread of its own, as the shell may take a while or show a window, with COM ready for it.
    fn on_shell_thread(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
        let run = move || {
            // SAFETY: undone below on the same thread, if it was done.
            let ready = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED) } >= 0;
            work();
            if ready {
                unsafe { CoUninitialize() };
            }
        };
        std::thread::Builder::new().name("open-with".into()).spawn(run).map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn open(path: &Path) -> Result<(), String> {
        let file = wide(path.as_os_str());
        on_shell_thread(move || {
            // SAFETY: `file` ends in a zero and outlives the call; the rest may be null.
            unsafe { ShellExecuteW(null_mut(), null(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) };
        })
    }

    pub fn choose_app(path: &Path) -> Result<(), String> {
        let file = wide(path.as_os_str());
        on_shell_thread(move || {
            let info = OpenAsInfo { file: file.as_ptr(), class: null(), flags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC };
            // SAFETY: `info` and the path in it outlive the call.
            unsafe { SHOpenWithDialog(null_mut(), &info) };
        })
    }
}

#[cfg(not(windows))]
mod windows {
    use super::Set;
    use std::path::Path;

    pub fn set_for(_ext: &str) -> Set {
        (None, None)
    }

    pub fn open(_path: &Path) -> Result<(), String> {
        Err("Opening files is only wired for Windows".into())
    }

    pub fn choose_app(_path: &Path) -> Result<(), String> {
        Err("Open With is only wired for Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The program for `path` on a PC with Zed set for text, or with only Notepad set for it and VS Code installed.
    fn name(path: &str, zed: bool) -> Option<String> {
        name_with(path, zed, None)
    }

    fn name_with(path: &str, zed: bool, chosen: Option<&str>) -> Option<String> {
        let set = |ext: &str| {
            let (name, exe) = match ext {
                ".md" | ".json" if zed => ("Zed", "Zed.exe"),
                ".rs" => ("Devin", "Devin.exe"),
                ".md" | ".txt" | ".ps1" => ("Notepad", "notepad.exe"),
                ".pdf" => ("Brave", "brave.exe"),
                ".png" => return (Some("Fotos".into()), None),
                ".ts" => return (Some("Movies".into()), None),
                ".py" => ("Python", "py.exe"),
                ".sh" => ("Git", "git-bash.exe"),
                ".jar" => ("Java", "javaw.exe"),
                ".settingcontent-ms" => ("Shell", "shell.dll"),
                _ => return (None, None),
            };
            (Some(name.into()), Some(exe.into()))
        };
        let kind = |exe: PathBuf| ["Zed.exe", "Devin.exe", "Code.exe", "Cursor.exe"].iter().any(|e| exe == Path::new(e)).then_some(Editor { exe, flag: None });
        choose(Path::new(path), &|| chosen.map(|e| (e.into(), format!("{e}.exe").into())), &set, &kind, &|| Some(("VS Code".into(), "Code.exe".into()))).map(|a| a.name)
    }

    #[test]
    fn a_file_opens_in_what_windows_has_set_and_code_never_in_what_could_run_it() {
        for (path, app) in [("a.md", "Zed"), ("a.PDF", "Brave"), ("a.png", "Fotos"), ("a.rs", "Devin"), ("a.txt", "Notepad")] {
            assert_eq!(name(path, true).as_deref(), Some(app), "{path}");
        }
        assert_eq!(name("a.md", false).as_deref(), Some("Notepad"));
        for path in ["a.exe", "a.bat.exe", "a.lnk", "a.jar", "a.settingcontent-ms", "a.md:x.exe", "a.exe.", "README"] {
            assert_eq!(name(path, true), None, "{path}");
        }
        // A runner, a video player or nothing: the editor set for text, else one that is installed.
        for path in ["a.py", "a.sh", "a.ts", "a.ps1", "a.go"] {
            assert_eq!(name(path, true).as_deref(), Some("Zed"), "{path}");
            assert_eq!(name(path, false).as_deref(), Some("VS Code"), "{path}");
        }
    }

    #[test]
    fn only_local_files_that_exist_are_opened() {
        let app = App { name: "x".into(), editor: None };
        assert!(app.open(Path::new(r"\\host\share\a.md"), None).unwrap_err().starts_with("Refused"));
        assert!(app.open(Path::new("D:/no/such/file.md"), None).unwrap_err().starts_with("Not found"));
        assert!(choose_app(Path::new("//host/a.md")).is_err());
    }

    #[test]
    fn the_editor_chosen_for_code_opens_code_and_nothing_else() {
        for path in ["a.rs", "a.py", "a.go", "a.ps1"] {
            assert_eq!(name_with(path, true, Some("Cursor")).as_deref(), Some("Cursor"), "{path}");
        }
        for (path, app) in [("a.md", "Zed"), ("a.pdf", "Brave"), ("a.json", "Zed"), ("a.png", "Fotos")] {
            assert_eq!(name_with(path, true, Some("Cursor")).as_deref(), Some(app), "{path}");
        }
        for path in ["a.exe", "a.lnk", "a.jar"] {
            assert_eq!(name_with(path, true, Some("Cursor")), None, "{path}");
        }
        // One that cannot be told a line, or is no longer there, is passed over.
        assert_eq!(name_with("a.rs", true, Some("Other")).as_deref(), Some("Devin"));
        assert_eq!(find_editor("Notepad"), None);
    }
}
