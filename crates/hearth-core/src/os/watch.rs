//! Folder change notifications, so serve rescans only what changed: `ReadDirectoryChangesW` on one thread per
//! watched root, reporting the changed paths. When Windows' buffer overflows it reports `Overflow`, which means
//! "anything may have changed" (one full walk, later, when Parrots master's rules allow it).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderChange {
    /// Files under the root that were written, created, renamed or removed.
    Paths(Vec<PathBuf>),
    /// Too many changes for the buffer: the caller must assume anything changed.
    Overflow,
}

/// Watches `root` and its subfolders until dropped. Each batch of changes is sent on `tx`; the thread ends when
/// the handle is dropped or `tx`'s receiver is gone.
pub fn watch_folder(root: &Path, tx: Sender<FolderChange>) -> Result<FolderWatch, String> {
    imp::watch(root, tx)
}

pub use imp::FolderWatch;

#[cfg(windows)]
mod imp {
    use super::FolderChange;
    use core::ffi::c_void;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;

    const FILE_LIST_DIRECTORY: u32 = 0x1;
    const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const NOTIFY_FILE_NAME: u32 = 0x1;
    const NOTIFY_DIR_NAME: u32 = 0x2;
    const NOTIFY_SIZE: u32 = 0x8;
    const NOTIFY_LAST_WRITE: u32 = 0x10;
    const INVALID_HANDLE: isize = -1;
    /// 64 KB: the most Windows accepts for a watch that may be on a network share, plenty for local folders.
    const BUFFER_WORDS: usize = 16 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn ReadDirectoryChangesW(
            dir: *mut c_void,
            buffer: *mut c_void,
            len: u32,
            subtree: i32,
            filter: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
        fn CancelIoEx(handle: *mut c_void, overlapped: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn wide(p: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    /// The open folder handle, shared by the watching thread and the owner that cancels it.
    struct Dir(isize);

    impl Drop for Dir {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateFileW, is valid, and is closed only here, once.
            unsafe { CloseHandle(self.0 as *mut c_void) };
        }
    }

    pub struct FolderWatch {
        dir: Arc<Dir>,
        stopped: Arc<AtomicBool>,
    }

    impl Drop for FolderWatch {
        fn drop(&mut self) {
            self.stopped.store(true, Ordering::SeqCst);
            // SAFETY: the handle stays open while `self.dir` lives; cancelling wakes the blocked read on the thread.
            unsafe { CancelIoEx(self.dir.0 as *mut c_void, std::ptr::null_mut()) };
        }
    }

    pub fn watch(root: &Path, tx: Sender<FolderChange>) -> Result<FolderWatch, String> {
        let name = wide(root);
        // SAFETY: `name` is NUL-terminated and outlives the call; the result is checked before use.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_ALL,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if raw.is_null() || raw as isize == INVALID_HANDLE {
            return Err(format!("cannot watch {}: {}", root.display(), std::io::Error::last_os_error()));
        }
        let dir = Arc::new(Dir(raw as isize));
        let stopped = Arc::new(AtomicBool::new(false));
        let (thread_dir, thread_stopped, base) = (Arc::clone(&dir), Arc::clone(&stopped), root.to_path_buf());
        std::thread::spawn(move || read_changes(&thread_dir, &thread_stopped, &base, &tx));
        Ok(FolderWatch { dir, stopped })
    }

    fn read_changes(dir: &Dir, stopped: &AtomicBool, base: &Path, tx: &Sender<FolderChange>) {
        let mut buf = vec![0u32; BUFFER_WORDS];
        let filter = NOTIFY_FILE_NAME | NOTIFY_DIR_NAME | NOTIFY_SIZE | NOTIFY_LAST_WRITE;
        while !stopped.load(Ordering::SeqCst) {
            let mut returned = 0u32;
            // SAFETY: `buf` is DWORD-aligned, writable and `len` bytes long; the call is synchronous, so `buf` and
            // `returned` outlive it.
            let ok = unsafe {
                ReadDirectoryChangesW(
                    dir.0 as *mut c_void,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 4) as u32,
                    1,
                    filter,
                    &mut returned,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || stopped.load(Ordering::SeqCst) {
                return;
            }
            let change = if returned == 0 {
                FolderChange::Overflow
            } else {
                let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_le_bytes()).take(returned as usize).collect();
                FolderChange::Paths(super::parse_notifications(&bytes, base))
            };
            if tx.send(change).is_err() {
                return;
            }
        }
    }
}

/// Reads a buffer of `FILE_NOTIFY_INFORMATION` records (offset to next, action, name length in bytes, UTF-16 name
/// relative to `base`) into full paths, without duplicates. A malformed record ends the list rather than panicking.
fn parse_notifications(bytes: &[u8], base: &Path) -> Vec<PathBuf> {
    let word = |at: usize| -> Option<u32> { bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) };
    let mut out: Vec<PathBuf> = Vec::new();
    let mut at = 0usize;
    loop {
        let (Some(next), Some(name_len)) = (word(at), word(at + 8)) else { break };
        let start = at + 12;
        let Some(raw) = bytes.get(start..start + name_len as usize) else { break };
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let path = base.join(String::from_utf16_lossy(&units));
        if !out.contains(&path) {
            out.push(path);
        }
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    out
}

#[cfg(not(windows))]
mod imp {
    use super::FolderChange;
    use std::path::Path;
    use std::sync::mpsc::Sender;

    pub struct FolderWatch;

    pub fn watch(root: &Path, _tx: Sender<FolderChange>) -> Result<FolderWatch, String> {
        Err(format!("folder watching is Windows-only for now ({})", root.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(next: u32, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut b = Vec::new();
        b.extend(next.to_le_bytes());
        b.extend(3u32.to_le_bytes()); // FILE_ACTION_MODIFIED
        b.extend(((units.len() * 2) as u32).to_le_bytes());
        for u in units {
            b.extend(u.to_le_bytes());
        }
        while b.len() % 4 != 0 {
            b.push(0);
        }
        b
    }

    #[test]
    fn notification_records_become_full_paths_once_each() {
        let base = Path::new("C:/projects");
        let one = record(0, "a/one.jsonl");
        let linked = record(one.len() as u32, "a/one.jsonl");
        assert_eq!(linked.len(), one.len());

        let two = [linked.clone(), record(0, "b/two.jsonl")].concat();
        assert_eq!(parse_notifications(&two, base), vec![base.join("a/one.jsonl"), base.join("b/two.jsonl")]);

        let same_twice = [linked, one].concat();
        assert_eq!(parse_notifications(&same_twice, base), vec![base.join("a/one.jsonl")]);
    }

    #[test]
    fn a_truncated_record_ends_the_list_instead_of_panicking() {
        let mut bytes = record(0, "x.jsonl");
        bytes.truncate(14);
        assert!(parse_notifications(&bytes, Path::new("C:/p")).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_written_under_a_watched_folder_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("proj")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watch = watch_folder(dir.path(), tx).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let file = dir.path().join("proj").join("s.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        let got = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("a change is reported");
        match got {
            FolderChange::Paths(p) => assert!(p.iter().any(|x| x.ends_with("s.jsonl")), "{p:?}"),
            FolderChange::Overflow => {}
        }
    }
}
