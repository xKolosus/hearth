//! The one waiting loop: for time to pass, for a slot to start or end, or for a message, whichever is first. Behind
//! `hearth wait`, `hearth inbox --wait`, and the MCP server's hearth_wait and hearth_read_inbox. It looks once a second
//! over one connection, and only looks: who waited reads the message, so nothing is marked read before it is shown.

use super::client::Client;
use super::protocol::{Request, Response, SlotView};
use crate::anvil::{SlotId, SlotState};
use crate::paths::HearthPaths;
use std::time::{Duration, Instant};

/// How often a wait looks: a message is seen within a second of being sent.
pub const WAIT_PAUSE: Duration = Duration::from_secs(1);
/// How long a wait keeps trying a serve that stopped answering (it is being restarted, say) before it gives up.
const RETRY_FOR: Duration = Duration::from_secs(10);

/// What about a slot ends the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotEvent {
    Started,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotWait {
    pub id: SlotId,
    pub until: SlotEvent,
    /// The waiter holds the slot (`hearth wait 12`): each look renews its lease. Off, another's slot is only watched,
    /// and one whose holder is gone still lapses.
    pub keep_lease: bool,
}

/// What a wait may end on. With no limit, slot or session it would never end: callers ask for at least one.
#[derive(Debug, Clone, Copy)]
pub struct WaitPlan<'a> {
    pub limit: Option<Duration>,
    pub slot: Option<SlotWait>,
    /// The session whose unread mail ends the wait.
    pub session: Option<&'a str>,
    pub pause: Duration,
}

// One value per wait, handed over once: its size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum WaitEnd {
    /// The slot started or ended: its state says which. One that ends before it ever started ends a wait for its start.
    Slot(SlotView),
    /// The slot was there and is on no list any more: it ended a while ago.
    SlotGone(SlotId),
    /// The session has unread mail, not marked read yet.
    Mail,
    TimeUp,
    /// `stopped` said so.
    Stopped,
}

/// Waits. `call` speaks to serve (a [`KeptClient`], or a script in tests); `on_slot` sees the slot at every look; a wait
/// that `stopped` calls off ends within one pause. The slot is looked at first and the time last, so a slot that has
/// its turn is never reported as anything else.
pub fn wait_for(
    call: &mut dyn FnMut(Request) -> Result<Response, String>,
    plan: &WaitPlan<'_>,
    on_slot: &mut dyn FnMut(&SlotView) -> Result<(), String>,
    stopped: &dyn Fn() -> bool,
) -> Result<WaitEnd, String> {
    let deadline = plan.limit.map(|l| Instant::now() + l);
    let mut seen = false;
    loop {
        if stopped() {
            return Ok(WaitEnd::Stopped);
        }
        if let Some(wanted) = plan.slot {
            match look_at_slot(call, wanted)? {
                Some(view) => {
                    seen = true;
                    on_slot(&view)?;
                    let over = match view.slot.state {
                        SlotState::Queued => false,
                        SlotState::Running => wanted.until == SlotEvent::Started,
                        _ => true,
                    };
                    if over {
                        return Ok(WaitEnd::Slot(view));
                    }
                }
                None if seen => return Ok(WaitEnd::SlotGone(wanted.id)),
                None => return Err(format!("no slot {} is waiting, running or just ended (it ended earlier or never existed); do not wait again.", wanted.id)),
            }
        }
        if let Some(session) = plan.session {
            if has_mail(call, session)? {
                return Ok(WaitEnd::Mail);
            }
        }
        let mut pause = plan.pause;
        if let Some(d) = deadline {
            let left = d.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(WaitEnd::TimeUp);
            }
            pause = pause.min(left);
        }
        std::thread::sleep(pause);
    }
}

