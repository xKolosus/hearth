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

/// Ends process `pid` and everything it started, and waits up to 5 s for it to be gone.
pub fn end_process_tree(pid: u32) -> Result<(), String> {
    if pid == 0 || pid == std::process::id() {
        return Err("not a process Hearth may end".into());
    }
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"]);
        c
    } else {
        let mut c = std::process::Command::new("kill");
        c.arg(pid.to_string());
        c
    };
    crate::model::hide_console_window(&mut cmd);
    cmd.output().map_err(|e| format!("could not end process {pid}: {e}"))?;
    for _ in 0..50 {
        if pid_state(pid) == Some(false) || !is_pid_alive(pid) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!("process {pid} did not end"))
}

/// Keeps this program's own input and output from the programs it starts. Whoever reads its output then sees the end the
/// moment this program ends, whatever it started still runs.
pub fn keep_handles_from_children() {
    #[cfg(windows)]
    {
        const HANDLE_FLAG_INHERIT: u32 = 1;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
            fn SetHandleInformation(handle: *mut core::ffi::c_void, mask: u32, flags: u32) -> i32;
        }
        // Input, output and errors: -10, -11 and -12.
        for which in [10u32, 11, 12].map(u32::wrapping_neg) {
            // SAFETY: both calls take any handle; one that is missing or not real is refused.
            unsafe { SetHandleInformation(GetStdHandle(which), HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// Whether process `pid` runs; a pid that cannot be asked about reads as not running. See [`pid_state`].
pub fn is_pid_alive(pid: u32) -> bool {
    pid_state(pid) == Some(true)
}

/// Whether process `pid` runs: `Some(false)` only when the kernel says there is no such process, `None` when it
/// cannot be told (access refused, a failed query). A guard that must never act on a live process treats `None`
/// as running; [`is_pid_alive`] treats it as gone.
#[cfg(windows)]
pub fn pid_state(pid: u32) -> Option<bool> {
    if pid == std::process::id() {
        return Some(true);
    }
    if pid == 0 {
        return Some(false);
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    /// What `OpenProcess` says for a pid no process has.
    const ERROR_INVALID_PARAMETER: u32 = 87;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn GetExitCodeProcess(handle: *mut core::ffi::c_void, exit_code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }

    // SAFETY: the handle is checked for null, used for one query and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return (GetLastError() == ERROR_INVALID_PARAMETER).then_some(false);
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        (ok != 0).then_some(code == STILL_ACTIVE)
    }
}

#[cfg(not(windows))]
pub fn pid_state(pid: u32) -> Option<bool> {
    Some(pid != 0 && std::path::Path::new(&format!("/proc/{pid}")).exists())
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
        assert_eq!(pid_state(std::process::id()), Some(true));
        assert_eq!(pid_state(0), Some(false));
        // No process has this pid (Windows pids are multiples of 4 far below it): told apart from "cannot tell".
        assert_eq!(pid_state(0xFFFF_FFF0), Some(false));
    }

    #[cfg(windows)]
    #[test]
    fn this_process_has_a_start_time_and_pid_zero_has_none() {
        // FILETIME ticks for 2020-01-01: any process running now started later.
        assert!(process_started_filetime(std::process::id()).is_some_and(|t| t > 132_223_104_000_000_000));
        assert_eq!(process_started_filetime(0), None);
    }
}
