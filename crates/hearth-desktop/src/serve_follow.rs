//! Phase B shared-scan follower for `hearth-desktop`: subscribes to `hearth serve`'s
//! `Request::Snapshot` long-poll on a single background thread so an
//! idle desktop does ZERO directory scans, ZERO SQLite writes, and ~0% CPU.
//!
//! Whenever `serve`'s scan generation rises, reads the pre-indexed snapshot from `hearth.db`
//! (~10-15 ms) and fetches `Request::Status` (Anvil slots + budget + unread mail), overlaying
//! any live Anvil hold onto `snapshot.build_lock` so the top bar and Claims view always show
//! the machine's real lock state.

use chrono::Utc;
use hearth_core::anvil::SlotState;
use hearth_core::serve::{Client, Request, Response, StatusView};
use hearth_core::{BuildLock, HearthDb, HearthPaths, WorkspaceSnapshot};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

/// Long-poll wait seconds (serve caps at 25; client read timeout is 30).
const POLL_SECS: u32 = 25;
/// Retry cadence when `hearth serve` cannot be reached.
const RETRY_SLEEP: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub enum ServeEvent {
    /// Connected to `hearth serve` and received a fresh snapshot and/or Anvil status.
    Update {
        snapshot: Option<WorkspaceSnapshot>,
        anvil: Option<StatusView>,
    },
    /// `hearth serve` could not be reached; desktop may use its fallback local poll.
    Disconnected,
}

/// Spawns the background long-poll follower thread. Exits automatically when `tx` is dropped.
pub fn spawn(paths: HearthPaths, tx: Sender<ServeEvent>) {
    let _ = thread::Builder::new()
        .name("hearth-desktop-serve-follow".into())
        .spawn(move || follow_loop(paths, tx));
}

fn follow_loop(paths: HearthPaths, tx: Sender<ServeEvent>) {
    let mut db = HearthDb::open(&paths).ok();
    let mut disconnected_sent = false;

    loop {
        match Client::connect_or_start(&paths) {
            Ok(mut client) => {
                disconnected_sent = false;
                if !follow_connection(&paths, &mut db, &mut client, &tx) {
                    return;
                }
            }
            Err(_) => {
                if !disconnected_sent {
                    disconnected_sent = true;
                    if tx.send(ServeEvent::Disconnected).is_err() {
                        return;
                    }
                }
                thread::sleep(RETRY_SLEEP);
            }
        }
    }
}

/// What of the queue and the mail shows in the window: each job with its state, its place in line and what it waits
/// for, and the unread mail.
type AnvilSig = (Vec<(u64, SlotState, Option<usize>, Option<String>)>, Vec<(String, u32)>);

fn anvil_sig(status: &StatusView) -> AnvilSig {
    let jobs = status.slots.iter().map(|v| (v.slot.id, v.slot.state, v.position, v.waits_for.clone())).collect();
    (jobs, status.unread.clone())
}

/// Follows one connection until it drops (returns `true` to reconnect) or the UI closes (`false`).
fn follow_connection(
    paths: &HearthPaths,
    db: &mut Option<HearthDb>,
    client: &mut Client,
    tx: &Sender<ServeEvent>,
) -> bool {
    let (mut after, mut queue) = (0u64, 0u64);
    let mut last_anvil: Option<AnvilSig> = None;

    loop {
        let request = Request::Snapshot { after, wait_secs: POLL_SECS, queue: Some(queue) };
        let generation = match client.call(request) {
            Ok(Response::Snapshot { published }) => {
                queue = published.queue;
                published.generation
            }
            _ => return true,
        };

        let anvil = match client.call(Request::Status) {
            Ok(Response::Status { status }) => Some(status),
            _ => None,
        };

        let sig = anvil.as_ref().map(anvil_sig);
        let anvil_changed = sig != last_anvil;
        last_anvil = sig;

        let snap = if generation > after {
            after = generation;
            if db.is_none() {
                *db = HearthDb::open(paths).ok();
            }
            db.as_ref()
                .and_then(|conn| conn.load_fast_snapshot(paths).ok().flatten())
                .map(|mut ws| {
                    if let Some(ref st) = anvil {
                        overlay_anvil_status(&mut ws, st);
                    }
                    ws
                })
        } else {
            None
        };

        if snap.is_some() || anvil_changed {
            if tx
                .send(ServeEvent::Update {
                    snapshot: snap,
                    anvil,
                })
                .is_err()
            {
                return false;
            }
        }
    }
}

/// Surfaces a live Anvil running slot into `snapshot.build_lock` when no external machine lock is
/// already displayed, so the top bar and Claims view always reflect real running builds.
pub fn overlay_anvil_status(snap: &mut WorkspaceSnapshot, status: &StatusView) {
    if snap.build_lock.is_some() {
        return;
    }
    if let Some(running) = status
        .slots
        .iter()
        // Only a job that takes the whole machine locks it; the others share it.
        .find(|sv| sv.slot.state == SlotState::Running && sv.slot.weight.exclusive)
    {
        let s = &running.slot;
        snap.build_lock = Some(BuildLock {
            holder: s.holder.clone(),
            provider: s.provider,
            repo: s.repo.clone(),
            command: s.command.clone(),
            acquired_at: s.started_at.unwrap_or_else(Utc::now),
            pid: s.pid,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::anvil::{Budget, BudgetSummary, DiskLoad, JobKind, Load, Slot, Weight};
    use hearth_core::serve::SlotView;

    #[test]
    fn overlay_surfaces_live_anvil_running_slot_when_no_external_lock() {
        let mut snap = crate::ui::empty_snapshot();
        let slot = Slot {
            id: 7,
            holder: "hearth-build".into(),
            provider: Some(hearth_core::Provider::Google),
            repo: "hearth".into(),
            command: "cargo test".into(),
            kind: JobKind::Test,
            weight: Weight::new(2, 2048, DiskLoad::Light),
            state: SlotState::Running,
            pid: 1234,
            created_at: Utc::now(),
            started_at: Some(Utc::now()),
            ended_at: None,
            lease_expires_at: Utc::now() + chrono::Duration::seconds(90),
            expected_secs: Some(60),
            night_only: false,
            night_skip: false,
            failed: None,
            session: None,
            name: None,
        };
        let mut status = StatusView {
            summary: BudgetSummary {
                budget: Budget { cores: 4, ram_mb: 13_312 },
                in_use: Load { cores: 2, ram_mb: 2048, disk_heavy: 0, exclusive: false, running: 1 },
                queued: 0,
                free_cores: 2,
                free_ram_mb: 11_264,
            },
            slots: vec![SlotView {
                slot,
                position: None,
                deferred: None, waits_for: None,
            }],
            unread: Vec::new(),
            holds: Vec::new(),
        };
        overlay_anvil_status(&mut snap, &status);
        assert!(snap.build_lock.is_none(), "a job that shares the machine locks nothing");
        status.slots[0].slot.weight = Weight::exclusive();
        overlay_anvil_status(&mut snap, &status);
        let lock = snap.build_lock.expect("running Anvil slot surfaced as build lock");
        assert_eq!(lock.repo, "hearth");
        assert_eq!(lock.command, "cargo test");
    }
}
