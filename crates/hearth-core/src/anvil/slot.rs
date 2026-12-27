//! One job's place on the machine: asked for, waiting, running, or over.

use super::weight::{JobKind, Weight};
use crate::model::Provider;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub type SlotId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotState {
    /// Waiting for room on the machine.
    Queued,
    /// Granted: holds its weight of the budget.
    Running,
    /// Released by its holder.
    Done,
    /// Reaped: its process died or its lease ran out without a heartbeat.
    Expired,
    /// Withdrawn before it ran.
    Cancelled,
    /// Stopped by its holder at its time cap (`hearth run --max-minutes`).
    TimedOut,
}

impl SlotState {
    pub const ALL: [SlotState; 6] = [
        SlotState::Queued,
        SlotState::Running,
        SlotState::Done,
        SlotState::Expired,
        SlotState::Cancelled,
        SlotState::TimedOut,
    ];

    /// The one text form, used by hearth.db and the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            SlotState::Queued => "queued",
            SlotState::Running => "running",
            SlotState::Done => "done",
            SlotState::Expired => "expired",
            SlotState::Cancelled => "cancelled",
            SlotState::TimedOut => "timed_out",
        }
    }

    pub fn parse(s: &str) -> Option<SlotState> {
        Self::ALL.into_iter().find(|st| st.as_str() == s)
    }

    /// Queued or running: the slot still matters to the scheduler.
    pub fn is_live(self) -> bool {
        matches!(self, SlotState::Queued | SlotState::Running)
    }
}

/// What a caller asks for. `pid` is the process whose death ends the slot (0: the lease alone ends it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotRequest {
    pub holder: String,
    pub provider: Option<Provider>,
    pub repo: String,
    pub command: String,
    pub kind: JobKind,
    pub weight: Weight,
    pub pid: u32,
    /// How long the job is expected to run, from learned weights or the caller; shown as "until".
    pub expected_secs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub id: SlotId,
    pub holder: String,
    pub provider: Option<Provider>,
    pub repo: String,
    pub command: String,
    pub kind: JobKind,
    pub weight: Weight,
    pub pid: u32,
    pub expected_secs: Option<u32>,
    pub state: SlotState,
    pub lease_expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// A long exclusive job, queued before the night window: it waits for the window while it is shut, and does not
    /// hold its place against others. Decided once, when the slot was queued; slots from before the rule read false.
    #[serde(default)]
    pub night_only: bool,
    /// Asked to skip the night window (`hearth run --now`), recorded so `hearth anvil` can show who did.
    #[serde(default)]
    pub night_skip: bool,
    /// Why the command of a slot that ended did not succeed: it could not start, or its exit code. Beside the state
    /// rather than a state of its own, so a Hearth from before it still reads the whole queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// The session that asked for it, when its agent says which: `holder` is only a name someone chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the job is for, in the words of whoever asked: "Tests for the search page".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The longest name a job keeps.
const NAME_CHARS: usize = 80;

/// A job's name as it is kept: one line, without the characters that would break it, cut to a length lists can show.
pub fn job_name(asked: &str) -> Option<String> {
    let line = asked.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let name: String = line.chars().take(NAME_CHARS).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

impl Slot {
    /// The state as people read it: a job whose command failed is "failed", not "done"; one reaped while still queued
    /// is "abandoned", not "expired".
    pub fn state_word(&self) -> &'static str {
        if self.failed.is_some() {
            "failed"
        } else if self.state == SlotState::Expired && self.started_at.is_none() {
            "abandoned"
        } else {
            self.state.as_str()
        }
    }

    /// What to call it in a list: its name, else its command.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.command)
    }

    /// When a running job is expected to finish, if its length is known.
    pub fn expected_end(&self) -> Option<DateTime<Utc>> {
        let secs = self.expected_secs?;
        Some(self.started_at? + chrono::Duration::seconds(i64::from(secs)))
    }

    /// Seconds spent so far waiting (queued) or running.
    pub fn age_secs(&self, now: DateTime<Utc>) -> i64 {
        let since = self.started_at.unwrap_or(self.created_at);
        (now - since).num_seconds().max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_round_trip_and_only_queued_and_running_are_live() {
        for st in SlotState::ALL {
            assert_eq!(SlotState::parse(st.as_str()), Some(st));
            assert_eq!(st.is_live(), matches!(st, SlotState::Queued | SlotState::Running));
        }
        assert_eq!(SlotState::parse("RUNNING"), None);
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(job_name("  Tests for\n the\tsearch \u{1b}page ").as_deref(), Some("Tests for the search page"));
        assert_eq!(job_name(" \n "), None);
        assert_eq!(job_name(&"é".repeat(200)).unwrap().chars().count(), 80);
    }
}
