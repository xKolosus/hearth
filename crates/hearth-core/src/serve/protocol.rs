//! What clients (the CLI, hearth-mcp, the tray) and `hearth serve` say to each other: one JSON object per line over
//! loopback, each request carrying the per-user token. Fields added later are `#[serde(default)]`, so a line from an
//! older client still reads.
//!
//! Beyond the token: a slot is ended only with the release secret `RequestSlot` handed its holder, and an agent's
//! MCP server shows its registered session's key on mailbox requests. `Shutdown` stays token-only: only Cosmin's
//! own CLI holds the token by design (`hearth serve --stop`).

use crate::anvil::{
    past_keep_limit, BudgetSummary, Deferral, Focus, JobKind, Order, Slot, SlotId, SlotState, Usage, Weight,
};
use crate::mailbox::{AgentMessage, DeliveryRoute, NewMessage, SessionKey};
use crate::model::Provider;
use super::phone_lease::{PhoneHolder, PhoneLease};
use super::scan::Published;
use crate::gateway::{GatewayStatus, QueueView};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub token: String,
    pub request: Request,
}

/// A request for a slot. `weight: None` lets serve use the command's learned weight or the kind's default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotAsk {
    pub holder: String,
    pub provider: Option<Provider>,
    pub repo: String,
    pub command: String,
    pub kind: JobKind,
    pub weight: Option<Weight>,
    pub pid: u32,
    pub expected_secs: Option<u32>,
    /// Never bypassed by lighter jobs queued after it (`hearth run --build-lock`).
    #[serde(default)]
    pub strict: bool,
    /// -1 low, 0 normal, 1 high. Stored, not acted on: the person says what goes first ([`Request::SetFocus`]).
    #[serde(default)]
    pub priority: i8,
    /// Start only after this slot. Stored; ordering by it comes later.
    #[serde(default)]
    pub after: Option<SlotId>,
    /// The job's hard cap (`hearth run --max-minutes`): the night window's last resort for how long it will run.
    #[serde(default)]
    pub max_minutes: Option<u32>,
    /// Skip the night window (`hearth run --now`): never deferred, and recorded on the slot.
    #[serde(default)]
    pub now: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_token: Option<String>,
    /// The session that asks, when its agent says which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the job is for, in the asker's words (`hearth run --name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The main folder of the repository the job runs in ([`crate::repo::main_folder`]): which project it is, whatever
    /// `repo` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

