//! How much unread mail the mailbox holds before it refuses more. Unread messages are never pruned, so without a
//! cap a looping agent grows hearth.db without limit. Pure: the store counts, this decides.

use super::message::MailError;

/// Most unread messages one session may have waiting.
pub const MAX_UNREAD_PER_RECIPIENT: u32 = 100;
/// Most characters of unread bodies across every inbox (about 2 MB of text).
pub const MAX_UNREAD_CHARS: u64 = 2_000_000;

/// The unread mail already waiting, as the store counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UnreadLoad {
    /// Unread messages for the message's recipient.
    pub for_recipient: u32,
    /// Characters of every unread body, all recipients.
    pub total_chars: u64,
}

/// Whether one more message of `body_chars` fits.
pub fn admit(load: UnreadLoad, to: &str, body_chars: usize) -> Result<(), MailError> {
    if load.for_recipient >= MAX_UNREAD_PER_RECIPIENT {
        return Err(MailError::InboxFull { to: to.to_string(), unread: load.for_recipient });
    }
    if load.total_chars + body_chars as u64 > MAX_UNREAD_CHARS {
        return Err(MailError::MailboxFull);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_inbox_or_a_full_mailbox_refuses_more() {
        assert_eq!(admit(UnreadLoad::default(), "neon-1", 10), Ok(()));
        let full = UnreadLoad { for_recipient: MAX_UNREAD_PER_RECIPIENT, total_chars: 0 };
        assert_eq!(admit(full, "neon-1", 10), Err(MailError::InboxFull { to: "neon-1".into(), unread: 100 }));
        let heavy = UnreadLoad { for_recipient: 1, total_chars: MAX_UNREAD_CHARS - 5 };
        assert_eq!(admit(heavy, "neon-1", 5), Ok(()), "exactly at the cap still fits");
        assert_eq!(admit(heavy, "neon-1", 6), Err(MailError::MailboxFull));
    }
}
