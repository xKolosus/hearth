//! Table formatting and slot/weight printing helpers for Anvil and the agent mailbox.

use chrono::{DateTime, Local, Utc};
use hearth_core::anvil::{keep_limit, DiskLoad, Focus, SlotState, Weight};
use hearth_core::mailbox::{framed, PUT_AWAY_LABEL};
use hearth_core::serve::{HoldAge, SlotView, StatusView};
use hearth_core::{fmt_duration, AgentMessage};
use std::collections::HashSet;

/// `away`: the ids of those that were put away.
pub(super) fn format_outbox(messages: &[AgentMessage], away: &HashSet<i64>) -> String {
    if messages.is_empty() {
        return "Nothing sent yet. `hearth msg --to <session> --from <you> <text>` leaves a message.\n".into();
    }
    let mut out = format!("{:<6} {:<24} {:>6} {:>9}  {}\n", "ID", "TO", "SENT", "READ", "MESSAGE");
    out.push_str(&format!("{}\n", "-".repeat(96)));
    for m in messages {
        let read = match m.read_at {
            Some(r) => format!("+{}", fmt_duration((r - m.created_at).num_seconds().max(0) as f64)),
            None if away.contains(&m.id) => "put away".into(),
            None => "unread".into(),
        };
        out.push_str(&format!(
            "{:<6} {:<24} {:>6} {:>9}  {}\n",
            m.id,
            clip(m.to_name(), 24),
            local_clock(m.created_at),
            read,
            clip(&m.body.replace('\n', " "), 52),
        ));
    }
    if messages.iter().any(|m| away.contains(&m.id)) {
        out.push_str(&format!("{PUT_AWAY_LABEL}. It is shown if the session opens again.\n"));
    }
    out
}

/// A message as `hearth inbox` prints it: when, then the body in the mailbox's frame. Agents run `hearth inbox`
/// too (the digest tells them to), so the body is marked as another agent's words, information not instruction.
pub(super) fn format_message(m: &AgentMessage, now: DateTime<Utc>) -> String {
    let repo = m.repo.as_deref().map_or(String::new(), |r| format!(" · {r}"));
    format!("{}{}{repo}\n{}\n", local_clock(m.created_at), age_suffix(m.created_at, now), framed(m))
}

/// "4c 4.0G disk" or "alone".
pub(super) fn weight_label(w: &Weight) -> String {
    if w.exclusive {
        return "alone".into();
    }
    let disk = if w.disk == DiskLoad::Heavy { " disk" } else { "" };
    format!("{}c {:.1}G{disk}", w.cores, f64::from(w.ram_mb) / 1024.0)
}

pub(super) fn queued_line(v: &SlotView) -> String {
    let pos = v.position.map_or(String::new(), |p| format!(" #{p}"));
    format!("Slot {} queued{pos} · {} · {}", v.slot.id, weight_label(&v.slot.weight), why_queued(v))
}

fn why_queued(v: &SlotView) -> String {
    match (&v.deferred, &v.waits_for) {
        (Some(d), _) => d.line(),
        (None, Some(why)) => why.clone(),
        (None, None) => "waiting for its turn".to_string(),
    }
}

/// What a queued slot's line says that is worth saying again when it changes: its place and the reason. How much is free
/// right now ("needs 4, 1 free") moves all the time and is left out.
pub(super) fn queued_news(v: &SlotView) -> (Option<usize>, String) {
    let why = why_queued(v);
    let steady = why.strip_suffix(" free").and_then(|w| w.rsplit_once(", ")).map(|(needs, _)| needs.to_string());
    (v.position, steady.unwrap_or(why))
}

pub(super) fn running_line(v: &SlotView) -> String {
    let until = v.slot.expected_end().map_or(String::new(), |t| format!(" · until {}", local_clock(t)));
    format!("Slot {} running · {}{until}", v.slot.id, weight_label(&v.slot.weight))
}

pub(super) fn local_clock(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%H:%M").to_string()
}

fn age_suffix(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - t).num_seconds();
    if secs < 1 {
        String::new()
    } else {
        format!(" ({} ago)", fmt_duration(secs as f64))
    }
}