impl SlotAsk {
    /// How the slot asked to be ordered.
    pub fn order(&self) -> Order {
        Order { priority: self.priority.clamp(-1, 1), after: self.after, strict: self.strict }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Answers `ok`: lets a client check that the endpoint is really serve and the token is right.
    Ping,
    /// Answered with the slot and its release secret.
    RequestSlot { ask: SlotAsk },
    Heartbeat { id: SlotId },
    /// `usage` only for a run that succeeded: it is what Anvil learns the command's weight from. `secret` is the
    /// one `RequestSlot` returned: without it the slot is not ended.
    Release {
        id: SlotId,
        usage: Option<Usage>,
        #[serde(default)]
        secret: Option<String>,
    },
    /// The holder stopped the job at its time cap; nothing is learned from it. Needs the release secret too.
    TimedOut {
        id: SlotId,
        #[serde(default)]
        secret: Option<String>,
    },
    /// The holder's command could not start or did not succeed; nothing is learned from it. Needs the release secret
    /// too. A serve older than this answers "bad request".
    Failed {
        id: SlotId,
        reason: String,
        #[serde(default)]
        secret: Option<String>,
    },
    /// A running slot goes back in line, keeping its id and age (its holder found the build lock taken by hand).
    /// Answered with the slot. Needs the release secret. A serve older than this answers "bad request".
    Requeue {
        id: SlotId,
        #[serde(default)]
        secret: Option<String>,
    },
    Status,
    /// Puts one project first until a time, in place of any other. Only `hearth anvil focus` sends it: no agent's
    /// tool does. Answered with the focus. A serve older than this, or than the two below, answers "bad request".
    SetFocus { focus: Focus },
    /// Ends the focus. `hearth anvil focus off` only, as above. Answered with no focus.
    EndFocus,
    /// The focus that is on, if any.
    Focus,
    /// An agent's MCP server names the session it works in, once; answered with the key it shows from then on.
    Register {
        session: String,
        #[serde(default)]
        provider: Option<Provider>,
        pid: u32,
    },
    /// With `key`, serve records the key's session as the sender; without one (a shell), the stated sender or
    /// "cosmin".
    Send {
        message: NewMessage,
        #[serde(default)]
        key: Option<SessionKey>,
    },
    /// With `key`, mail is marked read only in the key's own inbox: another session's is peek-only. `route` is what
    /// the delivery record notes as having delivered what is marked read (older clients send none).
    Inbox {
        session: String,
        all: bool,
        mark_read: bool,
        #[serde(default)]
        key: Option<SessionKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<DeliveryRoute>,
    },
    /// One message by id (`hearth inbox --id N`); answered as an inbox of one, or none.
    Message {
        id: i64,
        mark_read: bool,
        #[serde(default)]
        key: Option<SessionKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<DeliveryRoute>,
    },
    /// Marks these of `session`'s messages read: the ones a digest delivered, not the ones it only counted. `route`
    /// is the hook that showed the digest. With `tell`, the answer is `Marked`: another hook may have been first.
    MarkRead {
        session: String,
        ids: Vec<i64>,
        #[serde(default)]
        key: Option<SessionKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<DeliveryRoute>,
        #[serde(default)]
        tell: bool,
    },
    /// What `session` sent, newest first, with read times.
    Outbox { session: String, limit: u32 },
    /// Answers once serve's shared scan is past generation `after`, or after `wait_secs` (at most 25): front ends
    /// then read the stored snapshot from hearth.db instead of walking the transcript folders themselves. With `queue`
    /// (the last answer's), a change of the build queue or the mail is answered at once too.
    Snapshot {
        after: u64,
        wait_secs: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queue: Option<u64>,
    },
    /// The queue for the gateway's program, read without any side effect. Without `all`, only the live jobs.
    ReadQueue { all: bool },
    /// How the gateway for phones stands, once `order` is taken. Answered at once: what changes, changes after it. A
    /// serve older than this answers "bad request".
    Gateway { order: GatewayOrder },
    /// Takes a phone for `holder`, or renews its lease, for `seconds` from now (at most 900; 120 when not said). Answered
    /// with the lease that is in force and whether it is the asker's. A serve older than this, or than the two below,
    /// answers "bad request".
    PhoneAcquire {
        device: String,
        holder: PhoneHolder,
        #[serde(default)]
        seconds: Option<u32>,
    },
    /// Frees a phone. Refused while somebody else has it; one that nobody has is free already.
    PhoneRelease { device: String, holder: PhoneHolder },
    /// Which phones are in use, and by whom.
    PhoneLeases,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayOrder {
    /// Only say how it stands.
    Look,
    /// Do as the settings say now.
    Apply,
    /// The same, and with the certificate there is now, though the settings are as before.
    StartAnew,
}

/// A slot and, while queued, its place in line (1 = next).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotView {
    pub slot: Slot,
    pub position: Option<usize>,
    /// Set while the slot is queued for the night and the window is shut: what it waits for.
    #[serde(default)]
    pub deferred: Option<Deferral>,
    /// Why it waits: "waits for memory: needs 2.9 GB, the running jobs leave 0.9 GB", "waits behind #1 in line, which goes next"
    /// or, held by a focus, "waits: Hearth goes first until 21:45". An older serve says it only for the first in line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<String>,
}

/// How long a slot has been held when serve answered, and whether a running one is past its keep limit (an
/// agent that forgot to release it). Kept beside `SlotView`, not in it, so front ends that build views keep building.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldAge {
    pub id: SlotId,
    /// Seconds queued, running, or (once ended) held in all.
    pub held_secs: i64,
    pub past_keep_limit: bool,
    /// Started ahead of the head of the queue by the short-job backfill rule (false from an older serve).
    #[serde(default)]
    pub backfilled: bool,
}

