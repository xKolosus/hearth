//! Following `hearth serve` at near-zero cost, as hearth-tui's follow.rs does: one long poll on the shared scan's
//! generation (serve answers when a scan finished, or after 25 s), the stored snapshot read from hearth.db (one
//! connection kept open) only when the generation rose, and Anvil's status (slots, unread mail) asked when it rose
//! or 25 s went by. When none answers it
//! starts `hearth serve` hidden (no console window), within `supervise`'s limit; past that limit it says serve is
//! down and looks again every 30 s. No other timer.

use crate::anvil_line::{unread_total, AnvilLine};
use crate::feed::{Feed, Observation};
use crate::supervise::Supervisor;
use crate::trace;
use crate::tray_state::{sessions_of, SessionView};
use chrono::{DateTime, Utc};
use hearth_core::serve::{Client, Request, Response, StatusView};
use hearth_core::{format_quota_summary, HearthDb, HearthPaths, Provider, QuotaBucket};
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
    let (mut after, mut queue) = (0u64, 0u64);
    let mut stored: Option<Stored> = None;
    let mut status: Option<(StatusView, Instant)> = None;
    let mut answered = false;
    // One hearth.db connection for the whole connection to serve, opened when first needed.
    let mut db: Option<HearthDb> = None;
    loop {
        let seen = queue;
        let generation = match client.call(Request::Snapshot { after, wait_secs: POLL_SECS, queue: Some(queue) }) {
            Ok(Response::Snapshot { published }) => {
                queue = published.queue;
                published.generation
            }
            _ => return Ended::Broke { answered },
        };
        let rose = generation > after;
        if rose {
            after = generation;
            if db.is_none() {
                db = HearthDb::open(paths).ok();
            }
            let ws = db.as_ref().and_then(|d| d.load_fast_snapshot(paths).ok().flatten());
            let now = Utc::now();
            stored = Some(match ws {
                Some(ws) => Stored { sessions: sessions_of(&ws, now), quota: quota_lines(&ws.quota, now) },
                None => Stored::default(),
            });
        }
        // Generation 0: serve has not finished its first scan, and hearth.db may still hold an old run's states.
        let Some(current) = &stored else { continue };
        // Anvil and mail are asked again when the scan or they moved on, or at the long poll's pace otherwise.
        if rose || queue != seen || status.as_ref().is_none_or(|(_, at)| at.elapsed() >= Duration::from_secs(u64::from(POLL_SECS))) {
            match client.call(Request::Status) {
                Ok(Response::Status { status: s }) => status = Some((s, Instant::now())),
                _ => return Ended::Broke { answered },
            }
        }
        let Some((status, _)) = &status else { continue };
        answered = true;
        let obs = observation(current, status);
        trace::log(|| format!("feed: generation {generation}, {} sessions, {} unread", obs.sessions.len(), obs.unread_mail));
        if !send(Feed::Live(obs)) {
            return Ended::Unheard;
        }
    }
}

/// What the tray keeps of the stored snapshot between scans.
#[derive(Default)]
struct Stored {
    sessions: Vec<SessionView>,
    quota: Vec<String>,
}

fn observation(stored: &Stored, status: &StatusView) -> Observation {
    Observation {
        sessions: stored.sessions.clone(),
        anvil: AnvilLine::from_slots(&status.slots),
        unread_mail: unread_total(&status.unread),
        quota: stored.quota.clone(),
    }
}

/// One line per provider that has quota buckets, in the providers' usual order.
pub fn quota_lines(buckets: &[QuotaBucket], now: DateTime<Utc>) -> Vec<String> {
    Provider::all_and(buckets.iter().map(|b| b.provider))
        .into_iter()
        .filter_map(|p| {
            let mine: Vec<QuotaBucket> = buckets.iter().filter(|b| b.provider == p).cloned().collect();
            (!mine.is_empty()).then(|| format!("{} quota: {}", p.short_tag(), format_quota_summary(&mine, now)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(provider: Provider, window: &str, left: f64) -> QuotaBucket {
        QuotaBucket {
            provider,
            id: window.into(),
            name: window.into(),
            window: window.into(),
            remaining_fraction: left,
            reset_time: None,
            description: None,
            group: String::new(),
        }
    }

    #[test]
    fn quota_is_one_line_per_provider_that_has_any() {
        let now = Utc::now();
        let buckets = vec![bucket(Provider::Anthropic, "weekly", 0.7), bucket(Provider::Google, "weekly", 0.25)];
        assert_eq!(quota_lines(&buckets, now), vec!["AGY quota: Wk 25% left", "CLAUDE quota: Wk 70% left"]);
        assert!(quota_lines(&[], now).is_empty());
    }
}
