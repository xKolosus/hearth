//! Waiting for a job with a time cap (`hearth run --max-minutes`): when the cap passes, the whole process tree is
//! ended, not just the process `hearth run` started, so no rustc is left running after its cargo. And the same for a short
//! command whose whole output is wanted ([`output_capped`]).

use super::{start_tracked, JobMeter};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::thread::Builder;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(200);
/// How long a finished probe's pipes get to deliver their first line; a grandchild may still hold them open.
const READ_GRACE: Duration = Duration::from_millis(500);
/// Between two looks at whether a command has ended, and the same once its output is over: then it is about to.
const OUTPUT_POLL: Duration = Duration::from_millis(20);
const ENDING_POLL: Duration = Duration::from_millis(1);
/// How long a command that is ended gets to be gone. One that hangs in the system itself (a network drive) may never be.
const GONE_WITHIN: Duration = Duration::from_secs(2);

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
    // Dropping the meter also ends whatever the probe left running behind it.
    let (mut child, meter) = start_tracked(&mut cmd).ok()?;
    let lines = [child.stdout.take().and_then(first_line_of), child.stderr.take().and_then(first_line_of)];
    if wait_capped(&mut child, meter.as_ref(), Some(cap)).ok()? == Waited::TimedOut {
        return None;
    }
    lines.into_iter().flatten().find_map(|rx| rx.recv_timeout(READ_GRACE).ok().flatten())
}

/// What the threads at a command's pipes have to tell.
enum Heard {
    Out(std::io::Result<Vec<u8>>),
    Err(std::io::Result<Vec<u8>>),
    /// Its input could not be written, though it still read.
    NotWritten(std::io::Error),
}

/// Runs `cmd` without a window and gives back all it said, with `input` on its input (nothing there when `None`). `None`:
/// it was not done after `cap`, and was ended with everything it started; what it had said by then is not told, as it may
/// be half of an answer. What a command that ended by itself left running is ended too.
pub fn output_capped(cmd: &mut Command, input: Option<Vec<u8>>, cap: Duration) -> std::io::Result<Option<Output>> {
    let deadline = Instant::now() + cap;
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, mut job) = start_tracked(cmd)?;
    let done = listen(&mut child, input).and_then(|heard| all_said(&mut child, &mut job, &heard, deadline));
    if !matches!(done, Ok(Some(_))) {
        end(&mut child, job.as_ref());
    }
    done
}

/// A thread at each of its pipes. None of them is ever waited for: a pipe can stay open for as long as anyone holds it.
fn listen(child: &mut Child, input: Option<Vec<u8>>) -> std::io::Result<mpsc::Receiver<Heard>> {
    let (tell, heard) = mpsc::channel();
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        let tell = tell.clone();
        Builder::new().spawn(move || {
            // One that ends without reading all of it has had enough. Any other failure is told before the pipe closes, or
            // half of the input would look like all of it.
            if let Err(e) = pipe.write_all(&input) {
                if e.kind() != ErrorKind::BrokenPipe {
                    let _ = tell.send(Heard::NotWritten(e));
                }
            }
        })?;
    }
    if let Some(pipe) = child.stdout.take() {
        read_all(pipe, tell.clone(), Heard::Out)?;
    }
    if let Some(pipe) = child.stderr.take() {
        read_all(pipe, tell, Heard::Err)?;
    }
    Ok(heard)
}

fn read_all(mut pipe: impl Read + Send + 'static, tell: mpsc::Sender<Heard>, which: fn(std::io::Result<Vec<u8>>) -> Heard) -> std::io::Result<()> {
    Builder::new().spawn(move || {
        let mut all = Vec::new();
        let read = pipe.read_to_end(&mut all).map(|_| all);
        let _ = tell.send(which(read));
    })?;
    Ok(())
}

