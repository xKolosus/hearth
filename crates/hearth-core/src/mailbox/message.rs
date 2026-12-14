//! A message between sessions: what a sender writes ([`NewMessage`]) and what the store hands back
//! ([`AgentMessage`]).

use super::access::SenderCheck;
use super::needs_action::NeedsAction;
use crate::model::Provider;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Longest body accepted: a mailbox is for notes and pointers, not file contents.
pub const MAX_BODY_CHARS: usize = 8_000;

/// A message to send. `to_session_id` is the receiving session's full id (Claude Code or Antigravity). Its reply
/// depth is not the sender's to choose: the store sets it (see `HearthDb::send_agent_message`). Nor, through serve,
/// is its sender: serve replaces `from_session_id` with the registered session (see `mailbox::access`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessage {
    pub from_provider: Option<Provider>,
    pub from_session_id: Option<String>,
    pub to_provider: Option<Provider>,
    pub to_session_id: String,
    pub repo: Option<String>,
    pub body: String,
    /// Older clients send no flag: a plain message.
    #[serde(default)]
    pub needs_action: NeedsAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMessage {
    pub id: i64,
    pub from_provider: Option<Provider>,
    pub from_session_id: Option<String>,
    pub to_provider: Option<Provider>,
    pub to_session_id: String,
    pub repo: Option<String>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub needs_action: NeedsAction,
    /// 0 for a message a person or a working session wrote; parent + 1 for one sent during a woken turn.
    #[serde(default)]
    pub depth: u32,
    /// Whether serve checked the sender (a registered session's key) or took it as stated (a shell).
    #[serde(default)]
    pub sender: SenderCheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    NoRecipient,
    EmptyBody,
    BodyTooLong(usize),
    /// A registered session tried to send as another one.
    SenderMismatch { registered: String, stated: String },
    /// The recipient has as many unread messages as it may hold.
    InboxFull { to: String, unread: u32 },
    /// Unread mail across every inbox is at its size cap.
    MailboxFull,
    Store(String),
}

impl std::fmt::Display for MailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MailError::NoRecipient => f.write_str("a message needs the receiving session's id"),
            MailError::EmptyBody => f.write_str("a message needs a body"),
            MailError::BodyTooLong(n) => write!(f, "message is {n} characters; the limit is {MAX_BODY_CHARS}"),
            MailError::SenderMismatch { registered, stated } => write!(
                f,
                "this agent is registered as session {registered}; it cannot send as {stated}"
            ),
            MailError::InboxFull { to, unread } => {
                write!(f, "{to} already has {unread} unread messages; wait until it has read some")
            }
            MailError::MailboxFull => f.write_str("the mailbox's unread mail is at its size cap; wait until some is read"),
            MailError::Store(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for MailError {}

impl NewMessage {
    /// Trims the ids and body and checks the message can be delivered.
    pub fn validated(mut self) -> Result<Self, MailError> {
        self.to_session_id = self.to_session_id.trim().to_string();
        self.body = self.body.trim().to_string();
        if self.to_session_id.is_empty() {
            return Err(MailError::NoRecipient);
        }
        if self.body.is_empty() {
            return Err(MailError::EmptyBody);
        }
        let n = self.body.chars().count();
        if n > MAX_BODY_CHARS {
            return Err(MailError::BodyTooLong(n));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_client_without_the_flag_sends_a_plain_message() {
        let json = r#"{"from_provider":null,"from_session_id":"c-1","to_provider":null,"to_session_id":"n-1",
                       "repo":null,"body":"hi"}"#;
        let m: NewMessage = serde_json::from_str(json).unwrap();
        assert_eq!(m.needs_action, NeedsAction::None);
    }
}
