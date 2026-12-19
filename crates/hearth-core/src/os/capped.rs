//! Waiting for a job with a time cap (`hearth run --max-minutes`): when the cap passes, the whole process tree is
//! ended, not just the process `hearth run` started, so no rustc is left running after its cargo.

use super::JobMeter;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(200);
/// How long a finished probe's pipes get to deliver their first line; a grandchild may still hold them open.
const READ_GRACE: Duration = Duration::from_millis(500);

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

/// The first non-empty line a short command prints, stdout before stderr. `None` when it fails to start, prints
/// nothing, or is still running after `cap`, in which case it is ended with everything it started. For
/// `--version` probes, which must never hang their caller: some CLIs stall when started without a console.
pub fn first_line_capped(mut cmd: Command, cap: Duration) -> Option<String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    // Dropping the meter also ends whatever the probe left running behind it.
    let meter = JobMeter::new().ok().filter(|m| m.assign(&child).is_ok());
    let lines = [child.stdout.take().map(first_line_of), child.stderr.take().map(first_line_of)];
    if wait_capped(&mut child, meter.as_ref(), Some(cap)).ok()? == Waited::TimedOut {
        return None;
    }
    lines.into_iter().flatten().find_map(|rx| rx.recv_timeout(READ_GRACE).ok().flatten())
}

fn first_line_of<R: Read + Send + 'static>(pipe: R) -> mpsc::Receiver<Option<String>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let first = BufReader::new(pipe)
            .lines()
            .map_while(Result::ok)
            .map(|l| l.trim().to_string())
            .find(|l| !l.is_empty());
        let _ = tx.send(first);
    });
    rx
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

    #[test]
    fn a_probe_gets_its_first_line_from_stdout_or_else_stderr() {
        let cap = Duration::from_secs(20);
        assert_eq!(first_line_capped(cmd("echo. & echo tool 1.6.1& echo second"), cap).as_deref(), Some("tool 1.6.1"));
        assert_eq!(first_line_capped(cmd("echo only-err 1>&2"), cap).as_deref(), Some("only-err"));
        assert_eq!(first_line_capped(cmd("exit 0"), cap), None);
        assert_eq!(first_line_capped(std::process::Command::new("no-such-hearth-probe.exe"), cap), None);
    }

    #[test]
    fn a_probe_that_hangs_gives_up_at_its_cap() {
        let started = Instant::now();
        let got = first_line_capped(cmd("echo starting& ping -n 30 127.0.0.1 >NUL"), Duration::from_secs(1));
        assert_eq!(got, None, "a probe still running at its cap is unknown, not its partial output");
        assert!(started.elapsed() < Duration::from_secs(10), "returned near the cap, not after ping's 30 s");
    }
}
