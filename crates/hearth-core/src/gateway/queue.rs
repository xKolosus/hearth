//! Anvil's queue as the gateway reads it. The gateway runs in a program of its own, so it asks `hearth serve` over serve's
//! own protocol, and never for longer than [`WITHIN`]: a serve that hangs costs a phone the queue, nothing else.

use crate::anvil::{Slot, SlotId};
use crate::serve::{Client, Endpoint, Request, Response, StatusView};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long serve may take to answer. After one answer that did not come, nobody asks for as long again.
const WITHIN: Duration = Duration::from_secs(2);

/// The queue, taken in one go, so that no job is without its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueView {
    /// `None` when only the live jobs were asked for.
    pub status: Option<StatusView>,
    /// The live jobs with their places in line.
    pub live: Vec<(Slot, Option<usize>)>,
    /// The main folder of the repository each job runs in, where known.
    pub folders: Vec<(SlotId, String)>,
}

/// Where the queue is read.
pub trait QueueSource: Send + Sync {
    /// `None` when it cannot be read now. Without `all`, only what tells whether it changed.
    fn queue(&self, all: bool) -> Option<QueueView>;
}

/// The running `hearth serve`. The connection is kept between two questions.
pub struct ServeLink {
    /// With a token that serve takes for this one question only.
    serve: Endpoint,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    client: Option<Client>,
    failed: Option<Instant>,
}

impl ServeLink {
    pub fn new(serve: Endpoint) -> ServeLink {
        ServeLink { serve, kept: Mutex::default() }
    }
}

impl QueueSource for ServeLink {
    fn queue(&self, all: bool) -> Option<QueueView> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.failed.is_some_and(|t| t.elapsed() < WITHIN) {
            return None;
        }
        // Serve closes a connection that nobody used for minutes: then a new one is tried at once.
        for client in [kept.client.take(), None] {
            let asked = Instant::now();
            let was_kept = client.is_some();
            let Some(mut client) = client.or_else(|| Client::at(&self.serve, WITHIN).ok()) else { break };
            match client.call(Request::ReadQueue { all }) {
                Ok(Response::Queue { queue }) => {
                    (kept.client, kept.failed) = (Some(client), None);
                    return Some(*queue);
                }
                Err(_) if was_kept && asked.elapsed() < WITHIN / 2 => {}
                _ => break,
            }
        }
        kept.failed = Some(Instant::now());
        None
    }
}

/// The tests have the service in the same program.
#[cfg(test)]
impl QueueSource for std::sync::Arc<Mutex<crate::serve::Service>> {
    fn queue(&self, all: bool) -> Option<QueueView> {
        self.lock().ok()?.read_queue(all, chrono::Utc::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// Something in serve's place that answers each line with `answer`, and says nothing while that is `None`.
    fn serve_that(answer: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Endpoint {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = Endpoint { port: door.local_addr().unwrap().port(), token: "made-up".into(), pid: 0 };
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for mut stream in door.incoming().flatten() {
                let answer = Arc::clone(&answer);
                std::thread::spawn(move || {
                    for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                        if let Some(text) = answer(&line) {
                            let _ = writeln!(stream, "{text}");
                        }
                    }
                });
            }
        });
        endpoint
    }

    #[test]
    fn a_serve_that_hangs_costs_a_moment_and_then_nothing_until_it_answers_again() {
        let hangs = Arc::new(AtomicBool::new(true));
        let empty = QueueView { status: None, live: Vec::new(), folders: vec![(7, "D:/code/shop".into())] };
        let line = serde_json::to_string(&Response::Queue { queue: Box::new(empty.clone()) }).unwrap();
        let serve = serve_that({
            let hangs = Arc::clone(&hangs);
            move |_| (!hangs.load(Ordering::SeqCst)).then(|| line.clone())
        });
        let link = ServeLink::new(serve);
        let took = |link: &ServeLink| {
            let t = Instant::now();
            (link.queue(false), t.elapsed())
        };
        let (none, first) = took(&link);
        assert!(none.is_none() && first >= WITHIN && first < WITHIN * 2, "{first:?}");
        let (none, next) = took(&link);
        assert!(none.is_none() && next < Duration::from_millis(500), "{next:?}");
        hangs.store(false, Ordering::SeqCst);
        std::thread::sleep(WITHIN);
        assert_eq!(took(&link).0, Some(empty.clone()));
        assert_eq!(took(&link).0, Some(empty), "and over the connection it kept");
    }

    #[test]
    fn without_a_serve_there_is_no_queue() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(ServeLink::new(Endpoint { port, token: "made-up".into(), pid: 0 }).queue(true).is_none());
    }
}
