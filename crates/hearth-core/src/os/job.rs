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

    const JOB_OBJECT_BASIC_AND_IO_ACCOUNTING: i32 = 8;
    const JOB_OBJECT_EXTENDED_LIMIT: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_LIMIT_PRIORITY_CLASS: u32 = 0x20;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    const JOB_OBJECT_QUERY: u32 = 0x0004;
    const JOB_OBJECT_TERMINATE: u32 = 0x0008;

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

        pub fn assign(&self, child: &std::process::Child) -> Result<(), String> {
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
        pub fn assign(&self, _child: &std::process::Child) -> Result<(), String> {
            Ok(())
        }
        pub fn terminate(&self, _exit_code: u32) -> Result<(), String> {
            Err("no job objects on this system".into())
        }
        pub fn active_processes(&self) -> Option<u32> {
            None
        }
        pub fn usage(&self) -> Option<JobUsage> {
            None
        }
    }
}

pub use imp::JobMeter;

#[cfg(all(test, windows))]
mod tests {
    use super::*;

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
