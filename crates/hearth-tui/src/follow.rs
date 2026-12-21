//! Reading serve's shared scan instead of walking the transcript folders. `current_snapshot` is what one CLI
//! command reads; `follow_serve` is the TUI's long poll on the scan's generation, reading the stored snapshot from
//! hearth.db (no transcript touched) whenever it rises. When serve cannot be reached or is an older build, both
//! fall back to Hearth's own walk.

use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthEngine, Snapshot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Seconds one long poll waits on serve (serve caps it at 25; the client reads for 30).
const POLL_SECS: u32 = 25;
/// Failed calls in a row before following stops.
const GIVE_UP_AFTER: u32 = 3;

/// Starts following on a background thread; `deliver` gets each new snapshot and returns false to stop. The flag
/// says whether following still works.
pub fn follow_serve<F>(engine: HearthEngine, deliver: F) -> Arc<AtomicBool>
where
    F: Fn(Snapshot) -> bool + Send + 'static,
{
    let following = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&following);
    std::thread::spawn(move || {
        let mut after = 0u64;
        let mut failures = 0u32;
        while failures < GIVE_UP_AFTER {
            match next_generation(&engine, after) {
                Some(generation) => {
                    failures = 0;
                    if generation > after {
                        after = generation;
                        if let Some(snap) = engine.stored_snapshot() {
                            if !deliver(snap) {
                                break;
                            }
                        }
                    }
                }
                None => {
                    failures += 1;
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }
        flag.store(false, Ordering::SeqCst);
    });
    following
}

/// The snapshot one command should show: serve's stored result when serve runs and has scanned since it started,
/// otherwise a walk of Hearth's own. Never starts serve, so a one-off command leaves nothing running.
pub fn current_snapshot(engine: &HearthEngine) -> Snapshot {
    let scanned = Client::connect(&engine.paths.raw)
        .ok()
        .and_then(|mut c| generation(&mut c, 0, 0))
        .is_some_and(|g| g > 0);
    let stored = if scanned { engine.stored_snapshot() } else { None };
    stored.unwrap_or_else(|| engine.snapshot(false))
}

/// One long poll: the generation serve published, or `None` if serve could not answer it.
fn next_generation(engine: &HearthEngine, after: u64) -> Option<u64> {
    let mut client = Client::connect_or_start(&engine.paths.raw).ok()?;
    generation(&mut client, after, POLL_SECS)
}

fn generation(client: &mut Client, after: u64, wait_secs: u32) -> Option<u64> {
    match client.call(Request::Snapshot { after, wait_secs, queue: None }).ok()? {
        Response::Snapshot { published } => Some(published.generation),
        _ => None,
    }
}
