//! The wire of `agy acp`: JSON-RPC, one message a line, over its input and output.

use crate::model::{hide_console_window, ignore_programs_in_folder};
use crate::run_control::RunControl;
use crate::stderr_tail::{drain_tail, Tail, STDERR_TAIL_BYTES};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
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

type Pipes = (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>);

/// Starts the program and gives it to `control`: the one place that does.
fn start(mut cmd: Command, control: &RunControl) -> std::io::Result<Pipes> {
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn()?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    control.adopt(child);
    Ok(pipes)
}

pub(super) struct Talk {
    control: RunControl,
    lines: Receiver<Value>,
    next_id: u64,
    stderr: Option<JoinHandle<Tail>>,
}

impl Talk {
    /// Starts it in `cwd`, with `own` as one more folder of the conversation.
    pub(super) fn open(bin: &str, own: Option<&Path>, cwd: &Path, control: &RunControl) -> Result<Talk, String> {
        let mut cmd = Command::new(bin);
        ignore_programs_in_folder(&mut cmd);
        cmd.args(["acp", "--stdio"]);
        if let Some(own) = own {
            cmd.arg("--add-dir").arg(own);
        }
        cmd.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (stdin, stdout, stderr) = start(cmd, control).map_err(|e| format!("Antigravity could not be started ({bin}): {e}"))?;
        if let Some(stdin) = stdin {
            control.open_acp_input(stdin);
        }
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            let mut from = BufReader::new(stdout?);
            let mut line = Vec::new();
            while from.read_until(b'\n', &mut line).ok()? > 0 {
                // Anything else on its output is no message.
                if let Ok(message) = serde_json::from_slice(&line) {
                    tx.send(message).ok()?;
                }
                line.clear();
            }
            Some(())
        });
        Ok(Talk { control: control.clone(), lines, next_id: 1, stderr: stderr.map(|pipe| drain_tail(pipe, STDERR_TAIL_BYTES)) })
    }

    /// Asks for something it answers by itself.
    pub(super) fn ask(&mut self, method: &str, params: Value) -> Result<Value, Broken> {
        self.call(method, params, Some(ANSWERS_WITHIN), &mut |_| Heard::Nothing)
    }

    /// Asks, and passes all that comes before the answer to `heard`. Without `within` it waits as long as it takes.
    pub(super) fn call(&mut self, method: &str, params: Value, within: Option<Duration>, heard: &mut dyn FnMut(&Value) -> Heard) -> Result<Value, Broken> {
        let id = self.next_id;
        self.next_id += 1;
        if !self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })) {
            return Err(Broken::Closed);
        }
        let until = within.map(|w| Instant::now() + w);
        loop {
            let message = match until {
                None => self.lines.recv().map_err(|_| Broken::Closed)?,
                Some(until) => self.lines.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|e| match e {
                    RecvTimeoutError::Timeout => Broken::Silent,
                    RecvTimeoutError::Disconnected => Broken::Closed,
                })?,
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

    /// Lets it go, and ends it if it stays. Returns the last it wrote to its error output.
    pub(super) fn close(self) -> String {
        self.control.close_input();
        let until = Instant::now() + LEAVES_WITHIN;
        while Instant::now() < until && self.lines.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok() {}
        self.control.end_tree();
        let _ = self.control.wait();
        self.stderr.and_then(|tail| tail.join().ok()).map(|tail| tail.text()).unwrap_or_default()
    }
}
