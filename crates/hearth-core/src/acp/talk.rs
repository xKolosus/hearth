//! The wire of `agy acp`: JSON-RPC, one message a line, over its input and output.

use crate::model::ignore_programs_in_folder;
use crate::os::start_tracked;
use crate::run_control::RunControl;
use crate::stderr_tail::{drain_tail, Tail, STDERR_TAIL_BYTES};
use serde_json::{json, Value};
use std::cell::Cell;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long it may take over anything but the work itself. A new session took 1.5 s, on an idle PC.
const ANSWERS_WITHIN: Duration = Duration::from_secs(60);
/// How long it may take to go once its input is closed; then it is ended.
const LEAVES_WITHIN: Duration = Duration::from_secs(2);

/// Why a question got no answer.
#[derive(Debug, PartialEq)]
pub(super) enum Broken {
    /// It went away.
    Closed,
    Silent,
    Refused(String),
    /// Whoever listened wants no more ([`Heard::Enough`]).
    Enough,
}

/// What becomes of a message that came before the answer.
pub(super) enum Heard {
    /// Nothing to do. If it was a question, it is told that nobody answers it: it would wait for ever.
    Nothing,
    Reply(Value),
    /// The person answers it.
    Later,
    Enough,
}

/// What comes to whoever listens to the program.
enum FromAgy {
    Message(Value),
    /// Nothing from the program: an order for its holder lies ready.
    Ring,
    /// Its output has ended. The channel itself never says so: whoever keeps the program can ring on it.
    Ended,
}

type Pipes = (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>);

/// Starts the program and gives it to `control`: the one place that does.
fn start(mut cmd: Command, control: &RunControl) -> std::io::Result<Pipes> {
    let (mut child, job) = start_tracked(&mut cmd)?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    control.adopt((child, job));
    Ok(pipes)
}

/// What stays of the talk while the program waits for its next turn: the way to hear it.
pub(super) struct Wire {
    from: Receiver<FromAgy>,
    bell: Sender<FromAgy>,
    next_id: u64,
    stderr: Option<JoinHandle<Tail>>,
    /// [`FromAgy::Ended`] was heard.
    ended: Cell<bool>,
}

impl Wire {
    /// To call it ends a [`Wire::waits`].
    pub(super) fn bell(&self) -> Box<dyn Fn() + Send + Sync> {
        let bell = self.bell.clone();
        Box::new(move || drop(bell.send(FromAgy::Ring)))
    }

    /// It has gone: false, and nothing more is to be waited for.
    fn has_gone(&self) -> bool {
        self.ended.set(true);
        false
    }

    /// Waits up to `within` for a message or a ring; false when it has ended or said anything that is not `fine`.
    pub(super) fn waits(&self, within: Duration, fine: &dyn Fn(&Value) -> bool) -> bool {
        match self.from.recv_timeout(within) {
            Ok(FromAgy::Message(message)) => fine(&message),
            Ok(FromAgy::Ring) | Err(RecvTimeoutError::Timeout) => true,
            Ok(FromAgy::Ended) | Err(RecvTimeoutError::Disconnected) => self.has_gone(),
        }
    }

    /// The same for all that lies ready now.
    pub(super) fn waited(&self, fine: &dyn Fn(&Value) -> bool) -> bool {
        loop {
            match self.from.try_recv() {
                Ok(FromAgy::Message(message)) if !fine(&message) => return false,
                Ok(FromAgy::Message(_) | FromAgy::Ring) => {}
                Err(TryRecvError::Empty) => return true,
                Ok(FromAgy::Ended) | Err(TryRecvError::Disconnected) => return self.has_gone(),
            }
        }
    }
}

pub(super) struct Talk {
    control: RunControl,
    wire: Wire,
}

