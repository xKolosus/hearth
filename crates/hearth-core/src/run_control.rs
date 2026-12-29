//! Stopping a headless agent run from another thread, and how a run ended. The run's process tree lives in a job
//! object (as `hearth run` does for a build), so a stop ends the CLI and everything it started: shells, tools and
//! MCP servers, not just the top process.

use crate::os::JobMeter;
use crate::run_mode::RunMode;
use crate::runner::{is_slash_command, mode_line, Ask, AskReply};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The exit code a stopped tree is given (130, as a shell reports Ctrl+C).
const STOPPED_EXIT_CODE: u32 = 130;

/// How often the run's thread checks whether its process exited. Short, so a run's end shows at once.
const WAIT_POLL: Duration = Duration::from_millis(50);
const EXIT_POLL: Duration = Duration::from_millis(10);

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    input: Mutex<TurnInput>,
    /// The folder of the run, when a program of its own holds it (`crate::holder`): orders go there.
    held: OnceLock<PathBuf>,
}

/// The run's input while its turn is open.
#[derive(Default)]
struct TurnInput {
    pipe: Option<ChildStdin>,
    /// Messages sent into the turn that the CLI has not taken up yet.
    unheard: Vec<String>,
    /// Commands the CLI runs in the background: it waits for them after its turn, and takes messages meanwhile.
    in_background: usize,
    /// The last turn ended and no other began.
    between_turns: bool,
    /// The CLI speaks `agy acp`, which takes no message into a turn: one of [`RunControl::say`] waits for the turn's end.
    acp: bool,
    /// Whether such a message is taken now.
    takes_follow_ups: bool,
    /// Those that wait, each with its id, the first one first.
    follow_ups: VecDeque<(String, String)>,
    /// What tells the CLI to stop by itself, before its tree is ended.
    stop_line: Option<String>,
    /// The person said no since this was last asked for, with what they wrote to it.
    refused: Option<String>,
    /// Requests that wait for the person's answer.
    open_asks: Vec<String>,
    /// The person allowed something until the turn ends. The CLI keeps that for as long as it runs.
    gave_for_turn: bool,
    /// A command was sent into the turn. It may have changed the program itself: its model, its folders, its mode.
    said_slash: bool,
    /// The mode it runs in. `None`: it cannot be given another.
    mode: Option<RunMode>,
    /// It was given another than it began in.
    mode_changed: bool,
}

/// The longest message sent into a turn. It is written at once, so it must fit the pipe.
const SAY_MAX_BYTES: usize = 32 * 1024;

/// How long the input stays open after a turn's end for a message the CLI has not taken up. It then starts another turn
/// with it, within seconds; closing late only costs that turn its questions.
const UNHEARD_WAIT: Duration = Duration::from_secs(60);

/// How long a CLI that was told to stop may take to end its commands and write its conversation down.
const STOP_WITHIN: Duration = Duration::from_secs(3);

/// The run's top process and the job that holds everything it starts. Dropped, it ends.
pub(crate) struct ProcessTree {
    child: Child,
    /// `None` where no job could be made or Windows refused the assignment; then only the top process is ended.
    job: Option<JobMeter>,
}

