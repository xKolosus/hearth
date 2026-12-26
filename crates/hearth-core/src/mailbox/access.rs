//! Who is asking the mailbox, and what that lets them do. Serve, not the sender, decides who a message is from:
//! an agent's MCP server registers its session once and shows that session's key afterwards; a request with no key
//! comes from a token holder's shell (the person's own `hearth msg`, `hearth inbox`, the inbox hook). Pure.

use super::message::MailError;
use serde::{Deserialize, Serialize};

/// Who a message says it is from when nobody says: the person at this computer, by their account's name.
pub fn shell_sender() -> String {
    let name = ["USERNAME", "USER"].iter().find_map(|k| std::env::var(k).ok()).unwrap_or_default();
    let name = name.trim().to_lowercase();
    if name.is_empty() { "me".to_string() } else { name }
}

/// What an agent writes to when it answers the person in Hearth's window.
pub const PERSON: &str = "person";
/// `sender_checked` of a message the person wrote in Hearth's window. Only [`crate::db::HearthDb::send_person_message`]
/// stores it: no request to serve can ask for it. Older builds read it as "not checked".
pub(super) const WRITTEN_BY_PERSON: i64 = 2;

/// Whether `id` stands for the person: the name agents use, or the empty id it is stored as.
pub fn is_person(id: &str) -> bool {
    let id = id.trim();
    id.is_empty() || id.eq_ignore_ascii_case(PERSON)
}

/// A sender as a reader sees it. An id is one word: nothing in it can start a line or read as the person.
pub(super) fn shown_sender(id: Option<&str>) -> String {
    let id = id.unwrap_or("someone");
    if crate::runner::validate_session_id(id).is_ok() || id == shell_sender() {
        return id.to_string();
    }
    let clean: String = id.chars().take(60).map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    format!("{clean} (no session id)")
}

/// The caller behind a mailbox request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// A token holder without a session key: Cosmin's CLI or a hook it runs.
    Shell,
    /// An agent's MCP server that showed the key of the session it registered.
    Session(String),
}

/// Whether serve checked a message's sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SenderCheck {
    /// Sent from a shell (or stored before senders were checked): the sender is as stated.
    #[default]
    Unchecked,
    /// Sent with a registered session's key: serve wrote the sender itself.
    Checked,
}

impl SenderCheck {
    pub fn db_value(self) -> i64 {
        match self {
            SenderCheck::Unchecked => 0,
            SenderCheck::Checked => 1,
        }
    }

    pub fn from_db_value(v: i64) -> SenderCheck {
        if v == 1 {
            SenderCheck::Checked
        } else {
            SenderCheck::Unchecked
        }
    }

    /// How a reader is told.
    pub fn label(self) -> &'static str {
        match self {
            SenderCheck::Checked => "sender checked by Hearth",
            SenderCheck::Unchecked => "sender as stated from a shell, not checked",
        }
    }
}

/// The sender serve stores for a message whose writer stated `stated_from`. A session may only send as itself;
/// a shell sends as the session it names, or under the account's name, never as the person: an agent has a shell too.
pub fn sender_for(caller: &Caller, stated_from: Option<&str>) -> Result<(String, SenderCheck), MailError> {
    let stated = stated_from.map(str::trim).filter(|s| !is_person(s));
    // A name with a line break, or one that reads "the person", would say something else to who reads it.
    if stated.is_some_and(|s| crate::runner::validate_session_id(s).is_err() && s != shell_sender()) {
        return Err(MailError::BadSender);
    }
    match caller {
        Caller::Shell => Ok((stated.map_or_else(shell_sender, str::to_string), SenderCheck::Unchecked)),
        Caller::Session(me) => match stated {
            Some(other) if other != me => {
                Err(MailError::SenderMismatch { registered: me.clone(), stated: other.to_string() })
            }
            _ => Ok((me.clone(), SenderCheck::Checked)),
        },
    }
}

/// Whether `caller` may mark `owner`'s mail read. Another session's inbox is peek-only, so no agent can swallow
/// mail meant for someone else. What is for the person counts as read only when Hearth's window shows it.
pub fn may_mark_read(caller: &Caller, owner: &str) -> bool {
    match caller {
        Caller::Shell => !is_person(owner),
        Caller::Session(me) => me == owner.trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_sends_only_as_itself_and_a_spoofed_sender_is_refused() {
        let me = Caller::Session("claude-1".into());
        assert_eq!(sender_for(&me, None), Ok(("claude-1".to_string(), SenderCheck::Checked)));
        assert_eq!(sender_for(&me, Some("claude-1")), Ok(("claude-1".to_string(), SenderCheck::Checked)));
        assert_eq!(
            sender_for(&me, Some("neon-1")),
            Err(MailError::SenderMismatch { registered: "claude-1".into(), stated: "neon-1".into() })
        );
    }

    #[test]
    fn a_shell_sends_as_the_session_it_names_or_as_cosmin_unchecked() {
        assert_eq!(sender_for(&Caller::Shell, Some(" neon-1 ")), Ok(("neon-1".to_string(), SenderCheck::Unchecked)));
        assert_eq!(sender_for(&Caller::Shell, None), Ok((shell_sender(), SenderCheck::Unchecked)));
        assert_eq!(sender_for(&Caller::Shell, Some("  ")), Ok((shell_sender(), SenderCheck::Unchecked)));
        for name in ["person", " Person "] {
            assert_eq!(sender_for(&Caller::Shell, Some(name)), Ok((shell_sender(), SenderCheck::Unchecked)), "not the person");
            assert!(sender_for(&Caller::Session("claude-1".into()), Some(name)).is_ok_and(|s| s.0 == "claude-1"));
        }
    }

    #[test]
    fn another_sessions_inbox_is_peek_only() {
        let me = Caller::Session("claude-1".into());
        assert!(may_mark_read(&me, "claude-1"));
        assert!(!may_mark_read(&me, "neon-1"));
        assert!(may_mark_read(&Caller::Shell, "neon-1"), "Cosmin's own shell reads any inbox");
        assert!(!may_mark_read(&Caller::Shell, "") && !may_mark_read(&Caller::Shell, "person"), "only the window does");
    }

    #[test]
    fn the_check_round_trips_through_its_db_value() {
        for c in [SenderCheck::Checked, SenderCheck::Unchecked] {
            assert_eq!(SenderCheck::from_db_value(c.db_value()), c);
        }
        assert_eq!(SenderCheck::from_db_value(7), SenderCheck::Unchecked, "unknown reads as unchecked");
    }
}