impl Talk {
    /// Starts it in `cwd`, with `own` as one more folder of the conversation. `takes_messages`: what the person sends
    /// into the turn waits for its end ([`RunControl::next_follow_up`]).
    pub(super) fn open(bin: &str, own: Option<&Path>, cwd: &Path, control: &RunControl, takes_messages: bool) -> Result<Talk, String> {
        let mut cmd = Command::new(bin);
        ignore_programs_in_folder(&mut cmd);
        cmd.args(["acp", "--stdio"]);
        if let Some(own) = own {
            cmd.arg("--add-dir").arg(own);
        }
        cmd.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (stdin, stdout, stderr) = start(cmd, control).map_err(|e| format!("Antigravity could not be started ({bin}): {e}"))?;
        if let Some(stdin) = stdin {
            control.open_acp_input(stdin, takes_messages);
        }
        let (bell, from) = channel();
        let tx = bell.clone();
        std::thread::spawn(move || {
            if let Some(stdout) = stdout {
                let mut lines = BufReader::new(stdout);
                let mut line = Vec::new();
                while lines.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                    // Anything else on its output is no message.
                    if let Ok(message) = serde_json::from_slice(&line) {
                        if tx.send(FromAgy::Message(message)).is_err() {
                            return;
                        }
                    }
                    line.clear();
                }
            }
            let _ = tx.send(FromAgy::Ended);
        });
        let stderr = stderr.map(|pipe| drain_tail(pipe, STDERR_TAIL_BYTES));
        Ok(Talk { control: control.clone(), wire: Wire { from, bell, next_id: 1, stderr, ended: Cell::new(false) } })
    }

    /// Goes on with a program that waited and that `control` has by now.
    pub(super) fn goes_on(wire: Wire, control: &RunControl) -> Talk {
        Talk { control: control.clone(), wire }
    }

    /// The program waits: its process and its input are somebody else's by now ([`RunControl::rest`]).
    pub(super) fn rests(self) -> Wire {
        self.wire
    }

    /// [`Wire::waited`].
    pub(super) fn waited(&self, fine: &dyn Fn(&Value) -> bool) -> bool {
        self.wire.waited(fine)
    }

    /// Asks for something it answers by itself.
    pub(super) fn ask(&mut self, method: &str, params: Value) -> Result<Value, Broken> {
        self.call(method, params, Some(ANSWERS_WITHIN), &mut |_| Heard::Nothing)
    }

    /// Asks, and passes all that comes before the answer to `heard`. Without `within` it waits as long as it takes.
    pub(super) fn call(&mut self, method: &str, params: Value, within: Option<Duration>, heard: &mut dyn FnMut(&Value) -> Heard) -> Result<Value, Broken> {
        let id = self.wire.next_id;
        self.wire.next_id += 1;
        if self.wire.ended.get() || !self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })) {
            return Err(Broken::Closed);
        }
        let until = within.map(|w| Instant::now() + w);
        loop {
            let next = match until {
                None => self.wire.from.recv().map_err(|_| Broken::Closed)?,
                Some(until) => self.wire.from.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|e| match e {
                    RecvTimeoutError::Timeout => Broken::Silent,
                    RecvTimeoutError::Disconnected => Broken::Closed,
                })?,
            };
            let message = match next {
                FromAgy::Message(message) => message,
                FromAgy::Ring => continue,
                FromAgy::Ended => {
                    self.wire.ended.set(true);
                    return Err(Broken::Closed);
                }
            };
            if message["method"].is_null() {
                if message["id"].as_u64() != Some(id) {
                    continue;
                }
                return match &message["error"] {
                    Value::Null => Ok(message["result"].clone()),
                    error => Err(Broken::Refused(error["message"].as_str().map_or_else(|| error.to_string(), str::to_string))),
                };
            }
            match heard(&message) {
                Heard::Nothing if !message["id"].is_null() => {
                    self.write(&json!({ "jsonrpc": "2.0", "id": message["id"], "error": { "code": -32601, "message": "Hearth does not offer this." } }));
                }
                Heard::Reply(reply) => drop(self.write(&reply)),
                Heard::Nothing | Heard::Later => {}
                Heard::Enough => return Err(Broken::Enough),
            }
        }
    }

    fn write(&self, message: &Value) -> bool {
        self.control.write_input(&format!("{message}\n"))
    }

    /// Lets it go, and ends it if it stays. Once this returns it runs no more. Returns the last it wrote to its error
    /// output.
    pub(super) fn close(mut self) -> String {
        self.control.close_input();
        let until = Instant::now() + LEAVES_WITHIN;
        while !self.wire.ended.get() {
            match self.wire.from.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(FromAgy::Message(_) | FromAgy::Ring) if Instant::now() < until => {}
                _ => break,
            }
        }
        self.control.end_tree();
        let _ = self.control.wait();
        self.wire.stderr.take().and_then(|tail| tail.join().ok()).map(|tail| tail.text()).unwrap_or_default()
    }
}
