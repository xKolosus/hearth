//! Measuring a job's whole process tree (cargo and every rustc it starts) with a Windows job object: total CPU
//! time, peak committed memory and disk traffic. The job is closed with kill-on-close, so when `hearth run` dies or
//! is stopped with Ctrl+C, the build it started dies with it.

/// What a finished job used, summed over its process tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JobUsage {
    pub cpu_secs: f64,
    pub peak_ram_mb: f64,
    pub io_mb: f64,
}

#[cfg(windows)]
mod imp {
    use super::JobUsage;
    use core::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_ops: u64,
        write_ops: u64,
        other_ops: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimit {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimit {
        basic: BasicLimit,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct BasicAccounting {
        total_user_time: i64,
        total_kernel_time: i64,
        this_period_user_time: i64,
        this_period_kernel_time: i64,
        page_faults: u32,
        total_processes: u32,
        active_processes: u32,
        terminated_processes: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct BasicAndIoAccounting {
        basic: BasicAccounting,
        io: IoCounters,
    }

    const JOB_OBJECT_BASIC_PROCESS_ID_LIST: i32 = 3;
    const JOB_OBJECT_BASIC_AND_IO_ACCOUNTING: i32 = 8;
    const JOB_OBJECT_EXTENDED_LIMIT: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_LIMIT_PRIORITY_CLASS: u32 = 0x20;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const TH32CS_SNAPTHREAD: u32 = 0x0004;
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const JOB_OBJECT_QUERY: u32 = 0x0004;
    const JOB_OBJECT_TERMINATE: u32 = 0x0008;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    /// What `OpenProcess` says for a pid no process has.
    const ERROR_INVALID_PARAMETER: i32 = 87;
    /// The list did not fit.
    const ERROR_MORE_DATA: i32 = 234;

    #[repr(C)]
    #[derive(Default)]
    struct ThreadEntry {
        size: u32,
        usage: u32,
        thread: u32,
        process: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    /// Lets a program that was started frozen run.
    fn let_run(child: &Child) -> std::io::Result<()> {
        // SAFETY: the child's handle is live for the call and may do anything with its process.
        if unsafe { NtResumeProcess(child.as_raw_handle() as *mut c_void) } == 0 {
            return Ok(());
        }
        let_threads_run(child.id())
    }

    /// The same, thread by thread. Windows lists the threads of all programs for it, which takes some 30 ms.
    pub(super) fn let_threads_run(process: u32) -> std::io::Result<()> {
        // SAFETY: plain calls; the snapshot is checked and closed, `entry` is a THREADENTRY32 with its size set, and
        // each thread handle is checked, used and closed.
        unsafe {
            let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if threads as isize == -1 {
                return Err(std::io::Error::last_os_error());
            }
            let mut entry = ThreadEntry { size: std::mem::size_of::<ThreadEntry>() as u32, ..Default::default() };
            let (mut more, mut runs) = (Thread32First(threads, &mut entry), false);
            while more != 0 {
                if entry.process == process {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.thread);
                    if !thread.is_null() {
                        runs |= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
                more = Thread32Next(threads, &mut entry);
            }
            CloseHandle(threads);
            if runs { Ok(()) } else { Err(std::io::Error::other("Windows did not let the program run")) }
        }
    }

    /// Whether process `pid` runs and is more than the console that Windows puts behind a program: that one comes a moment
    /// after its program and goes a moment after it. What cannot be told counts as running.
    fn is_no_console(pid: u32) -> bool {
        // SAFETY: the handle is checked for null, used for two queries and closed; `name` holds as many characters as `len`
        // says, and Windows writes back how many it used.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER);
            }
            let mut exit_code = 0u32;
            let ended = GetExitCodeProcess(process, &mut exit_code) != 0 && exit_code != STILL_ACTIVE;
            let mut name = [0u16; 1024];
            let mut len = name.len() as u32;
            let named = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) != 0;
            CloseHandle(process);
            !ended && !(named && is_console_host(&String::from_utf16_lossy(&name[..(len as usize).min(name.len())])))
        }
    }

    /// Whether this is the console program in Windows' own folder. One of that name anywhere else is a program like any other.
    pub(super) fn is_console_host(program: &str) -> bool {
        let program = program.strip_prefix(r"\\?\").unwrap_or(program);
        system_folder().is_some_and(|folder| program.to_lowercase() == format!(r"{folder}\conhost.exe").to_lowercase())
    }

    /// Such as `C:\Windows\System32`.
    pub(super) fn system_folder() -> Option<String> {
        let mut name = [0u16; 1024];
        // SAFETY: `name` holds as many characters as said. The answer is how many were written, or how many it would take.
        let len = unsafe { GetSystemDirectoryW(name.as_mut_ptr(), name.len() as u32) } as usize;
        (len > 0 && len < name.len()).then(|| String::from_utf16_lossy(&name[..len]))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *mut c_void, len: u32) -> i32;
        fn QueryInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
            ret: *mut u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
        fn OpenJobObjectW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut c_void;
        fn Thread32First(snapshot: *mut c_void, entry: *mut ThreadEntry) -> i32;
        fn Thread32Next(snapshot: *mut c_void, entry: *mut ThreadEntry) -> i32;
        fn OpenThread(access: u32, inherit: i32, thread: u32) -> *mut c_void;
        fn ResumeThread(thread: *mut c_void) -> u32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(process: *mut c_void, exit_code: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, len: *mut u32) -> i32;
        fn GetSystemDirectoryW(name: *mut u16, len: u32) -> u32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        /// Lets every thread of the process run. 0 when it did.
        fn NtResumeProcess(process: *mut c_void) -> i32;
    }

    pub struct JobMeter {
        handle: *mut c_void,
    }

    // SAFETY: a job handle may be used from any thread.
    unsafe impl Send for JobMeter {}

    impl JobMeter {
        pub fn new() -> Result<Self, String> {
            Self::create(None)
        }

        /// A job other processes can open by `name` (see [`JobMeter::open`]), e.g. serve ending a stalled run.
        pub fn named(name: &str) -> Result<Self, String> {
            Self::create(Some(name))
        }

        /// Opens an existing named job to query and end it; `None` if no such job exists.
        pub fn open(name: &str) -> Option<Self> {
            let name = wide(name);
            // SAFETY: `name` is NUL-terminated and outlives the call; the handle is checked and owned.
            let handle = unsafe { OpenJobObjectW(JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE, 0, name.as_ptr()) };
            (!handle.is_null()).then_some(JobMeter { handle })
        }

        fn create(name: Option<&str>) -> Result<Self, String> {
            let name = name.map(wide);
            let name_ptr = name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
            // SAFETY: default security; `name_ptr` is null or NUL-terminated and outlives the call; the handle is
            // checked and owned by the meter.
            let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), name_ptr) };
            if handle.is_null() {
                return Err("CreateJobObjectW failed".into());
            }
            let meter = JobMeter { handle };
            meter.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0)?;
            Ok(meter)
        }

        /// Everything in the job runs one step below normal priority, so the windows the person works in answer
        /// first while the PC is busy. With nothing else to do it takes no longer.
        pub fn windows_first(&self) -> Result<(), String> {
            self.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS)
        }

        fn limit(&self, flags: u32, priority_class: u32) -> Result<(), String> {
            let mut info = ExtendedLimit::default();
            info.basic.limit_flags = flags;
            info.basic.priority_class = priority_class;
            // SAFETY: `info` is a JOBOBJECT_EXTENDED_LIMIT_INFORMATION of the size passed.
            let ok = unsafe {
                SetInformationJobObject(
                    self.handle,
                    JOB_OBJECT_EXTENDED_LIMIT,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of::<ExtendedLimit>() as u32,
                )
            };
            if ok == 0 {
                return Err("SetInformationJobObject failed".into());
            }
            Ok(())
        }

        /// Starts `cmd` in this job; false beside it when Windows refused the job, and it runs outside. It starts
        /// frozen and runs only once it is in: a wrapper such as Git's `bash.exe` starts the real program within
        /// milliseconds, and on a busy PC that one was gone before the job got hold of it.
        pub fn start(&self, cmd: &mut Command, hidden: bool) -> std::io::Result<(Child, bool)> {
            self.start_late(cmd, hidden, || ())
        }

        /// `before` runs while the program is still frozen.
        pub(super) fn start_late(&self, cmd: &mut Command, hidden: bool, before: impl FnOnce()) -> std::io::Result<(Child, bool)> {
            cmd.creation_flags(CREATE_SUSPENDED | if hidden { CREATE_NO_WINDOW } else { 0 });
            let mut child = cmd.spawn()?;
            before();
            let inside = self.assign(&child).is_ok();
            if let Err(e) = let_run(&child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            Ok((child, inside))
        }

        pub fn assign(&self, child: &Child) -> Result<(), String> {
            // SAFETY: both handles are live for the call.
            let ok = unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle() as *mut c_void) };
            if ok == 0 {
                Err("AssignProcessToJobObject failed".into())
            } else {
                Ok(())
            }
        }

        /// Ends every process in the job (cargo and each rustc it started) with `exit_code`.
        pub fn terminate(&self, exit_code: u32) -> Result<(), String> {
            // SAFETY: the meter owns a live job handle.
            if unsafe { TerminateJobObject(self.handle, exit_code) } == 0 {
                Err("TerminateJobObject failed".into())
            } else {
                Ok(())
            }
        }

        /// Ends every process in the job and waits up to `within` until none is left. True only when the job is
        /// confirmed empty.
        pub fn end_and_confirm(&self, within: std::time::Duration) -> bool {
            let _ = self.terminate(1);
            let deadline = std::time::Instant::now() + within;
            loop {
                if self.active_processes() == Some(0) {
                    return true;
                }
                if std::time::Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }

        /// How many processes in the job are still running.
        pub fn active_processes(&self) -> Option<u32> {
            let mut acct = BasicAndIoAccounting::default();
            // SAFETY: the buffer is the documented struct for this class, of the size passed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JOB_OBJECT_BASIC_AND_IO_ACCOUNTING,
                    &mut acct as *mut _ as *mut c_void,
                    std::mem::size_of::<BasicAndIoAccounting>() as u32,
                    std::ptr::null_mut(),
                ) != 0
            };
            ok.then_some(acct.basic.active_processes)
        }

        /// [`JobMeter::active_processes`] without the consoles that Windows puts behind programs. Those come and go a little
        /// later than the programs, so with them two looks at the same programs can give two counts.
        pub fn active_non_console_processes(&self) -> Option<u32> {
            Some(self.process_ids()?.into_iter().filter(|pid| is_no_console(*pid)).count() as u32)
        }

        fn process_ids(&self) -> Option<Vec<u32>> {
            // Two 32-bit numbers, how many are in the job and how many are listed, then the ids, each as wide as a pointer.
            const HEAD: usize = 8 / std::mem::size_of::<usize>();
            let mut room = 64;
            // More may start between two asks.
            for _ in 0..8 {
                let mut list = vec![0usize; HEAD + room];
                // SAFETY: `list` is as long as said, and laid out as a JOBOBJECT_BASIC_PROCESS_ID_LIST with `room` ids.
                let ok = unsafe {
                    QueryInformationJobObject(
                        self.handle,
                        JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                        list.as_mut_ptr().cast(),
                        std::mem::size_of_val(&list[..]) as u32,
                        std::ptr::null_mut(),
                    ) != 0
                };
                if !ok && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_MORE_DATA) {
                    return None;
                }
                // SAFETY: the list begins with these two, and `usize` is aligned for them.
                let listed = unsafe { *list.as_ptr().cast::<u32>().add(1) } as usize;
                // A full list may not be all of them.
                if ok && listed < room {
                    return Some(list[HEAD..HEAD + listed].iter().map(|pid| *pid as u32).collect());
                }
                room *= 2;
            }
            None
        }

        pub fn usage(&self) -> Option<JobUsage> {
            let mut acct = BasicAndIoAccounting::default();
            let mut ext = ExtendedLimit::default();
            // SAFETY: each buffer is the documented struct for its class, of the size passed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JOB_OBJECT_BASIC_AND_IO_ACCOUNTING,
                    &mut acct as *mut _ as *mut c_void,
                    std::mem::size_of::<BasicAndIoAccounting>() as u32,
                    std::ptr::null_mut(),
                ) != 0
                    && QueryInformationJobObject(
                        self.handle,
                        JOB_OBJECT_EXTENDED_LIMIT,
                        &mut ext as *mut _ as *mut c_void,
                        std::mem::size_of::<ExtendedLimit>() as u32,
                        std::ptr::null_mut(),
                    ) != 0
            };
            if !ok {
                return None;
            }
            const HUNDRED_NS: f64 = 10_000_000.0;
            const MB: f64 = 1024.0 * 1024.0;
            Some(JobUsage {
                cpu_secs: (acct.basic.total_user_time + acct.basic.total_kernel_time) as f64 / HUNDRED_NS,
                peak_ram_mb: ext.peak_job_memory_used as f64 / MB,
                io_mb: (acct.io.read_bytes + acct.io.write_bytes) as f64 / MB,
            })
        }
    }

    impl Drop for JobMeter {
        fn drop(&mut self) {
            // SAFETY: the meter owns the handle; closing it ends any process still in the job.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::JobUsage;

    /// No job objects here yet: the child runs unmeasured and nothing is learned from it.
    pub struct JobMeter;

    impl JobMeter {
        pub fn new() -> Result<Self, String> {
            Ok(JobMeter)
        }
        pub fn named(_name: &str) -> Result<Self, String> {
            Ok(JobMeter)
        }
        pub fn open(_name: &str) -> Option<Self> {
            None
        }
        pub fn windows_first(&self) -> Result<(), String> {
            Ok(())
        }
        pub fn end_and_confirm(&self, _within: std::time::Duration) -> bool {
            false
        }
        pub fn start(&self, cmd: &mut std::process::Command, _hidden: bool) -> std::io::Result<(std::process::Child, bool)> {
            cmd.spawn().map(|child| (child, false))
        }
        pub fn assign(&self, _child: &std::process::Child) -> Result<(), String> {
            Ok(())
        }
        pub fn terminate(&self, _exit_code: u32) -> Result<(), String> {
            Err("no job objects on this system".into())
        }
        pub fn active_processes(&self) -> Option<u32> {
            None
        }
        pub fn active_non_console_processes(&self) -> Option<u32> {
            None
        }
        pub fn usage(&self) -> Option<JobUsage> {
            None
        }
    }
}

pub use imp::JobMeter;

/// Starts `cmd` without a window and in a job of its own: ending or dropping the job ends all it started. Without the
/// job where Windows refuses one.
pub fn start_tracked(cmd: &mut std::process::Command) -> std::io::Result<(std::process::Child, Option<JobMeter>)> {
    let Ok(job) = JobMeter::new() else {
        crate::model::hide_console_window(cmd);
        return cmd.spawn().map(|child| (child, None));
    };
    job.start(cmd, true).map(|(child, inside)| (child, inside.then_some(job)))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_starts_at_once_is_in_the_job_however_late_the_job_gets_hold_of_it() {
        let meter = JobMeter::new().unwrap();
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", "ping", "-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null());
        let late = || std::thread::sleep(std::time::Duration::from_millis(500));
        let (mut child, inside) = meter.start_late(&mut cmd, true, late).unwrap();
        assert!(inside);
        let started = std::time::Instant::now();
        while meter.active_processes() < Some(2) {
            assert!(started.elapsed().as_secs() < 20, "ping runs outside the job");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(meter.end_and_confirm(std::time::Duration::from_secs(20)));
        child.wait().unwrap();
    }

    /// What is left when Windows does not let the whole program run at once.
    #[test]
    fn a_frozen_program_can_be_let_run_thread_by_thread() {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW and CREATE_SUSPENDED.
        let mut child = std::process::Command::new("cmd.exe").args(["/C", "exit 7"]).creation_flags(0x0800_0000 | 0x4).spawn().unwrap();
        let let_run = imp::let_threads_run(child.id());
        if let_run.is_err() {
            let _ = child.kill();
        }
        assert_eq!(child.wait().unwrap().code(), Some(7), "{let_run:?}");
    }

    #[test]
    fn the_console_behind_a_hidden_program_is_not_counted_as_one_of_its_programs() {
        let meter = JobMeter::new().unwrap();
        let mut cmd = std::process::Command::new("cmd.exe");
        // Longer than the test waits; the job ends it.
        cmd.args(["/C", "ping", "-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null());
        let (mut child, inside) = meter.start(&mut cmd, true).unwrap();
        assert!(inside);
        let started = std::time::Instant::now();
        while meter.active_processes() < Some(3) {
            assert!(started.elapsed().as_secs() < 20, "cmd, ping and their console: {:?}", meter.active_processes());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(meter.active_non_console_processes(), Some(2), "cmd and ping");
        assert!(meter.end_and_confirm(std::time::Duration::from_secs(20)));
        assert_eq!(meter.active_non_console_processes(), Some(0));
        child.wait().unwrap();
    }

    #[test]
    fn only_windows_own_console_program_is_taken_for_one() {
        let own = format!(r"{}\conhost.exe", imp::system_folder().unwrap());
        for console in [own.clone(), own.to_uppercase(), own.to_lowercase(), format!(r"\\?\{own}")] {
            assert!(imp::is_console_host(&console), "{console}");
        }
        let below = format!(r"{own}\serve.exe");
        for other in [r"C:\tools\conhost.exe", r"C:\tools\myconhost.exe", below.as_str(), "conhost.exe", "conhost", ""] {
            assert!(!imp::is_console_host(other), "{other}");
        }
    }

    #[test]
    fn a_metered_child_reports_its_cpu_and_memory() {
        let meter = JobMeter::new().unwrap();
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", "exit 0"]);
        crate::model::hide_console_window(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        // The child may finish before it is assigned; the query must still answer.
        let _ = meter.assign(&child);
        child.wait().unwrap();
        let u = meter.usage().expect("job accounting");
        assert!(u.cpu_secs >= 0.0 && u.peak_ram_mb >= 0.0 && u.io_mb >= 0.0);
    }

    #[test]
    fn a_job_that_lets_the_windows_go_first_runs_below_normal_and_still_dies_with_its_meter() {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetPriorityClass(process: *mut core::ffi::c_void) -> u32;
        }
        let meter = JobMeter::new().unwrap();
        meter.windows_first().unwrap();
        let mut cmd = std::process::Command::new("ping.exe");
        cmd.args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null());
        crate::model::hide_console_window(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        meter.assign(&child).unwrap();
        // SAFETY: the child's handle is live until `child` is dropped.
        assert_eq!(unsafe { GetPriorityClass(child.as_raw_handle() as *mut _) }, 0x4000);
        drop(meter);
        let closed = std::time::Instant::now();
        child.wait().unwrap();
        assert!(closed.elapsed().as_secs() < 30, "closing the job ended it, long before its 60 seconds");
    }
}
