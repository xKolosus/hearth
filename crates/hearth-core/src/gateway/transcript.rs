//! Reads parts of a transcript, whole lines only, and never more of it for one request than is said here: a transcript
//! can hold gigabytes, or one line that never ends. A line longer than [`MAX_LINE`] is left out, as in the PC's own view.

use crate::history::{parse_history_line, HistoryMessage};
use crate::model::Provider;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The most that is held at once, so the longest line that can be read.
pub const MAX_LINE: u64 = 4 * 1024 * 1024;
/// The most that one request reads while it looks back for the newest messages.
pub const MAX_BACK: u64 = 4 * MAX_LINE;
const STEP: u64 = 256 * 1024;

pub struct Transcript {
    file: File,
    provider: Provider,
    /// Where the last whole line ends. A line still being written is left for the next request.
    pub end: u64,
}

/// What was read, and where reading stopped.
pub struct Part {
    pub messages: Vec<HistoryMessage>,
    /// Going forward the end of it, going back its start.
    pub at: u64,
}

impl Transcript {
    pub fn open(path: &Path, provider: Provider) -> std::io::Result<Transcript> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut t = Transcript { file, provider, end: 0 };
        t.end = t.last_line_end(len)?;
        Ok(t)
    }

    /// Where an unfinished last line is longer than [`MAX_LINE`], it counts as read up to that much before its end: no
    /// request reads it anyway.
    fn last_line_end(&mut self, len: u64) -> std::io::Result<u64> {
        let stop = len.saturating_sub(MAX_LINE);
        // Nearly always the file ends with its last line, and a phone asks again and again.
        let (mut end, mut step) = (len, 1_024);
        while end > stop {
            let start = end.saturating_sub(step).max(stop);
            step = STEP;
            if let Some(n) = self.bytes(start, end)?.iter().rposition(|b| *b == b'\n') {
                return Ok(start + n as u64 + 1);
            }
            end = start;
        }
        Ok(stop)
    }

    fn bytes(&mut self, from: u64, to: u64) -> std::io::Result<Vec<u8>> {
        let mut buf = vec![0; to.saturating_sub(from).min(MAX_LINE) as usize];
        self.file.seek(SeekFrom::Start(from))?;
        self.file.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Up to `limit` messages after `from`, and the rest of the line that reaches the limit. It reads [`MAX_LINE`] at
    /// most; where no line ends within that, it stops in the middle of the line, and the next part goes on from there.
    pub fn after(&mut self, from: u64, limit: usize) -> std::io::Result<Part> {
        let buf = self.bytes(from, self.end)?;
        let mut part = Part { messages: Vec::new(), at: from };
        for line in buf.split_inclusive(|b| *b == b'\n').filter(|l| l.ends_with(b"\n")) {
            if part.messages.len() >= limit {
                return Ok(part);
            }
            part.messages.extend(self.messages(line, part.at));
            part.at += line.len() as u64;
        }
        if part.at == from {
            part.at += buf.len() as u64;
        }
        Ok(part)
    }

    /// The whole lines before `before`, as many as one step holds: more of it when a line is longer. `read` counts what
    /// was read.
    pub fn before(&mut self, before: u64, read: &mut u64) -> std::io::Result<Part> {
        let mut step = STEP;
        loop {
            let start = before.saturating_sub(step);
            let buf = self.bytes(start, before)?;
            *read += buf.len() as u64;
            let first = match start {
                0 => Some(0),
                // The last byte ends the line that is looked for, so it does not count as the end of an earlier one.
                _ => buf[..buf.len() - 1].iter().position(|b| *b == b'\n').map(|n| n + 1),
            };
            let Some(first) = first else {
                if step == MAX_LINE {
                    return Ok(Part { messages: Vec::new(), at: start });
                }
                step = (step * 4).min(MAX_LINE);
                continue;
            };
            let mut part = Part { messages: Vec::new(), at: start + first as u64 };
            let mut at = part.at;
            for line in buf[first..].split_inclusive(|b| *b == b'\n') {
                part.messages.extend(self.messages(line, at));
                at += line.len() as u64;
            }
            return Ok(part);
        }
    }

    fn messages(&self, line: &[u8], at: u64) -> Vec<HistoryMessage> {
        parse_history_line(self.provider, &String::from_utf8_lossy(line), at, at + line.len() as u64, true)
    }
}
