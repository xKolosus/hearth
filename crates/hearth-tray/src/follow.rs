//! Following `hearth serve` at near-zero cost, as hearth-tui's follow.rs does: one long poll on the shared scan's
//! generation (serve answers when a scan finished, or after 25 s), the stored snapshot read from hearth.db only
//! when the generation rose, and Anvil's status (slots, unread mail) asked on each answer. When none answers it
//! starts `hearth serve` hidden (no console window), within `supervise`'s limit; past that limit it says serve is
//! down and looks again every 30 s. No other timer.

use crate::anvil_line::{unread_total, AnvilLine};
use crate::feed::{Feed, Observation};
use crate::supervise::Supervisor;
use crate::tray_state::{sessions_of, SessionView};
use chrono::Utc;
use hearth_core::serve::{Client, Request, Response, StatusView};
use hearth_core::{load_fast_snapshot, HearthPaths};
use std::time::{Duration, Instant};

/// Seconds one long poll waits on serve (serve caps it at 25; the client reads for 30).
const POLL_SECS: u32 = 25;
/// How often to look for serve again while none answers.
const RETRY: Duration = Duration::from_secs(30);

/// Follows serve on its own thread. `deliver` gets each feed that differs from the last one and returns false
/// once nobody listens, which ends the thread.
pub fn spawn<F>(paths: HearthPaths, deliver: F)
where
    F: FnMut(Feed) -> bool + Send + 'static,
{
    let _ = std::thread::Builder::new().name("hearth-tray-follow".into()).spawn(move || follow(&paths, deliver));
}

/// How following one connection ended.
enum Ended {
    /// The UI thread is gone.
    Unheard,
    /// The connection failed; `answered` if serve had answered on it first (then reconnecting at once is worth it).
    Broke { answered: bool },
}

fn follow<F: FnMut(Feed) -> bool>(paths: &HearthPaths, mut deliver: F) {
    let mut last: Option<Feed> = None;
    let mut send = |feed: Feed| -> bool {
        if last.as_ref() == Some(&feed) {
            return true;
        }
        last = Some(feed.clone());
        deliver(feed)
    };
    let mut supervisor = Supervisor::default();
    loop {
        let client = match Client::connect(paths) {
            Ok(c) => Some(c),
            // connect_or_start starts serve with CREATE_NO_WINDOW and waits up to 5 s for it to answer.
            Err(_) if supervisor.try_start(Instant::now()) => Client::connect_or_start(paths).ok(),
            Err(_) => None,
        };
        if let Some(client) = client {
            match follow_connection(paths, client, &mut send) {
                Ended::Unheard => return,
                // Serve restarted or dropped one call: try again at once.
                Ended::Broke { answered: true } => continue,
                // Serve answers but not the long poll (an older build): treat it as down rather than spin.
                Ended::Broke { answered: false } => {}
            }
        }
        if !send(Feed::ServeDown) {
            return;
        }
        std::thread::sleep(RETRY);
    }
}

fn follow_connection(paths: &HearthPaths, mut client: Client, send: &mut impl FnMut(Feed) -> bool) -> Ended {
    let mut after = 0u64;
    let mut sessions: Option<Vec<SessionView>> = None;
    let mut answered = false;
    loop {
        let generation = match client.call(Request::Snapshot { after, wait_secs: POLL_SECS }) {
            Ok(Response::Snapshot { published }) => published.generation,
            _ => return Ended::Broke { answered },
        };
        if generation > after {
            after = generation;
            let stored = load_fast_snapshot(paths);
            sessions = Some(stored.map(|ws| sessions_of(&ws, Utc::now())).unwrap_or_default());
        }
        // Generation 0: serve has not finished its first scan, and hearth.db may still hold an old run's states.
        let Some(current) = &sessions else { continue };
        let status = match client.call(Request::Status) {
            Ok(Response::Status { status }) => status,
            _ => return Ended::Broke { answered },
        };
        answered = true;
        if !send(Feed::Live(observation(current, &status))) {
            return Ended::Unheard;
        }
    }
}

fn observation(sessions: &[SessionView], status: &StatusView) -> Observation {
    Observation {
        sessions: sessions.to_vec(),
        anvil: AnvilLine::from_slots(&status.slots),
        unread_mail: unread_total(&status.unread),
    }
}