impl HoldAge {
    pub fn of(slot: &Slot, now: DateTime<Utc>) -> Self {
        let held_secs = match slot.ended_at {
            Some(end) => (end - slot.started_at.unwrap_or(slot.created_at)).num_seconds().max(0),
            None => slot.age_secs(now),
        };
        let overdue = slot.state == SlotState::Running
            && past_keep_limit(chrono::Duration::seconds(held_secs), slot.expected_secs);
        HoldAge { id: slot.id, held_secs, past_keep_limit: overdue, backfilled: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusView {
    pub summary: BudgetSummary,
    /// Live slots oldest first, then recent finished ones newest first.
    pub slots: Vec<SlotView>,
    pub unread: Vec<(String, u32)>,
    /// Each slot's hold age, in the order of `slots` (empty from an older serve).
    #[serde(default)]
    pub holds: Vec<HoldAge>,
}

impl StatusView {
    /// The age serve reported for slot `id`, if it sent one.
    pub fn hold_of(&self, id: SlotId) -> Option<&HoldAge> {
        self.holds.iter().find(|h| h.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    /// `secret` only in answer to `RequestSlot`: what `Release` and `TimedOut` must show.
    Slot {
        view: SlotView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<String>,
    },
    Released { id: SlotId, state: SlotState },
    Status { status: StatusView },
    Sent { id: i64 },
    /// The messages this `MarkRead` marked: those that were read before are left out.
    Marked { ids: Vec<i64> },
    Registered { key: SessionKey },
    /// The session key shown is not (or no longer) serve's, e.g. after serve restarted: register again.
    KeyRefused { message: String },
    Inbox { messages: Vec<AgentMessage> },
    Snapshot { published: Published },
    Focus {
        #[serde(default)]
        focus: Option<Focus>,
    },
    Queue { queue: Box<QueueView> },
    Gateway {
        status: GatewayStatus,
        /// The program that answers phones, while it runs.
        pid: Option<u32>,
    },
    PhoneLease {
        lease: PhoneLease,
        /// False: somebody else has the phone, and `lease` is theirs.
        yours: bool,
    },
    PhoneLeases {
        #[serde(default)]
        leases: Vec<PhoneLease>,
    },
    Ok,
    Error { message: String },
}

impl Response {
    pub fn error(message: impl Into<String>) -> Self {
        Response::Error { message: message.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_travel_as_one_json_line_tagged_by_op() {
        let env = Envelope {
            token: "t".into(),
            request: Request::RequestSlot {
                ask: SlotAsk {
                    holder: "h".into(),
                    provider: Some(Provider::Anthropic),
                    repo: "hearth".into(),
                    command: "cargo test".into(),
                    kind: JobKind::Test,
                    weight: None,
                    pid: 1,
                    expected_secs: None,
                    strict: true,
                    priority: 0,
                    after: None,
                    max_minutes: None,
                    now: false,
                    client_token: None,
                    session: None,
                    name: None,
                    folder: None,
                },
            },
        };
        let line = serde_json::to_string(&env).unwrap();
        assert!(!line.contains('\n'));
        assert!(line.contains(r#""op":"request_slot""#));
        assert!(line.contains(r#""kind":"test""#));
        assert_eq!(serde_json::from_str::<Envelope>(&line).unwrap(), env);
        let r = serde_json::to_string(&Response::Released { id: 3, state: SlotState::Done }).unwrap();
        assert_eq!(r, r#"{"kind":"released","id":3,"state":"done"}"#);
    }

    #[test]
    fn lines_from_an_older_client_still_read_without_the_new_fields() {
        let release: Request = serde_json::from_str(r#"{"op":"release","id":4,"usage":null}"#).unwrap();
        assert_eq!(release, Request::Release { id: 4, usage: None, secret: None });
        let send: Request = serde_json::from_str(
            r#"{"op":"send","message":{"from_provider":null,"from_session_id":"c-1","to_provider":null,
                "to_session_id":"n-1","repo":null,"body":"hi"}}"#,
        )
        .unwrap();
        assert!(matches!(send, Request::Send { key: None, .. }));
        let inbox: Request = serde_json::from_str(r#"{"op":"inbox","session":"n-1","all":false,"mark_read":true}"#).unwrap();
        assert!(matches!(inbox, Request::Inbox { key: None, .. }));
        let ask: Request = serde_json::from_str(
            r#"{"op":"request_slot","ask":{"holder":"h","provider":null,"repo":"hearth","command":"cargo test",
                "kind":"test","weight":null,"pid":1,"expected_secs":null}}"#,
        )
        .unwrap();
        let Request::RequestSlot { ask } = ask else { panic!("{ask:?}") };
        assert_eq!((ask.strict, ask.priority, ask.after), (false, 0, None));
        assert_eq!(ask.order(), Order::default());
        assert!(ask.client_token.is_none());
        let requeue: Request = serde_json::from_str(r#"{"op":"requeue","id":9}"#).unwrap();
        assert_eq!(requeue, Request::Requeue { id: 9, secret: None });
    }

    #[test]
    fn the_gateways_requests_travel() {
        for (order, word) in [(GatewayOrder::Look, "look"), (GatewayOrder::Apply, "apply"), (GatewayOrder::StartAnew, "start_anew")] {
            let line = serde_json::to_string(&Request::Gateway { order }).unwrap();
            assert_eq!(line, format!(r#"{{"op":"gateway","order":"{word}"}}"#));
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), Request::Gateway { order });
        }
        let on = GatewayStatus::On { addresses: vec!["192.168.1.20:7480".parse().unwrap()], encrypted: true };
        let line = serde_json::to_string(&Response::Gateway { status: on, pid: Some(7) }).unwrap();
        assert_eq!(line, r#"{"kind":"gateway","status":{"on":{"addresses":["192.168.1.20:7480"],"encrypted":true}},"pid":7}"#);
    }

    #[test]
    fn the_phones_requests_travel_and_short_lines_of_them_read() {
        let holder = PhoneHolder { session: "s-1".into(), seat: Some("a".into()), name: Some("Fix".into()), pid: Some(7) };
        let requests = [
            Request::PhoneAcquire { device: "emulator-5554".into(), holder: holder.clone(), seconds: Some(60) },
            Request::PhoneRelease { device: "emulator-5554".into(), holder: holder.clone() },
            Request::PhoneLeases,
        ];
        for (request, op) in requests.into_iter().zip(["phone_acquire", "phone_release", "phone_leases"]) {
            let line = serde_json::to_string(&request).unwrap();
            assert!(line.starts_with(&format!(r#"{{"op":"{op}""#)), "{line}");
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);
        }
        let short = r#"{"op":"phone_acquire","device":"ZY22","holder":{"session":"s-1"}}"#;
        let bare = PhoneHolder { session: "s-1".into(), seat: None, name: None, pid: None };
        let read = serde_json::from_str::<Request>(short).unwrap();
        assert_eq!(read, Request::PhoneAcquire { device: "ZY22".into(), holder: bare, seconds: None });

        let since: DateTime<Utc> = "2026-12-30T09:00:00Z".parse().unwrap();
        let lease = PhoneLease { device: "emulator-5554".into(), holder, id: 3, since, until: since + chrono::Duration::seconds(120) };
        let replies = [Response::PhoneLease { lease: lease.clone(), yours: false }, Response::PhoneLeases { leases: vec![lease] }];
        for (reply, kind) in replies.into_iter().zip(["phone_lease", "phone_leases"]) {
            let line = serde_json::to_string(&reply).unwrap();
            assert!(line.starts_with(&format!(r#"{{"kind":"{kind}""#)), "{line}");
            assert_eq!(serde_json::from_str::<Response>(&line).unwrap(), reply);
        }
        assert_eq!(serde_json::from_str::<Response>(r#"{"kind":"phone_leases"}"#).unwrap(), Response::PhoneLeases { leases: vec![] });
    }

    #[test]
    fn a_focus_travels_and_a_short_line_of_it_reads() {
        let line = r#"{"op":"set_focus","focus":{"project":"hearth","until":"2026-12-23T20:45:00Z"}}"#;
        let Request::SetFocus { focus } = serde_json::from_str(line).unwrap() else { panic!() };
        assert_eq!((focus.project.as_str(), focus.only, focus.folder.as_deref()), ("hearth", false, None));
        assert_eq!(serde_json::from_str::<Request>(r#"{"op":"focus"}"#).unwrap(), Request::Focus);
        assert_eq!(serde_json::from_str::<Request>(r#"{"op":"end_focus"}"#).unwrap(), Request::EndFocus);
        let reply = Response::Focus { focus: Some(focus) };
        let text = serde_json::to_string(&reply).unwrap();
        assert!(text.starts_with(r#"{"kind":"focus","focus":{"#), "{text}");
        assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), reply);
        assert_eq!(serde_json::from_str::<Response>(r#"{"kind":"focus"}"#).unwrap(), Response::Focus { focus: None });
    }

    #[test]
    fn an_old_hearth_runs_request_line_reads_with_the_default_order() {
        // The line an older `hearth run --build-lock` sent, before SlotAsk had an order.
        let line = r#"{"token":"t","request":{"op":"request_slot","ask":{"holder":"hearth-cosmin-19","provider":"anthropic","repo":"hearth","command":"cargo test --workspace","kind":"test","weight":{"cores":2,"ram_mb":4096,"disk":"heavy","exclusive":false},"pid":4242,"expected_secs":900}}}"#;
        let env: Envelope = serde_json::from_str(line).unwrap();
        let Request::RequestSlot { ask } = env.request else { panic!("{:?}", env.request) };
        assert_eq!((ask.holder.as_str(), ask.pid, ask.expected_secs), ("hearth-cosmin-19", 4242, Some(900)));
        assert_eq!(ask.weight.map(|w| (w.cores, w.ram_mb)), Some((2, 4096)));
        assert_eq!(ask.order(), Order::default(), "an old client is never strict");
        assert!(ask.client_token.is_none());
    }
}
