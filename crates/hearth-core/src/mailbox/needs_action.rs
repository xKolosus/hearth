//! What a message asks of its receiver beyond an answer. A woken turn answers only, unless a message is flagged as
//! needing work: then it runs in the session's own permission mode (Cosmin, 14 Dec), never always-proceed.

use serde::{Deserialize, Serialize};

/// Ordered by how much it asks: a batch of messages needs what its most demanding message needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NeedsAction {
    /// An answer is enough.
    #[default]
    None,
    /// The receiver should change files.
    Write,
    /// The receiver should build or test (through Anvil, `hearth run`).
    Build,
}

impl NeedsAction {
    pub const ALL: [NeedsAction; 3] = [NeedsAction::None, NeedsAction::Write, NeedsAction::Build];

    /// The flag's text in hearth.db, and on the wire (MCP, the CLI).
    pub fn db_text(self) -> &'static str {
        match self {
            NeedsAction::None => "none",
            NeedsAction::Write => "write",
            NeedsAction::Build => "build",
        }
    }

    /// The inverse of [`NeedsAction::db_text`], ignoring case and spaces; `None` for anything else.
    pub fn from_db_text(s: &str) -> Option<NeedsAction> {
        let s = s.trim().to_ascii_lowercase();
        NeedsAction::ALL.into_iter().find(|n| n.db_text() == s)
    }

    /// The digest's tag: "[write]", "[build]", or nothing for a plain message.
    pub fn tag(self) -> &'static str {
        match self {
            NeedsAction::None => "",
            NeedsAction::Write => "[write]",
            NeedsAction::Build => "[build]",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_round_trips_through_its_db_text() {
        for n in NeedsAction::ALL {
            assert_eq!(NeedsAction::from_db_text(n.db_text()), Some(n));
        }
        assert_eq!(NeedsAction::from_db_text(" Build "), Some(NeedsAction::Build));
        assert_eq!(NeedsAction::from_db_text("deploy"), None);
        assert_eq!(NeedsAction::default(), NeedsAction::None);
    }

    #[test]
    fn a_batch_needs_what_its_most_demanding_message_needs() {
        let batch = [NeedsAction::None, NeedsAction::Build, NeedsAction::Write];
        assert_eq!(batch.into_iter().max(), Some(NeedsAction::Build));
        assert_eq!(NeedsAction::None.tag(), "");
        assert_eq!(NeedsAction::Write.tag(), "[write]");
    }

    #[test]
    fn the_wire_form_is_the_db_text() {
        assert_eq!(serde_json::to_string(&NeedsAction::Write).unwrap(), r#""write""#);
        assert_eq!(serde_json::from_str::<NeedsAction>(r#""none""#).unwrap(), NeedsAction::None);
    }
}
