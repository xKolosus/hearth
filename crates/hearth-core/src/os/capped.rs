//! Waiting for a job with a time cap (`hearth run --max-minutes`): when the cap passes, the whole process tree is
//! ended, not just the process `hearth run` started, so no rustc is left running after its cargo.

use super::JobMeter;
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(200);

/// The exit code a job stopped at its cap reports, as GNU `timeout` does.
pub const TIMED_OUT_EXIT: i32 = 124;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    Exited(ExitStatus),
    TimedOut,
}

/// Waits for `child`; with a cap, ends its job (or, without a job, the child alone) once the cap passes.
pub fn wait_capped(child: &mut Child, meter: Option<&JobMeter>, cap: Option<Duration>) -> std::io::Result<Waited> {
    let Some(cap) = cap else {
        return child.wait().map(Waited::Exited);
    };
    let deadline = Instant::now() + cap;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Waited::Exited(status));
        }
        let now = Instant::now();
        if now >= deadline {
            let ended_tree = meter.is_some_and(|m| m.terminate(TIMED_OUT_EXIT as u32).is_ok());
            if !ended_tree {
                let _ = child.kill();
            }
            let _ = child.wait();
            return Ok(Waited::TimedOut);
        }
        std::thread::sleep(POLL.min(deadline - now));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn cmd(script: &str) -> std::process::Command {
        let mut c = std::process::Command::new("cmd.exe");
        c.args(["/C", script]);
        crate::model::hide_console_window(&mut c);
        c
    }

    #[test]
    fn a_job_that_ends_within_its_cap_keeps_its_exit_code() {
        let mut child = cmd("exit 3").spawn().unwrap();
        let waited = wait_capped(&mut child, None, Some(Duration::from_secs(30))).unwrap();
        assert!(matches!(waited, Waited::Exited(s) if s.code() == Some(3)), "{waited:?}");
    }

    #[test]
    fn a_job_past_its_cap_is_ended_with_everything_it_started() {
        let meter = JobMeter::new().unwrap();
        let mut child = cmd("ping -n 30 127.0.0.1 >NUL").spawn().unwrap();
        meter.assign(&child).unwrap();
        let started = Instant::now();
        let waited = wait_capped(&mut child, Some(&meter), Some(Duration::from_secs(1))).unwrap();
        assert_eq!(waited, Waited::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10), "stopped near its cap, not after ping's 30 s");
        assert_eq!(meter.active_processes(), Some(0), "cmd and the ping it started are both gone");
    }
}
