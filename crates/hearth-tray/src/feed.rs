//! What `follow` hands the UI thread: either what serve's scan and Anvil say now, or that serve is not answering.

use crate::anvil_line::AnvilLine;
use crate::tray_state::{Activity, SessionView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub sessions: Vec<SessionView>,
    pub anvil: AnvilLine,
    pub unread_mail: u32,
    /// One line per provider with quota buckets in the stored snapshot ("CLAUDE quota: 5h 40% left (2h) · Wk 70% left").
    pub quota: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed {
    Live(Observation),
    /// No serve answers (or it is an older build without the shared scan); the next try is 30 s away.
    ServeDown,
}

/// Whether an agent or one of Anvil's jobs is working now. What only waits, for a person or for the night, is not.
pub fn at_work(feed: &Feed) -> bool {
    match feed {
        Feed::Live(obs) => obs.anvil.running > 0 || obs.sessions.iter().any(|s| s.activity == Activity::Working),
        Feed::ServeDown => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_state::tests::view;
    use crate::tray_state::Ask;

    #[test]
    fn only_work_going_on_counts_as_work() {
        let obs = |activity, running| {
            let anvil = AnvilLine { running, queued: 3, ..Default::default() };
            Feed::Live(Observation { sessions: vec![view("a", activity)], anvil, unread_mail: 0, quota: Vec::new() })
        };
        assert!(at_work(&obs(Activity::Working, 0)));
        assert!(at_work(&obs(Activity::Idle, 1)), "a job of Anvil's");
        for waits in [Activity::Idle, Activity::Open, Activity::Failed, Activity::NeedsYou(Ask::Question)] {
            assert!(!at_work(&obs(waits, 0)));
        }
        assert!(!at_work(&Feed::ServeDown));
    }
}
