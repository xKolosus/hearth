//! What clients (the CLI, hearth-mcp, the tray) and `hearth serve` say to each other: one JSON object per line over
//! loopback, each request carrying the per-user token.

use crate::anvil::{BudgetSummary, JobKind, Slot, SlotId, SlotState, Usage, Weight};
use crate::mailbox::{AgentMessage, NewMessage};
use crate::model::Provider;
use super::scan::Published;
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Answers `ok`: lets a client check that the endpoint is really serve and the token is right.
    Ping,
    RequestSlot { ask: SlotAsk },
    Heartbeat { id: SlotId },
    /// `usage` only for a run that succeeded: it is what Anvil learns the command's weight from.
    Release { id: SlotId, usage: Option<Usage> },
    /// The holder stopped the job at its time cap; nothing is learned from it.
    TimedOut { id: SlotId },
    Status,
    Send { message: NewMessage },
    Inbox { session: String, all: bool, mark_read: bool },
    /// What `session` sent, newest first, with read times.
    Outbox { session: String, limit: u32 },
    /// Answers once serve's shared scan is past generation `after`, or after `wait_secs` (at most 25): front ends
    /// then read the stored snapshot from hearth.db instead of walking the transcript folders themselves.
    Snapshot { after: u64, wait_secs: u32 },
    Shutdown,
}

/// A slot and, while queued, its place in line (1 = next).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotView {
    pub slot: Slot,
    pub position: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusView {
    pub summary: BudgetSummary,
    /// Live slots oldest first, then recent finished ones newest first.
    pub slots: Vec<SlotView>,
    pub unread: Vec<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Slot { view: SlotView },
    Released { id: SlotId, state: SlotState },
    Status { status: StatusView },
    Sent { id: i64 },
    Inbox { messages: Vec<AgentMessage> },
    Snapshot { published: Published },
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
}
