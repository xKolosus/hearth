//! The agent mailbox (hearth.db v2, v3): live sessions leave each other messages here instead of resuming each
//! other's transcripts (`--resume` into a live session forks it). `hearth serve` writes; readers mark what they have
//! read. Since v3, mail also reaches agents by itself: a digest at the end of a live turn (the hook) or a woken turn
//! for an idle session (serve's waker), inside the delivery policy's guards.
//!
//! - `message`, `needs_action`: what a message is.
//! - `access`, `sender_registry`: who is asking, and the sender serve records (pure).
//! - `caps`: how much unread mail is held before more is refused (pure).
//! - `store`, `auto_turns`: hearth.db.
//! - `delivery_log`: what became of each message (hearth.db v8): routes, reads, answers, holds.
//! - `put_away`: mail that waited for days in a closed session.
//! - `delivery_policy`, `quota_view`, `session_owner`: when mail may wake a session (pure).
//! - `receiver`: what a message's receiver is doing, in a line for its sender.
//! - `session_probe`: the processes and transcripts the owner rule reads.
//! - `frame`, `digest`, `wake_prompt`: what an agent is handed, always marked as information, not instruction (pure).
//! - `tool_look`: when the hook behind every tool call looks for mail.
//! - `address_book`: short names for live sessions (pure).

mod access;
mod address_book;
mod auto_turns;
mod caps;
mod delivery_log;
mod delivery_policy;
mod digest;
mod frame;
mod message;
mod needs_action;
mod put_away;
mod quota_view;
mod receiver;
mod sender_registry;
mod session_owner;
mod session_probe;
mod store;
pub use store::REPLY_WINDOW_SECS;
mod threads;
mod tool_look;
mod wake_prompt;

pub use access::{is_person, may_mark_read, sender_for, shell_sender, Caller, SenderCheck, PERSON};
pub use address_book::{address_book, is_session_id, receiver, resolve, unknown_name, AgentEntry};
pub use auto_turns::{AutoTurn, NewAutoTurn, TurnOutcome, OPEN_TURN_SECS};
pub use delivery_log::{
    format_record, held_label, parse_since, DeliveryFilter, DeliveryRecord, DeliveryRoute, DeliveryState, HeldNote,
    HELD_NO_SESSION, HELD_SUBAGENT, HELD_WAKE_FAILED, NOTED_FORKED,
};
pub use delivery_policy::{
    decide, AutoSwitch, Decision, DeliveryInputs, DeliveryLimits, HoldReason, QuotaView, TurnMode,
};
pub use caps::{UnreadLoad, MAX_UNREAD_CHARS, MAX_UNREAD_PER_RECIPIENT};
pub use digest::{build_digest, subject, Digest, DIGEST_CAP, SUBJECT_CHARS};
pub use frame::{framed, framed_batch, NOTICE, PERSON_NOTICE, SHORT_NOTICE};
pub use message::{AgentMessage, MailError, NewMessage, MAX_BODY_CHARS};
pub use needs_action::NeedsAction;
pub use put_away::{HELD_PUT_AWAY, PUT_AWAY_LABEL};
pub use quota_view::quota_view;
pub use receiver::{receiver_line, RECEIVER_CLOSED};
pub use sender_registry::{RegisterError, SenderRegistry, SessionKey};
pub use session_owner::{
    command_args, file_holders, ownership, program_name, OpenBecause, Ownership, RunningProcess, SessionProbe, FRESH_TRANSCRIPT_SECS,
};
pub use session_probe::{KeptLines, OncePerPass, SystemSessionProbe};
pub use threads::{ChatKey, ChatMark, ChatThread};
pub use tool_look::{tool_look_due, TOOL_LOOK_EVERY};
pub use wake_prompt::wake_prompt;

use rusqlite::Connection;

pub(crate) use delivery_log::migrate_v8;
pub(crate) use store::migrate_v2;

/// v3, additive: the messages' depth and flag, and the auto_turns table. Every statement can run again.
pub(crate) fn migrate_v3(conn: &Connection) -> Result<(), String> {
    store::migrate_v3_columns(conn)?;
    auto_turns::migrate_v3(conn)
}
