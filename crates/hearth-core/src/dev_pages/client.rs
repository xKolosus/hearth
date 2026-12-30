//! The side of a command that asks Hearth's window about pages.

use super::door::{at, listens_path, read_line, Listens, CONNECT_WITHIN, LINE_WITHIN, MAX_LINE};
use super::protocol::{Envelope, ErrorCode, Fail, Op, Reply, VERSION};
use crate::paths::HearthPaths;
use serde_json::Value;
use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Longer than an order that waits for the one before it, then for the page.
const ANSWER_WITHIN: Duration = Duration::from_secs(90);

/// Knows where the window listens. Holds the door's secret, so it has no `Debug`.
pub struct DevClient {
    listens: Listens,
}

fn not_open() -> Fail {
    Fail::new(ErrorCode::Engine, "Hearth's window is not open, so there is no page browser. Open Hearth and run this again.")
}

impl DevClient {
    pub fn find(paths: &HearthPaths) -> Result<DevClient, Fail> {
        let listens = Listens::read(&listens_path(paths)).filter(Listens::is_alive).ok_or_else(not_open)?;
        Ok(DevClient { listens })
    }

    /// Gives one order in the name of `session` and waits for its answer.
    pub fn ask(&self, session: &str, project: Option<&str>, op: Op) -> Result<Value, Fail> {
        let asked = Envelope { v: VERSION, token: self.listens.token.clone(), session: session.into(), project: project.map(String::from), op };
        let mut line = serde_json::to_string(&asked).map_err(|e| Fail::new(ErrorCode::BadRequest, format!("The order cannot be sent: {e}")))?;
        if line.len() >= MAX_LINE {
            return Err(Fail::new(ErrorCode::BadRequest, "The order is too long: at most 64 KB."));
        }
        line.push('\n');
        // Right before the secret leaves: the window may have closed since, and its port gone to another program.
        if !self.listens.is_alive() {
            return Err(not_open());
        }
        let mut stream = TcpStream::connect_timeout(&at(self.listens.port), CONNECT_WITHIN).map_err(|_| not_open())?;
        let sent = stream.set_write_timeout(Some(LINE_WITHIN)).and_then(|()| stream.write_all(line.as_bytes()));
        sent.map_err(|_| no_answer("Hearth's window did not take the order. Try again."))?;
        let answer = read_line(&stream, Instant::now() + ANSWER_WITHIN).map_err(|e| {
            let late = matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock);
            if late {
                Fail::new(ErrorCode::Timeout, "Hearth's window did not answer in time.")
            } else {
                no_answer("Hearth's window closed the connection without an answer. Try again.")
            }
        })?;
        let reply: Reply = serde_json::from_str(&answer).map_err(|_| no_answer("The answer of Hearth's window cannot be read. Is it of another version?"))?;
        reply.into_result()
    }
}

fn no_answer(say: &str) -> Fail {
    Fail::new(ErrorCode::Engine, say)
}
