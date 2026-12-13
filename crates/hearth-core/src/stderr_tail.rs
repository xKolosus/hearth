//! The last bytes a child wrote to stderr. The pipe is read on its own thread so a chatty run can never fill it
//! and hang, and only the tail is kept, so a long run's noise cannot grow without bound.

use std::io::{ErrorKind, Read};
use std::thread::JoinHandle;

/// How much of a run's stderr is kept for its error view.
pub const STDERR_TAIL_BYTES: usize = 64 * 1024;

/// A byte buffer that keeps only the last `cap` bytes pushed into it.
#[derive(Debug, Clone)]
pub struct Tail {
    cap: usize,
    bytes: Vec<u8>,
    /// Whether older bytes were dropped, so the front may start inside a character.
    cut: bool,
}

impl Tail {
    pub fn new(cap: usize) -> Self {
        Tail { cap, bytes: Vec::new(), cut: false }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        if chunk.len() >= self.cap {
            self.cut |= !self.bytes.is_empty() || chunk.len() > self.cap;
            self.bytes.clear();
            self.bytes.extend_from_slice(&chunk[chunk.len() - self.cap..]);
            return;
        }
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > self.cap {
            let excess = self.bytes.len() - self.cap;
            self.bytes.drain(..excess);
            self.cut = true;
        }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The kept text. A character cut in half at the front is dropped rather than shown as a replacement mark.
    pub fn text(&self) -> String {
        let skip = if self.cut {
            // A UTF-8 character has at most three continuation bytes.
            self.bytes.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count()
        } else {
            0
        };
        String::from_utf8_lossy(&self.bytes[skip..]).into_owned()
    }
}

/// Reads `source` to its end on a new thread; joining the handle gives the last `cap` bytes.
pub fn drain_tail<R: Read + Send + 'static>(mut source: R, cap: usize) -> JoinHandle<Tail> {
    std::thread::spawn(move || {
        let mut tail = Tail::new(cap);
        let mut buf = [0u8; 8192];
        loop {
            match source.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => tail.push(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        tail
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_short_stream_is_kept_whole() {
        let mut tail = Tail::new(16);
        tail.push(b"hello ");
        tail.push(b"world");
        assert_eq!(tail.text(), "hello world");
    }

    #[test]
    fn only_the_last_cap_bytes_are_kept_across_many_pushes() {
        let mut tail = Tail::new(10);
        for i in 0..100u8 {
            tail.push(&[b'a' + (i % 26)]);
        }
        assert_eq!(tail.len(), 10);
        let expected: Vec<u8> = (90..100u8).map(|i| b'a' + (i % 26)).collect();
        assert_eq!(tail.bytes(), expected.as_slice());
    }

    #[test]
    fn one_chunk_larger_than_the_cap_keeps_its_end() {
        let mut tail = Tail::new(4);
        tail.push(b"ab");
        tail.push(b"0123456789");
        assert_eq!(tail.text(), "6789");
    }

    #[test]
    fn a_character_cut_at_the_front_is_dropped() {
        let mut tail = Tail::new(5);
        // "é" is two bytes (0xC3 0xA9); keeping five bytes of "xé1234" cuts it in half.
        tail.push("xé1234".as_bytes());
        assert_eq!(tail.text(), "1234");
    }

    #[test]
    fn draining_a_large_stream_keeps_the_last_64_kb() {
        let mut data = vec![b'x'; 200 * 1024];
        let end = b"the real error";
        data.extend_from_slice(end);
        let tail = drain_tail(Cursor::new(data), STDERR_TAIL_BYTES).join().unwrap();
        assert_eq!(tail.len(), STDERR_TAIL_BYTES);
        assert!(tail.text().ends_with("the real error"));
    }
}
