//! What the sessions with a waiting job are told in the agents' own chat when a project goes first, and when that ends:
//! one message for each session, whatever number of jobs it has waiting. Pure: the service sends them.

use crate::anvil::{Focus, Scheduler, Slot};
use crate::mailbox::{NeedsAction, NewMessage};

/// Who the messages say they are from.
pub(super) const SENDER: &str = "anvil";
/// Jobs named in one message; the rest are counted.
const MOST_NAMED: usize = 5;
/// The longest a job's name is shown.
const LABEL_CHARS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moment {
    Set,
    Ended,
}

/// "slot 12 (Tests for the search page) and slot 14 (cargo build)".
fn named(jobs: &[&Slot]) -> String {
    let mut names: Vec<String> = jobs
        .iter()
        .take(MOST_NAMED)
        .map(|s| {
            let label: String = s.label().chars().take(LABEL_CHARS).collect();
            format!("slot {} ({})", s.id, label.trim_end())
        })
        .collect();
    if jobs.len() > MOST_NAMED {
        names.push(format!("{} more", jobs.len() - MOST_NAMED));
    }
    let last = names.pop().unwrap_or_default();
    if names.is_empty() {
        last
    } else {
        format!("{} and {last}", names.join(", "))
    }
}

fn verb(jobs: &[&Slot], one: &'static str, many: &'static str) -> &'static str {
    if jobs.len() == 1 { one } else { many }
}

/// The messages for `moment`, in the order the sessions joined the queue. A job whose session is not known has nobody to
/// tell. On `Set` the scheduler already has the focus; on `Ended` it no longer has.
pub(super) fn notes(moment: Moment, focus: &Focus, ends_at: &str, sched: &Scheduler) -> Vec<NewMessage> {
    let mut sessions: Vec<(&str, Vec<&Slot>)> = Vec::new();
    for slot in sched.queued() {
        let Some(session) = slot.session.as_deref() else { continue };
        match sessions.iter_mut().find(|(s, _)| *s == session) {
            Some((_, jobs)) => jobs.push(slot),
            None => sessions.push((session, vec![slot])),
        }
    }
    sessions
        .into_iter()
        .map(|(session, jobs)| NewMessage {
            from_provider: None,
            from_session_id: Some(SENDER.to_string()),
            to_provider: jobs.iter().find_map(|s| s.provider),
            to_session_id: session.to_string(),
            repo: Some(focus.project.clone()),
            body: match moment {
                Moment::Set => set_body(focus, ends_at, &jobs, sched),
                Moment::Ended => ended_body(focus, &jobs),
            },
            needs_action: NeedsAction::None,
        })
        .collect()
}

fn set_body(focus: &Focus, ends_at: &str, jobs: &[&Slot], sched: &Scheduler) -> String {
    let (ours, others): (Vec<&Slot>, Vec<&Slot>) = jobs.iter().copied().partition(|s| sched.in_focus(s.id));
    let project = focus.title();
    let mut lines = vec![format!("In the build queue, {}.", focus.line(ends_at))];
    if !ours.is_empty() {
        lines.push(format!("Yours for {project}: {} {} ahead of the others.", named(&ours), verb(&ours, "goes", "go")));
    }
    if !others.is_empty() {
        let (waits, keeps) = (verb(&others, "waits", "wait"), verb(&others, "keeps its place", "keep their places"));
        let room = if focus.only { "" } else { ", less where there is room to spare" };
        lines.push(format!("Yours: {} {waits} until then{room}, and {keeps} in line.", named(&others)));
    }
    lines.push("Nothing that runs is stopped. There is nothing to do.".to_string());
    if let Some(why) = &focus.why {
        lines.push(format!("Why: {why}"));
    }
    lines.join("\n")
}

fn ended_body(focus: &Focus, jobs: &[&Slot]) -> String {
    format!(
        "In the build queue, {} no longer goes first: the jobs that waited longest start next.\nYours in line: {}. There is \
         nothing to do.",
        focus.title(),
        named(jobs)
    )
}
