//! Stopping a headless agent run from another thread, and how a run ended. The run's process tree lives in a job
//! object (as `hearth run` does for a build), so a stop ends the CLI and everything it started: shells, tools and
//! MCP servers, not just the top process.

use crate::os::JobMeter;
use crate::runner::{Ask, AskReply};
use std::io::{self, Write};
use std::process::{Child, ChildStdin, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The exit code a stopped tree is given (130, as a shell reports Ctrl+C).
const STOPPED_EXIT_CODE: u32 = 130;

/// How often the run's thread checks whether its process exited. Short, so a run's end shows at once.
const WAIT_POLL: Duration = Duration::from_millis(50);

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// The CLI exited cleanly.
    Completed,
    /// The CLI exited with an error. `None` when it has no exit code (ended by a signal).
    Failed { exit_code: Option<i32> },
    /// The user stopped it.
    StoppedByUser,
}

impl RunOutcome {
    /// Classifies a finished process. A stop wins over the exit code: a stopped tree exits with whatever code the
    /// stop gave it, and that is not the CLI failing.
    pub fn from_exit(stop_requested: bool, success: bool, exit_code: Option<i32>) -> Self {
        if stop_requested {
            RunOutcome::StoppedByUser
        } else if success {
            RunOutcome::Completed
        } else {
            RunOutcome::Failed { exit_code }
        }
    }

    /// The status the ledger records: the CLI's own report when it completed, otherwise how it ended.
    pub fn ledger_status(self, reported: &str) -> String {
        match self {
            RunOutcome::Completed => reported.to_string(),
            RunOutcome::Failed { exit_code } => format!("EXIT({})", exit_code.unwrap_or(-1)),
            RunOutcome::StoppedByUser => "STOPPED".to_string(),
        }
    }

    /// A short word for the UI.
    pub fn label(self) -> &'static str {
        match self {
            RunOutcome::Completed => "Finished",
            RunOutcome::Failed { .. } => "Failed",
            RunOutcome::StoppedByUser => "Stopped",
        }
    }
}

/// A handle to stop one run. Clones share the run: the UI keeps one, the run's thread another.
#[derive(Clone, Default)]
pub struct RunControl {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    stop_requested: AtomicBool,
    tree: Mutex<Option<ProcessTree>>,
    /// Someone is there to answer what the run asks.
    answers: bool,
    /// The run's input while its turn is open.
    input: Mutex<Option<ChildStdin>>,
}

/// The run's top process and the job that holds everything it starts.
struct ProcessTree {
    child: Child,
    /// `None` where no job could be made or Windows refused the assignment; then only the top process is ended.
    job: Option<JobMeter>,
}

impl ProcessTree {
    fn end(&mut self) {
        if let Some(job) = &self.job {
            let _ = job.terminate(STOPPED_EXIT_CODE);
        }
        // Also covers a run outside any job; harmless when the job already ended it.
        let _ = self.child.kill();
    }
}

impl std::fmt::Debug for RunControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunControl").field("stop_requested", &self.is_stop_requested()).finish()
    }
}

impl RunControl {
    pub fn new() -> Self {
        Self::default()
    }

    /// For a run that a person watches and can answer: Claude then asks instead of being refused.
    pub fn answering() -> Self {
        RunControl { shared: Arc::new(Shared { answers: true, ..Shared::default() }) }
    }

    pub(crate) fn can_answer(&self) -> bool {
        self.shared.answers
    }

    /// Keeps the run's input open and writes `first` to it, on its own thread: a prompt can be longer than the pipe.
    pub(crate) fn open_input(&self, stdin: ChildStdin, first: String) {
        *self.input() = Some(stdin);
        let control = self.clone();
        std::thread::spawn(move || control.write_input(&first));
    }

    /// The turn is over: the CLI ends once its input does.
    pub(crate) fn close_input(&self) {
        self.input().take();
    }

    /// Answers a request; false when the run is no longer there to hear it.
    pub fn answer(&self, ask: &Ask, reply: &AskReply) -> bool {
        self.write_input(&format!("{}\n", ask.response(reply)))
    }

    pub(crate) fn write_input(&self, text: &str) -> bool {
        self.input().as_mut().is_some_and(|pipe| pipe.write_all(text.as_bytes()).and_then(|()| pipe.flush()).is_ok())
    }