impl ProcessTree {
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Waits up to `within` for the top process to exit; true when it has.
    pub(crate) fn exits_within(&mut self, within: Duration) -> bool {
        let until = Instant::now() + within;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() < until => std::thread::sleep(EXIT_POLL),
                _ => return false,
            }
        }
    }

    /// How many programs run in it now, itself among them and the consoles behind them left out. `None`: it cannot be told.
    pub(crate) fn active_non_console_processes(&self) -> Option<u32> {
        self.job.as_ref()?.active_non_console_processes()
    }

    pub(crate) fn end(&mut self) {
        if let Some(job) = &self.job {
            let _ = job.terminate(STOPPED_EXIT_CODE);
        }
        // Also covers a run outside any job; harmless when the job already ended it.
        let _ = self.child.kill();
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.end();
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

    /// The run is in the hands of the holder of `dir` from now on.
    pub(crate) fn hand_to(&self, dir: PathBuf) {
        let _ = self.shared.held.set(dir);
        // A stop that came while the holder was starting reached nobody.
        if self.is_stop_requested() {
            self.stop();
        }
    }

    /// Whether the run goes on when this program ends.
    pub fn is_held(&self) -> bool {
        self.shared.held.get().is_some()
    }

    /// It was asked to stop before this window took it up.
    pub(crate) fn mark_stopping(&self) {
        self.shared.stop_requested.store(true, Ordering::SeqCst);
    }

    /// Its end has been taken in: what a held run wrote down is no longer needed.
    pub fn let_go(&self) {
        if let Some(dir) = self.shared.held.get() {
            crate::holder::let_go(dir);
        }
    }

    /// Keeps the run's input open and writes `first` to it, on its own thread: a prompt can be longer than the pipe.
    pub(crate) fn open_input(&self, stdin: ChildStdin, first: String) {
        self.input().pipe = Some(stdin);
        let control = self.clone();
        std::thread::spawn(move || control.write_input(&first));
    }

    /// Keeps the input of an `agy acp` open; its requests and the person's answers are all that is written there. With
    /// `takes_messages` what the person sends meanwhile waits for [`RunControl::next_follow_up`].
    pub(crate) fn open_acp_input(&self, stdin: ChildStdin, takes_messages: bool) {
        let mut input = self.input();
        input.pipe = Some(stdin);
        input.acp = true;
        input.takes_follow_ups = takes_messages;
    }

    /// The message that waits for the end of the turn, with its id. `None`: there is none, and from now on none is taken,
    /// so that none is left behind unread.
    pub(crate) fn next_follow_up(&self) -> Option<(String, String)> {
        let mut input = self.input();
        let next = input.follow_ups.pop_front();
        input.takes_follow_ups &= next.is_some();
        next
    }

    /// Puts a message in line that [`RunControl::say`] would not take.
    #[cfg(all(test, windows))]
    pub(crate) fn line_up(&self, id: &str, text: &str) {
        self.input().follow_ups.push_back((id.to_string(), text.to_string()));
    }

    /// The run ends without another turn: a message is for the next one.
    pub(crate) fn takes_no_more(&self) {
        self.input().takes_follow_ups = false;
    }

    /// From now on a stop first writes `line`, and ends the tree a moment later.
    pub(crate) fn stop_with(&self, line: String) {
        self.input().stop_line = Some(line);
    }

    /// What the person wrote with their last no, if they said no since this was last called.
    pub(crate) fn take_refusal(&self) -> Option<String> {
        self.input().refused.take()
    }

    /// The CLI ends once its input does.
    pub(crate) fn close_input(&self) {
        self.input().pipe.take();
    }

    /// The turn is over. A message that came too late for it begins another in the same run, so the input stays open;
    /// so it does while a command goes on in the background, or what the person writes would wait for that command.
    pub(crate) fn turn_over(&self) {
        let mut input = self.input();
        input.between_turns = true;
        if input.in_background > 0 {
            return;
        }
        if input.unheard.is_empty() {
            input.pipe.take();
            return;
        }
        let (control, late) = (self.clone(), input.unheard.clone());
        std::thread::spawn(move || {
            std::thread::sleep(UNHEARD_WAIT);
            let mut input = control.input();
            if late.iter().any(|id| input.unheard.contains(id)) {
                input.pipe.take();
            }
        });
    }

    pub(crate) fn turn_begins(&self) {
        self.input().between_turns = false;
    }

    /// How many things in the background a turn that is over still waits for.
    pub(crate) fn waits_for(&self) -> usize {
        let input = self.input();
        if input.between_turns { input.in_background } else { 0 }
    }

    /// The turn waits for the person's answer to the request with this id.
    pub(crate) fn asked(&self, id: &str) {
        self.input().open_asks.push(id.to_string());
    }

    /// It no longer does.
    pub(crate) fn ask_withdrawn(&self, id: &str) {
        self.input().open_asks.retain(|a| a != id);
    }

    /// The answer is over and its program may stay for the next one: gives up the program and its input, and from then
    /// on [`RunControl::say`] is false and a stop finds nothing to end. `None` when something of the turn still goes on,
    /// when a stop was asked, when the person allowed something for this turn only, or when they sent a command into it:
    /// then it ends as ever.
    pub(crate) fn rest(&self) -> Option<(ProcessTree, ChildStdin)> {
        let mut input = self.input();
        let over = input.unheard.is_empty() && input.follow_ups.is_empty() && input.in_background == 0 && input.open_asks.is_empty();
        if !over || input.gave_for_turn || input.said_slash || input.mode_changed || input.pipe.is_none() {
            return None;
        }
        let mut tree = self.lock();
        // Looked at under the tree's lock: a stop that comes later finds no tree, one that came before is seen here.
        if self.is_stop_requested() {
            return None;
        }
        let tree = tree.take()?;
        input.between_turns = true;
        input.takes_follow_ups = false;
        // Of the turn that is over: a stop has nothing to say any more, and a no was for that turn.
        (input.stop_line, input.refused) = (None, None);
        input.pipe.take().map(|pipe| (tree, pipe))
    }

    /// Goes on with a program that rested: this run's stop, answers and messages are for it from now on. `first` begins
    /// the turn.
    pub(crate) fn take_over(&self, tree: ProcessTree, stdin: ChildStdin, first: String) {
        self.take_charge(tree);
        self.open_input(stdin, first);
    }

    /// The same for an `agy acp`; whoever talks to it begins the turn.
    pub(crate) fn take_over_acp(&self, tree: ProcessTree, stdin: ChildStdin, takes_messages: bool) {
        self.take_charge(tree);
        self.open_acp_input(stdin, takes_messages);
    }

    /// [`ProcessTree::active_non_console_processes`] of the run's own.
    pub(crate) fn active_non_console_processes(&self) -> Option<u32> {
        self.lock().as_ref()?.active_non_console_processes()
    }

    /// How many commands go on in the background. The end of the last one begins a turn, whose end closes the input;
    /// when none begins, the input closes by itself, or the run would never end.
    pub(crate) fn in_background(&self, going_on: usize) {
        self.background_changed(going_on, UNHEARD_WAIT);
    }

    fn background_changed(&self, going_on: usize, patience: Duration) {
        let mut input = self.input();
        input.in_background = going_on;
        if going_on > 0 || !input.between_turns {
            return;
        }
        let control = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(patience);
            let mut input = control.input();
            if input.between_turns && input.in_background == 0 {
                input.pipe.take();
            }
        });
    }

    /// Sends a message into the running turn; the agent reads it between two steps, and Antigravity once its answer is
    /// over. False when it can not take one, or the turn just ended: then it is for the next.
    pub fn say(&self, id: &str, text: &str) -> bool {
        if text.len() > SAY_MAX_BYTES || self.is_stop_requested() {
            return false;
        }
        if let Some(dir) = self.shared.held.get() {
            return crate::holder::say(dir, id, text);
        }
        let mut input = self.input();
        if input.acp {
            // A command is for a run of its own, which looks at it first.
            let takes = input.takes_follow_ups && !is_slash_command(text);
            if takes {
                input.follow_ups.push_back((id.to_string(), text.to_string()));
            }
            return takes;
        }
        let input = &mut *input;
        let Some(pipe) = input.pipe.as_mut() else { return false };
        // Before it is written: what was written in part may still be read.
        input.said_slash |= is_slash_command(text);
        if pipe.write_all(crate::runner::said(id, text).as_bytes()).and_then(|()| pipe.flush()).is_err() {
            return false;
        }
        input.unheard.push(id.to_string());
        true
    }

    /// The run began in `mode` and takes another ([`RunControl::set_mode`]).
    pub(crate) fn begins_in(&self, mode: RunMode) {
        self.input().mode = Some(mode);
    }

    /// Gives the running turn another mode, from its next step on. False when it cannot take one: then it is for the next
    /// message. What the turn asked already still waits for its answer.
    pub fn set_mode(&self, mode: RunMode) -> bool {
        if self.is_stop_requested() {
            return false;
        }
        if let Some(dir) = self.shared.held.get() {
            return crate::holder::set_mode(dir, mode);
        }
        let mut input = self.input();
        if input.mode.is_none() {
            return false;
        }
        input.mode_changed = true;
        input.pipe.as_mut().is_some_and(|pipe| pipe.write_all(mode_line(mode).as_bytes()).and_then(|()| pipe.flush()).is_ok())
    }

    /// Claude says that it is in this mode now.
    pub(crate) fn mode_is(&self, word: &str) {
        let now = [RunMode::Default, RunMode::Auto, RunMode::Plan].into_iter().find(|m| m.claude_word() == word);
        if let (Some(now), Some(mode)) = (now, self.input().mode.as_mut()) {
            *mode = now;
        }
    }

    pub(crate) fn is_auto(&self) -> bool {
        self.input().mode == Some(RunMode::Auto)
    }

    /// The CLI took up the message with this id; false when it is none of [`RunControl::say`].
    pub(crate) fn heard(&self, id: &str) -> bool {
        let mut input = self.input();
        let before = input.unheard.len();
        input.unheard.retain(|u| u != id);
        input.unheard.len() < before
    }

    /// Answers a request; false when the run is no longer there to hear it.
    pub fn answer(&self, ask: &Ask, reply: &AskReply) -> bool {
        match self.shared.held.get() {
            Some(dir) => crate::holder::answer(dir, &ask.id, reply),
            None => {
                // Noted first: the CLI may end its turn on the answer at once.
                {
                    let mut input = self.input();
                    input.open_asks.retain(|a| *a != ask.id);
                    match reply {
                        AskReply::Deny(note) => input.refused = Some(note.trim().to_string()),
                        AskReply::Allow => input.refused = None,
                        AskReply::AllowForTurn => input.gave_for_turn = true,
                        AskReply::Answers(_) => {}
                    }
                }
                self.write_input(&format!("{}\n", ask.response(reply)))
            }
        }
    }

    pub(crate) fn write_input(&self, text: &str) -> bool {
        self.input().pipe.as_mut().is_some_and(|pipe| pipe.write_all(text.as_bytes()).and_then(|()| pipe.flush()).is_ok())
    }

    fn input(&self) -> MutexGuard<'_, TurnInput> {
        self.shared.input.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Asks the run to stop and ends its whole process tree now. A stop before the process started ends it as
    /// soon as it is adopted. Stopping twice, or after the run ended, does nothing more.
    pub fn stop(&self) {
        self.shared.stop_requested.store(true, Ordering::SeqCst);
        if let Some(dir) = self.shared.held.get().cloned() {
            // A holder that does not answer is waited for a moment, and a window must not stand still.
            std::thread::spawn(move || crate::holder::stop(&dir));
            return;
        }
        // Taken: a second stop does not wait.
        let line = self.input().stop_line.take();
        if line.is_some_and(|line| self.write_input(&line)) {
            let control = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(STOP_WITHIN);
                control.end_tree();
            });
            return;
        }
        self.end_tree();
    }

    /// Ends the run's processes; nobody asked it to stop.
    pub(crate) fn end_tree(&self) {
        if let Some(tree) = self.lock().as_mut() {
            tree.end();
        }
    }

    pub fn is_stop_requested(&self) -> bool {
        self.shared.stop_requested.load(Ordering::SeqCst)
    }

    /// Takes charge of a run just started with `start_tracked` (its pipes already taken): with its job, a stop ends
    /// everything it started. Dropping the last handle while it runs ends the tree too, as the job is closed with kill-on-close.
    pub(crate) fn adopt(&self, (child, job): (Child, Option<JobMeter>)) {
        self.take_charge(ProcessTree { child, job });
    }

    fn take_charge(&self, tree: ProcessTree) {
        let mut guard = self.lock();
        *guard = Some(tree);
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

    /// Any program that reads its input until the end.
    fn reader() -> Child {
        std::process::Command::new(if cfg!(windows) { "findstr" } else { "cat" })
            .args(cfg!(windows).then_some("zzz"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_message_goes_in_while_a_command_runs_in_the_background() {
        let control = RunControl::answering();
        let mut child = reader();
        control.open_input(child.stdin.take().unwrap(), "first\n".into());
        control.turn_begins();
        control.background_changed(1, Duration::ZERO);
        control.turn_over();
        assert!(control.say("a", "are you there?"), "the turn ended, but the command goes on");
        control.turn_begins();
        assert!(control.heard("a"));
        control.turn_over();
        // The command ends and begins a turn: only that one's end closes the input.
        control.background_changed(0, Duration::from_millis(300));
        control.turn_begins();
        std::thread::sleep(Duration::from_millis(500));
        assert!(control.say("b", "go on") && control.heard("b"));
        control.turn_over();
        assert!(!control.say("c", "late"), "nothing goes on: closed");
        child.wait().unwrap();
    }

    #[test]
    fn a_command_that_ends_and_begins_no_turn_leaves_no_run_open_for_ever() {
        let control = RunControl::answering();
        let mut child = reader();
        control.open_input(child.stdin.take().unwrap(), "first\n".into());
        control.background_changed(1, Duration::ZERO);
        control.turn_over();
        control.background_changed(0, Duration::from_millis(50));
        child.wait().unwrap();
        assert!(!control.say("a", "late"));
    }

    #[test]
    fn a_message_that_came_too_late_keeps_the_input_open_until_it_is_taken_up() {
        let control = RunControl::answering();
        assert!(!control.say("a", "hello"), "no turn is open");
        let mut child = reader();
        control.open_input(child.stdin.take().unwrap(), "first\n".into());
        assert!(control.say("a", "hello") && !control.say("b", &"x".repeat(SAY_MAX_BYTES + 1)));
        control.turn_over();
        assert!(control.say("c", "more"), "still open for it");
        assert!(control.heard("a") && !control.heard("a") && control.heard("c"));
        control.turn_over();
        assert!(!control.say("d", "late"), "all was taken up: closed");
        child.wait().unwrap();
    }

    #[test]
    fn a_running_turn_takes_another_mode_only_where_it_can_and_its_program_does_not_stay() {
        let control = turn();
        assert!(!control.set_mode(RunMode::Auto), "nobody said that this one can");
        control.begins_in(RunMode::Default);
        assert!(control.set_mode(RunMode::Auto) && !control.is_auto(), "it is not there before Claude says so");
        control.mode_is("auto");
        assert!(control.is_auto());
        control.mode_is("something new");
        assert!(control.is_auto());
        assert!(control.rest().is_none(), "the next message starts one in its own mode");
    }

    /// A run of [`reader`] whose turn has begun.
    fn turn() -> RunControl {
        let control = RunControl::answering();
        let mut child = reader();
        control.open_input(child.stdin.take().unwrap(), "first\n".into());
        control.adopt((child, None));
        control.turn_begins();
        control
    }

    #[test]
    fn a_program_rests_and_the_next_run_takes_it_over() {
        let control = turn();
        let (mut tree, stdin) = control.rest().expect("nothing goes on");
        assert!(!control.say("a", "hello"), "the turn is over");
        assert!(control.rest().is_none(), "once");
        control.stop();
        assert!(!tree.exits_within(Duration::from_millis(200)), "a stop of the turn that is over ends nothing");

        let next = RunControl::answering();
        next.take_over(tree, stdin, "second\n".into());
        assert!(next.say("b", "hello") && next.heard("b"));
        next.turn_over();
        assert!(next.wait().is_ok());
    }

    #[test]
    fn nothing_rests_that_would_go_on_into_the_next_turn() {
        let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::Value::Null);
        let unheard = turn();
        assert!(unheard.say("a", "one more thing"));
        assert!(unheard.rest().is_none());
        assert!(unheard.heard("a") && unheard.rest().is_some());

        let background = turn();
        background.in_background(1);
        assert!(background.rest().is_none());

        let asks = turn();
        asks.asked(&ask.id);
        assert!(asks.rest().is_none());
        assert!(asks.answer(&ask, &AskReply::Allow) && asks.rest().is_some(), "allowed once is over");

        let given = turn();
        given.asked(&ask.id);
        assert!(given.answer(&ask, &AskReply::AllowForTurn));
        assert!(given.rest().is_none(), "allowed for the turn would go on");

        for command in ["/model fig-2", " \n/add-dir ../elsewhere", "\u{feff}/model fig-2"] {
            let changed = turn();
            assert!(changed.say("a", command) && changed.heard("a"));
            assert!(changed.say("b", "go on") && changed.heard("b"));
            assert!(changed.rest().is_none(), "{command:?} may have changed the program");
        }
        let path = turn();
        assert!(path.say("a", "look at src/main.rs") && path.heard("a") && path.rest().is_some(), "no command");

        let stopped = turn();
        stopped.stop();
        assert!(stopped.rest().is_none());
    }

    /// The same with an `agy acp`.
    fn acp_turn(takes_messages: bool) -> RunControl {
        let control = RunControl::answering();
        let mut child = reader();
        control.open_acp_input(child.stdin.take().unwrap(), takes_messages);
        control.adopt((child, None));
        control
    }

    #[test]
    fn a_message_for_antigravity_waits_for_the_end_of_its_turn_and_is_never_lost() {
        let control = acp_turn(true);
        assert!(control.say("a", "and the pearls") && control.say("b", "then the sand"));
        for command in [" /model fig-2", "\u{200b}/model fig-2", "\u{feff}/teamwork"] {
            assert!(!control.say("c", command), "a command is for a run of its own: {command:?}");
        }
        assert_eq!(control.next_follow_up(), Some(("a".into(), "and the pearls".into())));
        assert!(control.say("d", "last"), "the turn that reads the first one takes more");
        assert_eq!(control.next_follow_up().unwrap().0, "b");
        assert_eq!(control.next_follow_up().unwrap().0, "d");
        assert_eq!(control.next_follow_up(), None);
        assert!(!control.say("e", "late"), "nobody would read it: it is for the next run");
        assert!(!acp_turn(false).say("a", "hello"), "a task of another agent takes none");
    }

    #[test]
    fn a_message_at_the_very_end_is_taken_or_refused_and_never_lost() {
        for _ in 0..50 {
            let control = acp_turn(true);
            let sender = control.clone();
            let said = std::thread::spawn(move || sender.say("a", "one more"));
            let mut read = 0;
            while control.next_follow_up().is_some() {
                read += 1;
            }
            assert_eq!(said.join().unwrap(), read == 1);
        }
    }

    #[test]
    fn an_acp_program_rests_only_with_no_question_and_no_message_left() {
        let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::Value::Null);
        let asks = acp_turn(true);
        asks.asked(&ask.id);
        assert!(asks.rest().is_none());
        asks.ask_withdrawn(&ask.id);
        assert!(asks.say("a", "one more thing") && asks.rest().is_none(), "nobody read it yet");
        assert!(asks.next_follow_up().is_some());
        assert!(asks.rest().is_some() && !asks.say("b", "late"));
    }

    #[test]
    fn a_stop_of_the_last_turn_says_nothing_to_the_next() {
        let control = acp_turn(true);
        control.stop_with("cancel\n".into());
        let ask = crate::runner::sample_ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::Value::Null);
        assert!(control.answer(&ask, &AskReply::Deny("no".into())));
        let (tree, stdin) = control.rest().expect("nothing goes on");
        assert!(control.input().stop_line.is_none() && control.take_refusal().is_none());
        let next = RunControl::answering();
        next.take_over_acp(tree, stdin, true);
        control.stop();
        assert!(!next.lock().as_mut().unwrap().exits_within(Duration::from_millis(200)), "it is the next one's now");
        assert!(next.say("a", "go on"));
        next.stop();
        assert!(next.wait().is_ok());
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
    fn long_child() -> (Child, Option<JobMeter>) {
        // cmd starting ping (about a second per echo): a minute-long, harmless tree of two processes.
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", "ping", "-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        crate::os::start_tracked(&mut cmd).unwrap()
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
