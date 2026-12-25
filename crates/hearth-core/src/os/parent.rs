//! Which program started this one.

/// The process that started this one, or `None` when the system does not say. It may have ended since.
#[cfg(not(windows))]
pub fn parent_pid() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

/// The process that started this one, or `None` when the system does not say. It may have ended since.
#[cfg(windows)]
pub fn parent_pid() -> Option<u32> {
    use std::ffi::c_void;
    const TH32CS_SNAPPROCESS: u32 = 2;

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
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    let me = std::process::id();
    let mut parent = None;
    // SAFETY: the entry says its own size, as Windows asks; the snapshot is closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == -1 {
            return None;
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if entry.pid == me {
                parent = Some(entry.parent);
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    parent.filter(|p| *p != 0)
}