    fn input(&self) -> MutexGuard<'_, Option<ChildStdin>> {
        self.shared.input.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Asks the run to stop and ends its whole process tree now. A stop before the process started ends it as
    /// soon as it is adopted. Stopping twice, or after the run ended, does nothing more.
    pub fn stop(&self) {
        self.shared.stop_requested.store(true, Ordering::SeqCst);
        if let Some(tree) = self.lock().as_mut() {
            tree.end();
        }
    }

    pub fn is_stop_requested(&self) -> bool {
        self.shared.stop_requested.load(Ordering::SeqCst)
    }

    /// Takes charge of a just-spawned run (its pipes already taken): puts it in a job so a stop ends everything it
    /// starts. Dropping the last handle while it runs ends the tree too, as the job is closed with kill-on-close.
    pub(crate) fn adopt(&self, child: Child) {
        let job = JobMeter::new().ok().filter(|job| job.assign(&child).is_ok());
        let mut guard = self.lock();
        *guard = Some(ProcessTree { child, job });
        // A stop that came while the process was starting found nothing to end.
        if self.is_stop_requested() {
            if let Some(tree) = guard.as_mut() {
                tree.end();
            }
        }
    }

    /// Waits for the adopted process to exit. The lock is held only for each quick check, so `stop` never waits
    /// behind a running process. Once it exits, its job is closed, which ends anything the CLI left behind.
    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        loop {
            {
                let mut guard = self.lock();
                let Some(tree) = guard.as_mut() else {
                    return Err(io::Error::other("no process to wait for"));
                };
                if let Some(status) = tree.child.try_wait()? {
                    guard.take();
                    return Ok(status);
                }
            }
            std::thread::sleep(WAIT_POLL);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<ProcessTree>> {
        // A panic elsewhere must not make a run unstoppable.
        self.shared.tree.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_wins_over_the_exit_code() {
        assert_eq!(RunOutcome::from_exit(true, false, Some(130)), RunOutcome::StoppedByUser);
        assert_eq!(RunOutcome::from_exit(true, true, Some(0)), RunOutcome::StoppedByUser);
        assert_eq!(RunOutcome::from_exit(false, true, Some(0)), RunOutcome::Completed);
        assert_eq!(RunOutcome::from_exit(false, false, Some(2)), RunOutcome::Failed { exit_code: Some(2) });
    }

    #[test]
    fn the_ledger_records_how_a_run_ended() {
        assert_eq!(RunOutcome::Completed.ledger_status("SUCCESS"), "SUCCESS");
        assert_eq!(RunOutcome::Failed { exit_code: Some(3) }.ledger_status("SUCCESS"), "EXIT(3)");
        assert_eq!(RunOutcome::Failed { exit_code: None }.ledger_status("SUCCESS"), "EXIT(-1)");
        assert_eq!(RunOutcome::StoppedByUser.ledger_status("SUCCESS"), "STOPPED");
    }

    #[test]
    fn clones_share_one_stop() {
        let control = RunControl::new();
        let ui_side = control.clone();
        assert!(!control.is_stop_requested());
        ui_side.stop();
        assert!(control.is_stop_requested());
    }

    #[test]
    fn waiting_with_nothing_adopted_is_an_error_not_a_hang() {
        assert!(RunControl::new().wait().is_err());
    }

    #[cfg(windows)]
    fn long_child() -> Child {
        // cmd starting ping (about a second per echo): a minute-long, harmless tree of two processes.
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", "ping", "-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        crate::model::hide_console_window(&mut cmd);
        cmd.spawn().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_stop_ends_a_running_tree_and_the_outcome_says_so() {
        let control = RunControl::new();
        control.adopt(long_child());
        let started = std::time::Instant::now();
        let stopper = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stopper.stop();
        });
        let status = control.wait().unwrap();
        assert!(started.elapsed() < Duration::from_secs(20), "the stop must end the run, not wait it out");
        let outcome = RunOutcome::from_exit(control.is_stop_requested(), status.success(), status.code());
        assert_eq!(outcome, RunOutcome::StoppedByUser);
    }

    #[cfg(windows)]
    #[test]
    fn a_stop_before_the_process_is_adopted_ends_it_at_once() {
        let control = RunControl::new();
        control.stop();
        let started = std::time::Instant::now();
        control.adopt(long_child());
        let status = control.wait().unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(!status.success());
    }
}