fn look_at_slot(
    call: &mut dyn FnMut(Request) -> Result<Response, String>,
    wanted: SlotWait,
) -> Result<Option<SlotView>, String> {
    if wanted.keep_lease {
        // An ended slot takes no heartbeat: it is found in the status instead.
        if let Response::Slot { view, .. } = call(Request::Heartbeat { id: wanted.id })? {
            return Ok(Some(view));
        }
    }
    match call(Request::Status)? {
        Response::Status { status } => Ok(status.slots.into_iter().find(|v| v.slot.id == wanted.id)),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// A peek: nothing is marked read, and no key is needed.
fn has_mail(call: &mut dyn FnMut(Request) -> Result<Response, String>, session: &str) -> Result<bool, String> {
    let peek = Request::Inbox { session: session.into(), all: false, mark_read: false, key: None, route: None };
    match call(peek)? {
        Response::Inbox { messages } => Ok(!messages.is_empty()),
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// One connection to serve kept for a whole wait, opened again when serve was restarted meanwhile.
pub struct KeptClient<'a> {
    paths: &'a HearthPaths,
    client: Option<Client>,
    /// It has answered once: a failure after that is worth waiting out.
    reached: bool,
}

impl<'a> KeptClient<'a> {
    pub fn new(paths: &'a HearthPaths) -> Self {
        KeptClient { paths, client: None, reached: false }
    }

    pub fn call(&mut self, req: Request) -> Result<Response, String> {
        let started = Instant::now();
        loop {
            match self.try_once(req.clone()) {
                Ok(reply) => {
                    self.reached = true;
                    return Ok(reply);
                }
                Err(e) if !self.reached || started.elapsed() >= RETRY_FOR => return Err(e),
                Err(_) => std::thread::sleep(WAIT_PAUSE),
            }
        }
    }

    fn try_once(&mut self, req: Request) -> Result<Response, String> {
        let mut client = match self.client.take() {
            Some(c) => c,
            None => Client::connect_or_start(self.paths)?,
        };
        // Kept only while it answers: a failed one is dropped, and the next try opens another.
        let reply = client.call(req)?;
        self.client = Some(client);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anvil::{Budget, BudgetSummary, JobKind, Load, Slot, Weight};
    use crate::mailbox::{AgentMessage, NeedsAction, SenderCheck};
    use crate::serve::StatusView;
    use chrono::Utc;

    fn view(id: SlotId, state: SlotState) -> SlotView {
        let now = Utc::now();
        let slot = Slot {
            id,
            holder: "h".into(),
            provider: None,
            repo: "hearth".into(),
            command: "cargo test".into(),
            kind: JobKind::Test,
            weight: Weight::exclusive(),
            pid: 1,
            expected_secs: None,
            state,
            lease_expires_at: now,
            created_at: now,
            started_at: None,
            ended_at: None,
            night_only: false,
            night_skip: false,
            failed: None,
            session: None,
            name: None,
        };
        SlotView { slot, position: None, deferred: None, waits_for: None }
    }

    fn status(slots: Vec<SlotView>) -> Response {
        let load = Load { cores: 0, ram_mb: 0, disk_heavy: 0, exclusive: false, running: 0 };
        let summary =
            BudgetSummary { budget: Budget { cores: 4, ram_mb: 1024 }, in_use: load, queued: 0, free_cores: 4, free_ram_mb: 1024 };
        Response::Status { status: StatusView { summary, slots, unread: vec![], holds: vec![] } }
    }

    fn inbox(n: i64) -> Response {
        let message = |id| AgentMessage {
            id,
            from_provider: None,
            from_session_id: Some("lead".into()),
            to_provider: None,
            to_session_id: "me".into(),
            repo: None,
            body: "stop".into(),
            created_at: Utc::now(),
            read_at: None,
            needs_action: NeedsAction::None,
            depth: 0,
            sender: SenderCheck::Checked,
            from_person: false,
        };
        Response::Inbox { messages: (0..n).map(message).collect() }
    }

    fn plan<'a>(limit_ms: Option<u64>, slot: Option<SlotWait>, session: Option<&'a str>) -> WaitPlan<'a> {
        WaitPlan { limit: limit_ms.map(Duration::from_millis), slot, session, pause: Duration::from_millis(1) }
    }

    fn watch(until: SlotEvent) -> Option<SlotWait> {
        Some(SlotWait { id: 7, until, keep_lease: false })
    }

    /// Runs a wait against a script; returns how it ended and what was asked.
    fn run(plan: &WaitPlan<'_>, mut answer: impl FnMut(&Request, usize) -> Response) -> (Result<WaitEnd, String>, Vec<Request>) {
        let mut asked: Vec<Request> = Vec::new();
        let mut call = |req: Request| {
            asked.push(req.clone());
            Ok(answer(&req, asked.len()))
        };
        let end = wait_for(&mut call, plan, &mut |_| Ok(()), &|| false);
        (end, asked)
    }

    #[test]
    fn a_message_ends_a_wait_before_its_time_and_is_only_peeked_at() {
        let started = Instant::now();
        let (end, asked) = run(&plan(Some(60_000), None, Some("me")), |_, n| inbox(i64::from(n >= 3)));
        assert_eq!(end, Ok(WaitEnd::Mail));
        assert!(started.elapsed() < Duration::from_secs(30), "long before its minute");
        assert_eq!(asked.len(), 3);
        assert!(asked.iter().all(|r| matches!(r, Request::Inbox { mark_read: false, all: false, .. })), "{asked:?}");
    }

    #[test]
    fn mail_already_there_ends_the_wait_at_its_first_look() {
        let (end, asked) = run(&plan(Some(60_000), None, Some("me")), |_, _| inbox(3));
        assert_eq!((end, asked.len()), (Ok(WaitEnd::Mail), 1));
    }

    #[test]
    fn without_a_message_the_time_ends_it_and_without_a_session_no_mail_is_looked_at() {
        let started = Instant::now();
        let (end, _) = run(&plan(Some(30), None, Some("me")), |_, _| inbox(0));
        assert_eq!(end, Ok(WaitEnd::TimeUp));
        assert!(started.elapsed() >= Duration::from_millis(30));
        let (end, asked) = run(&plan(Some(5), None, None), |_, _| inbox(9));
        assert_eq!((end, asked.len()), (Ok(WaitEnd::TimeUp), 0));
    }

    #[test]
    fn a_slot_ends_the_wait_when_it_starts_or_when_it_ends_as_asked() {
        let states = [SlotState::Queued, SlotState::Running, SlotState::Running, SlotState::Done];
        let at = |n: usize| status(vec![view(3, SlotState::Running), view(7, states[(n - 1).min(3)])]);
        let (end, asked) = run(&plan(None, watch(SlotEvent::Started), None), |_, n| at(n));
        assert!(matches!(&end, Ok(WaitEnd::Slot(v)) if v.slot.id == 7 && v.slot.state == SlotState::Running), "{end:?}");
        assert_eq!(asked.len(), 2);
        let (end, asked) = run(&plan(None, watch(SlotEvent::Ended), None), |_, n| at(n));
        assert!(matches!(&end, Ok(WaitEnd::Slot(v)) if v.slot.state == SlotState::Done), "{end:?}");
        assert_eq!(asked.len(), 4);
        assert!(asked.iter().all(|r| *r == Request::Status), "a watched slot's lease is never renewed: {asked:?}");
    }

    #[test]
    fn a_slot_that_has_its_turn_wins_over_a_message() {
        let both = |req: &Request, _| match req {
            Request::Heartbeat { id: 7 } => Response::Slot { view: view(7, SlotState::Running), secret: None },
            _ => inbox(1),
        };
        let mine = Some(SlotWait { id: 7, until: SlotEvent::Started, keep_lease: true });
        let (end, asked) = run(&plan(None, mine, Some("me")), both);
        assert!(matches!(end, Ok(WaitEnd::Slot(_))), "{end:?}");
        assert_eq!(asked.len(), 1, "its mail stays for the next look");
        // Waiting for its end, the message is first, and the job goes on.
        let mine = Some(SlotWait { id: 7, until: SlotEvent::Ended, keep_lease: true });
        let (end, asked) = run(&plan(None, mine, Some("me")), both);
        assert_eq!(end, Ok(WaitEnd::Mail));
        assert!(!asked.iter().any(|r| matches!(r, Request::Release { .. })), "{asked:?}");
    }

    #[test]
    fn an_ended_slot_of_its_own_is_found_in_the_status() {
        let mine = Some(SlotWait { id: 7, until: SlotEvent::Ended, keep_lease: true });
        let (end, _) = run(&plan(None, mine, None), |req, _| match req {
            Request::Heartbeat { .. } => Response::error("slot 7 is done"),
            _ => status(vec![view(7, SlotState::Expired)]),
        });
        assert!(matches!(&end, Ok(WaitEnd::Slot(v)) if v.slot.state == SlotState::Expired), "{end:?}");
    }

    #[test]
    fn an_unknown_slot_is_an_error_and_one_that_left_the_list_has_ended() {
        let (end, _) = run(&plan(Some(60_000), watch(SlotEvent::Ended), None), |_, _| status(vec![]));
        assert!(end.unwrap_err().contains("no slot 7"));
        let (end, _) = run(&plan(Some(60_000), watch(SlotEvent::Ended), None), |_, n| match n {
            1 => status(vec![view(7, SlotState::Running)]),
            _ => status(vec![]),
        });
        assert_eq!(end, Ok(WaitEnd::SlotGone(7)));
    }

    #[test]
    fn a_wait_called_off_ends_without_looking_again() {
        let looks = std::cell::Cell::new(0);
        let mut call = |_| {
            looks.set(looks.get() + 1);
            Ok(inbox(0))
        };
        let end = wait_for(&mut call, &plan(None, None, Some("me")), &mut |_| Ok(()), &|| looks.get() == 2);
        assert_eq!((end, looks.get()), (Ok(WaitEnd::Stopped), 2));
    }

    #[test]
    fn a_refusal_from_serve_ends_the_wait_with_its_words() {
        let (end, _) = run(&plan(None, None, Some("me")), |_, _| Response::error("disk full"));
        assert_eq!(end, Err("disk full".into()));
    }
}