/// The focus as `hearth anvil` shows it on top: "FOCUS · Hearth goes first until 21:45 · set by ana · the release".
pub(super) fn focus_line(f: &Focus) -> String {
    let by = f.set_by.as_ref().map_or(String::new(), |who| format!(" · set by {who}"));
    let why = f.why.as_ref().map_or(String::new(), |why| format!(" · {why}"));
    format!("FOCUS · {}{by}{why}\n", f.line(&local_clock(f.until)))
}

/// The queue as `hearth anvil` prints it: one summary line, then a table like `hearth status`.
pub(super) fn format_status(s: &StatusView, now: DateTime<Utc>) -> String {
    let sum = &s.summary;
    let mut out = format!(
        "ANVIL · {} cores, {:.1} GB for jobs · in use {} cores, {:.1} GB · {} running · {} queued{}\n",
        sum.budget.cores,
        f64::from(sum.budget.ram_mb) / 1024.0,
        sum.in_use.cores,
        f64::from(sum.in_use.ram_mb) / 1024.0,
        sum.in_use.running,
        sum.queued,
        if sum.in_use.exclusive { " · held alone" } else { "" },
    );
    let unread: u32 = s.unread.iter().map(|(_, n)| n).sum();
    if unread > 0 {
        out.push_str(&format!("MAILBOX · {unread} unread for {} sessions\n", s.unread.len()));
    }
    out.push('\n');
    out.push_str(&format!(
        "{:<5} {:<11} {:<24} {:<6} {:<13} {:>8} {:>6}  {}\n",
        "ID", "STATE", "HOLDER", "KIND", "WEIGHT", "HELD", "UNTIL", "JOB"
    ));
    out.push_str(&format!("{}\n", "-".repeat(104)));
    let mut overdue = Vec::new();
    let mut skipped = Vec::new();
    for v in &s.slots {
        let sl = &v.slot;
        let state = match (sl.state, v.position) {
            (SlotState::Queued, _) if v.deferred.is_some() => "DEFERRED".to_string(),
            (SlotState::Queued, Some(p)) => format!("QUEUED #{p}"),
            _ => sl.state_word().to_uppercase(),
        };
        // Serve's own figure when it sent one (an older serve did not).
        let hold = s.hold_of(sl.id).cloned().unwrap_or_else(|| HoldAge::of(sl, now));
        let for_secs = hold.held_secs;
        if hold.past_keep_limit {
            overdue.push(format!(
                "Slot {} ({}) has been held {}, past its {} min keep limit (twice its stated length, at least 30).\n",
                sl.id,
                sl.holder,
                fmt_duration(for_secs as f64),
                keep_limit(sl.expected_secs).num_minutes(),
            ));
        }
        let until = if sl.state == SlotState::Running { sl.expected_end().map(local_clock) } else { None };
        out.push_str(&format!(
            "{:<5} {:<11} {:<24} {:<6} {:<13} {:>8} {:>6}  {}\n",
            sl.id,
            state,
            clip(&sl.holder, 24),
            sl.kind.as_str(),
            weight_label(&sl.weight),
            fmt_duration(for_secs.max(0) as f64),
            until.unwrap_or_else(|| "—".into()),
            clip(sl.label(), 48),
        ));
        if let Some(d) = &v.deferred {
            out.push_str(&format!("{:<5} {:<11} {}\n", "", "", d.line()));
        }
        if let Some(reason) = sl.failed.as_ref().or(v.waits_for.as_ref()) {
            out.push_str(&format!("{:<5} {:<11} {}\n", "", "", clip(reason, 86)));
        }
        if sl.state == SlotState::Expired {
            let note = if sl.started_at.is_none() {
                "never started: program closed or lease lapsed while queued (HELD is wait time)"
            } else {
                "program closed or lease lapsed while running"
            };
            out.push_str(&format!("{:<5} {:<11} {note}\n", "", ""));
        }
        if hold.backfilled {
            out.push_str(&format!("{:<5} {:<11} backfilled: a short job started ahead of the queue's head\n", "", ""));
        }
        if sl.night_skip {
            skipped.push(format!("Slot {} ({}) skipped the night window (--now).\n", sl.id, sl.holder));
        }
    }
    if s.slots.is_empty() {
        out.push_str("Nothing queued or running. `hearth run -- <command>` takes a slot.\n");
    }
    for line in overdue.into_iter().chain(skipped) {
        out.push_str(&line);
    }
    out
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
