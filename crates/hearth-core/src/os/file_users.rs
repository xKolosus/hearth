//! Which running processes have a file open, asked of Windows' Restart Manager: read-only, the file is neither
//! opened nor locked by the asking, so a process about to take it is never in the way. What agy's open sign rests
//! on: an agy process keeps `presence/<conversation>.lock` open while it has that conversation.

use std::path::Path;

/// The pids of the running processes that have `path` open; empty when none has (or it does not exist). An error
/// when Windows cannot be asked. A relative path is taken from the current directory: Restart Manager matches the
/// full path, so it is made absolute first (a relative one would match no process).
#[cfg(windows)]
pub fn file_users(path: &Path) -> Result<Vec<u32>, String> {
    use std::os::windows::ffi::OsStrExt;

    let full = std::path::absolute(path).map_err(|e| format!("who has {} open: {e}", path.display()))?;
    let path = full.as_path();

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UniqueProcess {
        pid: u32,
        start_low: u32,
        start_high: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ProcessInfo {
        process: UniqueProcess,
        app_name: [u16; 256],
        service_name: [u16; 64],
        app_type: u32,
        app_status: u32,
        ts_session: u32,
        restartable: i32,
    }

    #[link(name = "rstrtmgr", kind = "raw-dylib")]
    extern "system" {
        fn RmStartSession(handle: *mut u32, flags: u32, key: *mut u16) -> u32;
        fn RmEndSession(handle: u32) -> u32;
        fn RmRegisterResources(
            handle: u32,
            n_files: u32,
            files: *const *const u16,
            n_apps: u32,
            apps: *const UniqueProcess,
            n_services: u32,
            services: *const *const u16,
        ) -> u32;
        fn RmGetList(handle: u32, needed: *mut u32, n: *mut u32, infos: *mut ProcessInfo, reasons: *mut u32) -> u32;
    }

    const ERROR_MORE_DATA: u32 = 234;
    /// `CCH_RM_SESSION_KEY` (a GUID's 32 hex digits) and its terminator.
    const KEY_LEN: usize = 33;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut key = [0u16; KEY_LEN];
    let mut handle = 0u32;
    // SAFETY: every pointer handed over points at live, correctly sized buffers for the call's length; the session
    // is ended on every path out.
    unsafe {
        let r = RmStartSession(&mut handle, 0, key.as_mut_ptr());
        if r != 0 {
            return Err(format!("restart manager session: error {r}"));
        }
        let result = (|| {
            let files = [wide.as_ptr()];
            let r = RmRegisterResources(handle, 1, files.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null());
            if r != 0 {
                return Err(format!("restart manager register {}: error {r}", path.display()));
            }
            // The list may grow between asking its size and reading it: ask again a few times.
            let mut infos: Vec<ProcessInfo> = Vec::new();
            for _ in 0..4 {
                let (mut needed, mut n, mut reasons) = (0u32, infos.len() as u32, 0u32);
                let r = RmGetList(handle, &mut needed, &mut n, infos.as_mut_ptr(), &mut reasons);
                match r {
                    0 => return Ok(infos[..n as usize].iter().map(|i| i.process.pid).collect()),
                    ERROR_MORE_DATA => {
                        let blank = ProcessInfo {
                            process: UniqueProcess { pid: 0, start_low: 0, start_high: 0 },
                            app_name: [0; 256],
                            service_name: [0; 64],
                            app_type: 0,
                            app_status: 0,
                            ts_session: 0,
                            restartable: 0,
                        };
                        infos = vec![blank; needed as usize + 1];
                    }
                    r => return Err(format!("restart manager list {}: error {r}", path.display())),
                }
            }
            Err(format!("restart manager list {}: it kept changing", path.display()))
        })();
        RmEndSession(handle);
        result
    }
}

#[cfg(not(windows))]
pub fn file_users(path: &Path) -> Result<Vec<u32>, String> {
    Err(format!("who has {} open: not supported here", path.display()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_file_this_process_holds_lists_it_and_a_closed_one_lists_no_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("presence.lock");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(file_users(&path).unwrap(), Vec::<u32>::new());
        let held = std::fs::File::open(&path).unwrap();
        assert_eq!(file_users(&path).unwrap(), vec![std::process::id()]);
        drop(held);
        assert!(file_users(&path).unwrap().is_empty());
        assert!(file_users(&dir.path().join("missing.lock")).unwrap_or_default().is_empty());
    }

    #[test]
    fn a_relative_path_is_asked_about_as_the_file_it_names() {
        let dir = tempfile::Builder::new().prefix(".file-users-").tempdir_in(".").unwrap();
        let name = dir.path().file_name().unwrap();
        let relative = Path::new(name).join("presence.lock");
        assert!(relative.is_relative());
        std::fs::write(&relative, b"").unwrap();
        let held = std::fs::File::open(&relative).unwrap();
        assert_eq!(file_users(&relative).unwrap(), vec![std::process::id()]);
        drop(held);
        assert!(file_users(&relative).unwrap().is_empty());
    }
}
