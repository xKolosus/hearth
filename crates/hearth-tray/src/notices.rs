//! Which changes deserve a notice: a session that starts needing Cosmin, and a run that finishes or fails. Pure.
//! The first observation only sets the baseline, so states that were already there at start-up say nothing, and
//! each session's change is told once.

use crate::tray_state::{needs_you_phrase, Activity, Ask, LastSpeaker, SessionView};
use chrono::{DateTime, NaiveTime, Utc};
use hearth_core::NoticeConfig;
use std::collections::HashMap;

/// Lines listed in one notice that tells of several changes.
const MAX_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeKind {
    NeedsYou,
    RunFailed,
    RunFinished,
}

impl NoticeKind {
    /// Order in a combined notice: what waits on Cosmin first.
    fn rank(self) -> u8 {
        match self {
            NoticeKind::NeedsYou => 0,
            NoticeKind::RunFailed => 1,
            NoticeKind::RunFinished => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub repo: String,
    pub label: String,
    pub title: String,
    pub ask: Option<Ask>,
}

impl Notice {
    fn of(kind: NoticeKind, s: &SessionView) -> Notice {
        let ask = match s.activity {
            Activity::NeedsYou(ask) => Some(ask),
            _ => None,
        };
        Notice { kind, repo: s.repo.clone(), label: s.label(true), title: s.title.clone(), ask }
    }

    fn balloon(&self) -> Balloon {
        match self.kind {
            NoticeKind::NeedsYou => Balloon {
                title: format!("{} needs you", self.repo),
                body: format!("{} {}", self.title, self.ask.unwrap_or(Ask::Permission).phrase()),
            },
            NoticeKind::RunFinished => {
                Balloon { title: format!("{}: run finished", self.repo), body: self.title.clone() }
            }
            NoticeKind::RunFailed => Balloon { title: format!("{}: run failed", self.repo), body: self.title.clone() },
        }
    }
}

/// What the notification area shows: Windows keeps the title to 63 characters and the body to 255.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Balloon {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Default)]
pub struct NoticeTracker {
    /// Each session's activity at the last observation; `None` before the first.
    last: Option<HashMap<String, Activity>>,
    /// The last notice told per session, with the session's update time then.
    told: HashMap<String, (NoticeKind, Option<DateTime<Utc>>)>,
}

impl NoticeTracker {
    /// The notices this observation brings, compared with the one before.
    pub fn observe(&mut self, sessions: &[SessionView]) -> Vec<Notice> {
        let current: HashMap<String, Activity> = sessions.iter().map(|s| (s.id.clone(), s.activity)).collect();
        let Some(before) = self.last.replace(current) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for s in sessions {
            let Some(kind) = change(before.get(&s.id).copied(), s) else { continue };
            // A status that flickers back and forth without the transcript moving is still the same change.
            let stamp = (kind, s.updated_at);
            if self.told.get(&s.id) == Some(&stamp) {
                continue;
            }
            self.told.insert(s.id.clone(), stamp);
            out.push(Notice::of(kind, s));
        }
        if let Some(current) = &self.last {
            self.told.retain(|id, _| current.contains_key(id));
        }
        out
    }
}

fn change(before: Option<Activity>, now: &SessionView) -> Option<NoticeKind> {
    match (before, now.activity) {
        (Some(Activity::NeedsYou(_)), Activity::NeedsYou(_)) => None,
        // Also a session first seen already waiting: it appeared after the baseline.
        (_, Activity::NeedsYou(_)) => Some(NoticeKind::NeedsYou),
        // Gone quiet right after a tool call is a long tool still running (a build), not a finished run.
        (Some(Activity::Working), Activity::Idle) if now.last_speaker == LastSpeaker::Assistant => {
            Some(NoticeKind::RunFinished)
        }
        // A live process gone from busy to idle has finished its turn, whoever spoke last.
        (Some(Activity::Working), Activity::Open) => Some(NoticeKind::RunFinished),
        (Some(Activity::Working), Activity::Failed) => Some(NoticeKind::RunFailed),
        _ => None,
    }
}

/// The ones the settings ask for; none in the quiet hours. Nothing is told later: the icon still shows who waits.
pub fn wanted(mut told: Vec<Notice>, set: &NoticeConfig, time: NaiveTime) -> Vec<Notice> {
    let quiet = set.is_quiet(time);
    told.retain(|n| {
        !quiet
            && match n.kind {
                NoticeKind::NeedsYou => set.needs_you,
                NoticeKind::RunFailed => set.failed,
                NoticeKind::RunFinished => set.finished,
            }
    });
    told
}

/// One notice for everything one observation brought: Windows shows one balloon at a time, and a new one replaces
/// the last, so several changes are told together.
pub fn balloon(notices: &[Notice]) -> Option<Balloon> {
    match notices {
        [] => None,
        [one] => Some(one.balloon()),
        many => {
            let mut sorted: Vec<&Notice> = many.iter().collect();
            sorted.sort_by_key(|n| n.kind.rank());
            let mut lines: Vec<String> = sorted.iter().take(MAX_LINES).map(|n| line(n)).collect();
            if many.len() > MAX_LINES {
                lines.push(format!("and {} more", many.len() - MAX_LINES));
            }
            Some(Balloon { title: format!("Hearth: {}", summary(many)), body: lines.join("\n") })
        }
    }
}

fn line(n: &Notice) -> String {
    match n.kind {
        NoticeKind::NeedsYou => format!("{} ({})", n.label, n.ask.unwrap_or(Ask::Permission).word()),
        NoticeKind::RunFailed => format!("{} failed", n.label),
        NoticeKind::RunFinished => format!("{} finished", n.label),
    }
}

/// "2 need you, 1 failed, 3 finished".
fn summary(notices: &[Notice]) -> String {
    let count = |kind| notices.iter().filter(|n| n.kind == kind).count();
    let mut parts = Vec::new();
    match count(NoticeKind::NeedsYou) {
        0 => {}
        n => parts.push(needs_you_phrase(n)),
    }
    match count(NoticeKind::RunFailed) {
        0 => {}
        n => parts.push(format!("{n} failed")),
    }
    match count(NoticeKind::RunFinished) {
        0 => {}
        n => parts.push(format!("{n} finished")),
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_state::tests::view;
    use chrono::Duration;

    fn at(mut v: SessionView, secs: i64) -> SessionView {
        v.updated_at = Some(DateTime::<Utc>::from_timestamp(1_800_000_000 + secs, 0).unwrap());
        v
    }

    /// Each notice's kind and the session it is about (`view` titles a session "title of <id>").
    fn kinds(n: &[Notice]) -> Vec<(NoticeKind, &str)> {
        n.iter().map(|n| (n.kind, n.title.trim_start_matches("title of "))).collect()
    }

    #[test]
    fn nothing_is_told_at_start_up() {
        let mut t = NoticeTracker::default();
        let first = vec![at(view("n", Activity::NeedsYou(Ask::Question)), 0), at(view("w", Activity::Working), 0)];
        assert!(t.observe(&first).is_empty());
        assert!(t.observe(&first).is_empty(), "nothing changed");
    }

    #[test]
    fn a_session_starting_to_need_you_and_a_finished_run_are_told() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("a", Activity::Working), 0), at(view("b", Activity::Working), 0)]);
        let next = [at(view("a", Activity::NeedsYou(Ask::Permission)), 5), at(view("b", Activity::Idle), 5)];
        assert_eq!(kinds(&t.observe(&next)), vec![(NoticeKind::NeedsYou, "a"), (NoticeKind::RunFinished, "b")]);
    }

    #[test]
    fn a_new_session_already_waiting_is_told_but_a_new_idle_one_is_not() {
        let mut t = NoticeTracker::default();
        t.observe(&[]);
        let next = [at(view("n", Activity::NeedsYou(Ask::Question)), 1), at(view("i", Activity::Idle), 1)];
        assert_eq!(kinds(&t.observe(&next)), vec![(NoticeKind::NeedsYou, "n")]);
    }

    #[test]
    fn going_quiet_after_a_tool_call_is_not_a_finished_run() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("b", Activity::Working), 0)]);
        let mut quiet = at(view("b", Activity::Idle), 1);
        quiet.last_speaker = LastSpeaker::Tool;
        assert!(t.observe(&[quiet]).is_empty());
    }

    #[test]
    fn only_the_notices_asked_for_are_told_and_none_in_the_quiet_hours() {
        let mut t = NoticeTracker::default();
        t.observe(&["n", "f", "d"].map(|id| at(view(id, Activity::Working), 0)));
        let next = [("n", Activity::NeedsYou(Ask::Question)), ("f", Activity::Failed), ("d", Activity::Idle)];
        let told = t.observe(&next.map(|(id, a)| at(view(id, a), 5)));
        let clock = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
        let ids = |set: &NoticeConfig, h| kinds(&wanted(told.clone(), set, clock(h))).iter().map(|(_, id)| id.to_string()).collect::<Vec<_>>();
        let all = NoticeConfig::default();
        assert_eq!(ids(&all, 3), ["n", "f", "d"], "as it always was");
        assert_eq!(ids(&NoticeConfig { finished: false, ..all.clone() }, 3), ["n", "f"]);
        assert_eq!(ids(&NoticeConfig { needs_you: false, failed: false, ..all.clone() }, 3), ["d"]);
        let night = NoticeConfig { quiet: true, ..all };
        assert!(ids(&night, 3).is_empty());
        assert_eq!(ids(&night, 12), ["n", "f", "d"]);
    }

    #[test]
    fn a_live_process_going_idle_is_a_finished_run_even_after_a_tool() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("b", Activity::Working), 0)]);
        let mut open = at(view("b", Activity::Open), 1);
        open.last_speaker = LastSpeaker::Tool;
        assert_eq!(kinds(&t.observe(&[open])), vec![(NoticeKind::RunFinished, "b")]);
    }

    #[test]
    fn a_failed_run_is_told_and_an_answered_question_is_not() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("f", Activity::Working), 0), at(view("q", Activity::NeedsYou(Ask::Question)), 0)]);
        let next = [at(view("f", Activity::Failed), 2), at(view("q", Activity::Idle), 2)];
        assert_eq!(kinds(&t.observe(&next)), vec![(NoticeKind::RunFailed, "f")]);
    }

    #[test]
    fn the_same_change_is_told_once_even_if_the_status_flickers() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("b", Activity::Working), 0)]);
        assert_eq!(t.observe(&[at(view("b", Activity::Idle), 10)]).len(), 1);
        // Back to working and idle again with the transcript unchanged: the same finish.
        t.observe(&[at(view("b", Activity::Working), 10)]);
        assert!(t.observe(&[at(view("b", Activity::Idle), 10)]).is_empty());
        // A later turn that finishes is a new change.
        t.observe(&[at(view("b", Activity::Working), 20)]);
        assert_eq!(t.observe(&[at(view("b", Activity::Idle), 30)]).len(), 1);
    }

    #[test]
    fn one_notice_reads_as_a_sentence() {
        let mut t = NoticeTracker::default();
        t.observe(&[at(view("a", Activity::Idle), 0)]);
        let n = t.observe(&[at(view("a", Activity::NeedsYou(Ask::Question)), 1)]);
        assert_eq!(
            balloon(&n),
            Some(Balloon { title: "hearth needs you".into(), body: "title of a asks a question".into() })
        );
        assert_eq!(balloon(&[]), None);
    }

    #[test]
    fn several_notices_are_told_together_waiting_first() {
        let now = Utc::now();
        let mut notices: Vec<Notice> =
            (0..5).map(|i| Notice::of(NoticeKind::RunFinished, &view(&format!("f{i}"), Activity::Idle))).collect();
        let mut waiting = view("n", Activity::NeedsYou(Ask::Permission));
        waiting.updated_at = Some(now - Duration::seconds(1));
        notices.push(Notice::of(NoticeKind::NeedsYou, &waiting));
        let b = balloon(&notices).unwrap();
        assert_eq!(b.title, "Hearth: 1 needs you, 5 finished");
        let lines: Vec<&str> = b.body.lines().collect();
        assert_eq!(lines[0], "[AGY] hearth · title of n (permission)");
        assert_eq!(lines.len(), MAX_LINES + 1);
        assert_eq!(lines[MAX_LINES], "and 2 more");
    }
}
