//! Doors on 127.0.0.1. Every program of every account on this PC can knock there, so one without the secret gets little
//! time and little room.

use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Reads until a moment, however slowly the bytes come: a timeout for each read alone never ends for one that drips.
pub(crate) struct Until {
    pub(crate) stream: TcpStream,
    /// `None`: as long as the stream's own timeout says.
    pub(crate) end: Option<Instant>,
}

impl Read for Until {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(end) = self.end {
            let left = end.saturating_duration_since(Instant::now());
            if left < Duration::from_millis(1) {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(buf)
    }
}

/// How many may be inside at once without having shown the secret.
pub(crate) struct Room {
    taken: Arc<AtomicUsize>,
    most: usize,
}

/// One's place in a [`Room`], free again when it is dropped.
pub(crate) struct Place(Arc<AtomicUsize>);

impl Room {
    pub(crate) fn new(most: usize) -> Room {
        Room { taken: Arc::default(), most }
    }

    pub(crate) fn enter(&self) -> Option<Place> {
        let place = Place(Arc::clone(&self.taken));
        (self.taken.fetch_add(1, Ordering::SeqCst) < self.most).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_that_is_full_takes_one_more_only_when_one_leaves() {
        let room = Room::new(2);
        let (one, _two) = (room.enter().unwrap(), room.enter().unwrap());
        assert!(room.enter().is_none() && room.enter().is_none());
        drop(one);
        assert!(room.enter().is_some());
    }
}
