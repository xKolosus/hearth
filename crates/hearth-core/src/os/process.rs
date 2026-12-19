//! Is a process still running? Asked of the kernel directly: no `tasklist` spawned per poll.

use crate::anvil::ProcessProbe;

/// The real [`ProcessProbe`], for `hearth serve`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProbe;

impl ProcessProbe for SystemProbe {
    fn is_alive(&self, pid: u32) -> bool {
        is_pid_alive(pid)
    }
}

#[cfg(windows)]
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    if pid == 0 {
        return false;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn GetExitCodeProcess(handle: *mut core::ffi::c_void, exit_code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }

    // SAFETY: the handle is checked for null, used for one query and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
pub fn is_pid_alive(pid: u32) -> bool {
    pid != 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// When process `pid` started, as a Windows FILETIME (100 ns ticks since 1601, what Claude Code's registry calls
/// `procStart`), so a reused pid is told from the process that wrote a record. `None` when it cannot be read.
#[cfg(windows)]
pub fn process_started_filetime(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn GetProcessTimes(
            handle: *mut core::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }

    // SAFETY: the handle is checked for null, used for one query and closed; the out structs are plain data.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut created = FileTime::default();
        let [mut exited, mut kernel, mut user] = [FileTime::default(); 3];
        let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(handle);
        (ok != 0).then(|| (u64::from(created.high) << 32) | u64::from(created.low))
    }
}

#[cfg(not(windows))]
pub fn process_started_filetime(_pid: u32) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive_and_pid_zero_is_not() {
        assert!(is_pid_alive(std::process::id()));
        assert!(!is_pid_alive(0));
        assert!(SystemProbe.is_alive(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn this_process_has_a_start_time_and_pid_zero_has_none() {
        // FILETIME ticks for 2020-01-01: any process running now started later.
        assert!(process_started_filetime(std::process::id()).is_some_and(|t| t > 132_223_104_000_000_000));
        assert_eq!(process_started_filetime(0), None);
    }
}