/// Waits until the command has ended and both of its outputs are over. `None`: not by the `deadline`.
fn all_said(child: &mut Child, job: &mut Option<JobMeter>, heard: &mpsc::Receiver<Heard>, deadline: Instant) -> std::io::Result<Option<Output>> {
    let (mut status, mut out, mut err) = (None, None, None);
    loop {
        if status.is_none() {
            status = child.try_wait()?;
            if status.is_some() {
                // Whatever it left running holds its pipes open, and they would never end.
                drop(job.take());
            }
        }
        if let (Some(status), true, true) = (status, out.is_some(), err.is_some()) {
            return Ok(Some(Output { status, stdout: out.unwrap_or_default(), stderr: err.unwrap_or_default() }));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        let poll = if out.is_some() && err.is_some() { ENDING_POLL } else { OUTPUT_POLL };
        let wait = poll.min(deadline - now);
        match heard.recv_timeout(wait) {
            Ok(Heard::Out(read)) => out = Some(read?),
            Ok(Heard::Err(read)) => err = Some(read?),
            Ok(Heard::NotWritten(e)) => return Err(e),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Nobody is left to tell anything, so this would come back at once.
            Err(mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(wait),
        }
    }
}

/// Ends the command with everything it started, and waits a moment until it is gone.
fn end(child: &mut Child, job: Option<&JobMeter>) {
    if !job.is_some_and(|job| job.terminate(TIMED_OUT_EXIT as u32).is_ok()) {
        let _ = child.kill();
    }
    let until = Instant::now() + GONE_WITHIN;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
        std::thread::sleep(ENDING_POLL);
    }
}

/// `None` when Windows gives no thread to read with.
fn first_line_of<R: Read + Send + 'static>(pipe: R) -> Option<mpsc::Receiver<Option<String>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = Builder::new().spawn(move || {
        let first = BufReader::new(pipe)
            .lines()
            .map_while(Result::ok)
            .map(|l| l.trim().to_string())
            .find(|l| !l.is_empty());
        let _ = tx.send(first);
    });
    reader.ok().map(|_| rx)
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

    const ROLE: &str = "HEARTH_CAPPED_STAND_IN";
    const PID_FILE: &str = "HEARTH_CAPPED_STAND_IN_PID";
    const MANY: usize = 5 * 1024 * 1024;
    /// Bytes that the test harness itself never prints.
    const OUT: u8 = 0xFE;
    const ERR: u8 = 0xFD;

    /// No test: the command that the ones below run.
    #[test]
    #[allow(clippy::zombie_processes)]
    fn stand_in() {
        let Ok(role) = std::env::var(ROLE) else { return };
        // Started with this program's own outputs, so it holds them open.
        let leave_a_ping = || {
            let ping = std::process::Command::new("ping.exe").args(["-n", "60", "127.0.0.1"]).spawn().unwrap();
            let file = std::path::PathBuf::from(std::env::var(PID_FILE).unwrap());
            std::fs::write(file.with_extension("tmp"), ping.id().to_string()).unwrap();
            std::fs::rename(file.with_extension("tmp"), file).unwrap();
        };
        match role.as_str() {
            "loud" => {
                std::io::stderr().write_all(&vec![ERR; MANY]).unwrap();
                std::io::stdout().write_all(&vec![OUT; MANY]).unwrap();
                std::io::stdout().flush().unwrap();
                std::process::exit(3);
            }
            "echo" => {
                std::io::copy(&mut std::io::stdin(), &mut std::io::stdout()).unwrap();
                std::io::stdout().flush().unwrap();
            }
            "deaf" => std::thread::sleep(Duration::from_secs(60)),
            "family" => {
                leave_a_ping();
                std::thread::sleep(Duration::from_secs(60));
            }
            "leaves" => leave_a_ping(),
            other => panic!("{other}"),
        }
        std::process::exit(0);
    }

    fn role(role: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "os::capped::tests::stand_in", "--nocapture", "--test-threads=1"]).env(ROLE, role);
        c
    }

    fn count(bytes: &[u8], what: u8) -> usize {
        bytes.iter().filter(|b| **b == what).count()
    }

    fn is_gone_soon(pid: u32) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while crate::os::is_pid_alive(pid) {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    #[test]
    fn all_of_a_long_output_comes_back_with_its_exit_code() {
        let said = output_capped(&mut role("loud"), None, Duration::from_secs(60)).unwrap().expect("it was done in time");
        assert_eq!((count(&said.stdout, OUT), count(&said.stderr, ERR)), (MANY, MANY));
        assert_eq!(said.status.code(), Some(3));
    }

    #[test]
    fn a_long_input_is_written_while_the_output_is_read() {
        let said = output_capped(&mut role("echo"), Some(vec![OUT; MANY]), Duration::from_secs(60)).unwrap().expect("it was done in time");
        assert_eq!(count(&said.stdout, OUT), MANY);
        assert!(said.status.success());
    }

    #[test]
    fn a_command_that_does_not_read_its_input_ends_at_its_cap() {
        let started = Instant::now();
        assert!(output_capped(&mut role("deaf"), Some(vec![0; MANY]), Duration::from_secs(1)).unwrap().is_none());
        assert!(started.elapsed() < Duration::from_secs(20), "not after its 60 seconds");
    }

    #[test]
    fn what_a_command_started_ends_with_it_at_its_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pid");
        // On a busy PC it may need longer to start its own.
        for cap in [2, 8, 30] {
            let done = output_capped(role("family").env(PID_FILE, &file), None, Duration::from_secs(cap)).unwrap();
            assert!(done.is_none(), "what it had said by then is no answer");
            if file.exists() {
                break;
            }
        }
        let pid = std::fs::read_to_string(&file).unwrap().parse().unwrap();
        assert!(is_gone_soon(pid), "the ping it started runs on");
    }

    #[test]
    fn a_command_that_leaves_something_running_is_over_when_it_ends_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pid");
        let started = Instant::now();
        let done = output_capped(role("leaves").env(PID_FILE, &file), None, Duration::from_secs(50)).unwrap();
        assert!(done.expect("it was done in time").status.success());
        assert!(started.elapsed() < Duration::from_secs(40), "it waited for the ping, which has its output open");
        let pid = std::fs::read_to_string(&file).unwrap().parse().unwrap();
        assert!(is_gone_soon(pid));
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
