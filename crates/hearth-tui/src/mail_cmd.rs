//! `hearth mail auto on|off|status`, `hearth mail log` and `hearth agents`: the switch for serve's mail waker,
//! what it ran or held, and the address book of live sessions. The tables are built by pure functions.

use chrono::{DateTime, Local, Utc};
use clap::{Subcommand, ValueEnum};
use hearth_core::mailbox::{address_book, AgentEntry, AutoSwitch, AutoTurn, DeliveryLimits, TurnOutcome};
use hearth_core::serve::AnvilSettings;
use hearth_core::mailbox::{SessionProbe, SystemSessionProbe};
use hearth_core::session_guard::{agy_conversations_dir, agy_process_may_hold};
use hearth_core::{fmt_duration, fmt_tokens, load_fast_snapshot, HearthDb, HearthPaths, LiveStatus, Provider};
use std::collections::HashSet;
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AutoArg {
    On,
    Off,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum MailCmd {
    /// Let `hearth serve` wake idle sessions for their mail (off by default), switch it off, or show it.
    Auto {
        #[arg(value_enum, default_value = "status")]
        switch: AutoArg,
    },
    /// The turns serve woke for mail, and the mail it held, newest first.
    Log {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
}

pub fn cmd_mail(paths: &HearthPaths, cmd: MailCmd, out: &mut impl Write) -> Result<(), String> {
    match cmd {
        MailCmd::Auto { switch } => {
            let mut s = AnvilSettings::load(paths);
            let to = match switch {
                AutoArg::On => Some(AutoSwitch::On),
                AutoArg::Off => Some(AutoSwitch::Off),
                AutoArg::Status => None,
            };
            if let Some(to) = to {
                s.mail_auto = to;
                s.save(paths)?;
            }
            write!(out, "{}", format_auto(s.mail_auto, &s.mail_limits)).map_err(|e| e.to_string())
        }
        MailCmd::Log { limit } => {
            let turns = HearthDb::open(paths)?.recent_auto_turns(limit)?;
            write!(out, "{}", format_log(&turns, Utc::now())).map_err(|e| e.to_string())
        }
    }
}

/// The switch and the limits it runs under.
pub fn format_auto(switch: AutoSwitch, l: &DeliveryLimits) -> String {
    let state = match switch {
        AutoSwitch::On => "on: `hearth serve` wakes idle sessions for their mail (answer only unless a message is \
                           flagged --needs write|build)",
        AutoSwitch::Off => "off: mail waits for `hearth inbox`, hearth_read_inbox or the inbox hook",
    };
    format!(
        "Mail auto-delivery is {state}.\nLimits: idle {} min · {} turns/h per session · reply depth < {} · \
         Claude ≤ {}% weekly, ≤ {}% 5-hour · agy ≥ {}% of the 5-hour window left.\n",
        l.idle_minutes,
        l.turns_per_hour,
        l.max_depth,
        l.claude_weekly_max_used_pct,
        l.claude_five_hour_max_used_pct,
        l.agy_five_hour_min_left_pct,
    )
}

/// `hearth mail log`: one row per woken turn or hold.
pub fn format_log(turns: &[AutoTurn], now: DateTime<Utc>) -> String {
    if turns.is_empty() {
        return "No woken turns yet. `hearth mail auto on` lets serve wake idle sessions for their mail.\n".into();
    }
    let mut out = format!(
        "{:<5} {:>6} {:<9} {:<7} {:<11} {:<22} {:>5} {:>7} {:>6}\n",
        "ID", "WHEN", "SESSION", "PROV", "OUTCOME", "WHY", "MSGS", "TOKENS", "FOR"
    );
    out.push_str(&format!("{}\n", "-".repeat(86)));
    for t in turns {
        let took = match (t.outcome, t.ended_at) {
            (Some(TurnOutcome::Held), _) => "—".to_string(),
            (_, Some(end)) => fmt_duration((end - t.started_at).num_seconds().max(0) as f64),
            (_, None) => format!("{}…", fmt_duration((now - t.started_at).num_seconds().max(0) as f64)),
        };
        out.push_str(&format!(
            "{:<5} {:>6} {:<9} {:<7} {:<11} {:<22} {:>5} {:>7} {:>6}\n",
            t.id,
            t.started_at.with_timezone(&Local).format("%H:%M"),
            t.session_id.chars().take(8).collect::<String>(),
            t.provider.map_or("?", |p| p.cli_name()),
            t.outcome.map_or("?", TurnOutcome::db_text),
            t.decision.map_or("?", |d| d.label()),
            t.message_ids.len(),
            if t.tokens > 0 { fmt_tokens(t.tokens) } else { "—".into() },
            took,
        ));
    }
    out
}

/// `hearth agents`: live sessions with the short names `hearth msg --to` accepts.
pub fn cmd_agents(paths: &HearthPaths, json: bool, out: &mut impl Write) -> Result<(), String> {
    let now = Utc::now();
    let book = load_fast_snapshot(paths).map(|s| address_book(&s.all_sessions, now)).unwrap_or_default();
    if json {
        let text = serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?;
        return writeln!(out, "{text}").map_err(|e| e.to_string());
    }
    let open = agy_open_ids(paths, &book);
    write!(out, "{}", format_agents(&book, &open, now)).map_err(|e| e.to_string())
}

/// The agy sessions agy itself has open. agy keeps no live registry like Claude's, so the same sign the resume guard
/// trusts is used: the conversation's write-ahead log exists and an agy process may hold it. Process command lines
/// are read once, and only when some log exists.
fn agy_open_ids(paths: &HearthPaths, book: &[AgentEntry]) -> HashSet<String> {
    let dir = agy_conversations_dir(paths);
    let mut lines: Option<Vec<String>> = None;
    let mut open = HashSet::new();
    for e in book.iter().filter(|e| e.live.is_none() && e.provider == Provider::Google) {
        if dir.join(format!("{}.db-wal", e.id)).is_file()
            && agy_process_may_hold(&e.id, lines.get_or_insert_with(|| SystemSessionProbe.command_lines()))
        {
            open.insert(e.id.clone());
        }
    }
    open
}

/// One line per session. STATE: busy or idle from Claude's live registry; `open` when agy has the session open (agy
/// says no more than that); `closed` when the provider's own sign says no process holds it; `—` for providers that
/// give no such sign.
pub fn format_agents(book: &[AgentEntry], open: &HashSet<String>, now: DateTime<Utc>) -> String {
    if book.is_empty() {
        return "No live sessions (active in the last day). `hearth serve` keeps the list fresh.\n".into();
    }
    let mut out = format!("{:<28} {:<7} {:<6} {:<38} {:>6}  {}\n", "NAME", "PROV", "STATE", "ID", "LAST", "TITLE");
    out.push_str(&format!("{}\n", "-".repeat(100)));
    for e in book {
        let last = e.updated_at.map_or("—".to_string(), |t| fmt_duration((now - t).num_seconds().max(0) as f64));
        let state = state_label(e, open);
        out.push_str(&format!(
            "{:<28} {:<7} {:<6} {:<38} {:>6}  {}\n",
            e.name,
            e.provider.cli_name(),
            state,
            e.id,
            last,
            e.title.chars().take(40).collect::<String>(),
        ));
    }
    if book.iter().any(|e| state_label(e, open) == "closed") {
        out.push_str("closed: no running process (stopped, or archived in its app); mail waits until it runs again\n");
    }
    if book.iter().any(|e| state_label(e, open) == "open") {
        out.push_str("open: agy has it open (agy does not say whether it is busy or idle)\n");
    }
    out
}

fn state_label(e: &AgentEntry, open: &HashSet<String>) -> &'static str {
    match e.live {
        Some(LiveStatus::Busy) => "busy",
        Some(LiveStatus::Idle) => "idle",
        None if open.contains(&e.id) => "open",
        None if matches!(e.provider, Provider::Anthropic | Provider::Google) => "closed",
        None => "—",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use hearth_core::mailbox::{Decision, HoldReason, TurnMode};
    use hearth_core::Provider;
    use tempfile::TempDir;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap()
    }

    fn temp_paths(dir: &TempDir) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        }
    }

    #[test]
    fn the_switch_is_saved_in_anvil_json_and_status_only_reads_it() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let mut out = Vec::new();
        cmd_mail(&paths, MailCmd::Auto { switch: AutoArg::Status }, &mut out).unwrap();
        assert!(String::from_utf8_lossy(&out).starts_with("Mail auto-delivery is off"));
        assert!(!AnvilSettings::path(&paths).exists(), "status writes nothing");

        let mut out = Vec::new();
        cmd_mail(&paths, MailCmd::Auto { switch: AutoArg::On }, &mut out).unwrap();
        assert_eq!(AnvilSettings::load(&paths).mail_auto, AutoSwitch::On);
        let text = String::from_utf8_lossy(&out).to_string();
        assert!(text.starts_with("Mail auto-delivery is on"), "{text}");
        assert!(text.contains("4 turns/h") && text.contains("92% weekly"), "{text}");

        cmd_mail(&paths, MailCmd::Auto { switch: AutoArg::Off }, &mut Vec::new()).unwrap();
        assert_eq!(AnvilSettings::load(&paths).mail_auto, AutoSwitch::Off);
    }

    #[test]
    fn the_log_shows_turns_and_holds_with_why() {
        let turns = [
            AutoTurn {
                id: 2,
                session_id: "neon-1234567890".into(),
                provider: Some(Provider::Google),
                message_ids: vec![4],
                depth: 0,
                started_at: t0(),
                ended_at: Some(t0()),
                outcome: Some(TurnOutcome::Held),
                tokens: 0,
                decision: Some(Decision::Hold(HoldReason::SessionOpen)),
            },
            AutoTurn {
                id: 1,
                session_id: "claude-99".into(),
                provider: Some(Provider::Anthropic),
                message_ids: vec![1, 2],
                depth: 1,
                started_at: t0() - Duration::minutes(5),
                ended_at: Some(t0() - Duration::minutes(4)),
                outcome: Some(TurnOutcome::Completed),
                tokens: 12_345,
                decision: Some(Decision::Deliver { mode: TurnMode::AnswerOnly }),
            },
        ];
        let text = format_log(&turns, t0());
        assert!(text.starts_with("ID"));
        assert!(text.contains("neon-123") && text.contains("held: session open"), "{text}");
        assert!(text.contains("completed") && text.contains("answer only"), "{text}");
        assert!(format_log(&[], t0()).starts_with("No woken turns yet"));
    }

    #[test]
    fn the_log_reads_from_a_temp_hearth_db() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let mut out = Vec::new();
        cmd_mail(&paths, MailCmd::Log { limit: 5 }, &mut out).unwrap();
        assert!(String::from_utf8_lossy(&out).starts_with("No woken turns yet"));
    }

    #[test]
    fn agents_are_listed_by_short_name() {
        let book = [AgentEntry {
            name: "hearth-neon".into(),
            id: "aaaa1111-x".into(),
            provider: Provider::Google,
            repo: "hearth".into(),
            title: "Neon".into(),
            updated_at: Some(t0() - Duration::minutes(3)),
            live: Some(LiveStatus::Busy),
        }];
        let none = HashSet::new();
        let text = format_agents(&book, &none, t0());
        assert!(text.contains("hearth-neon") && text.contains("agy") && text.contains("aaaa1111-x"), "{text}");
        assert!(text.contains("busy") && !text.contains("closed"), "{text}");
        let closed = [AgentEntry { live: None, ..book[0].clone() }];
        let text = format_agents(&closed, &none, t0());
        assert!(text.contains(" closed ") && text.contains("mail waits until it runs again"), "{text}");
        assert!(format_agents(&[], &none, t0()).starts_with("No live sessions"));
    }

    #[test]
    fn an_agy_session_agy_has_open_reads_open_not_closed() {
        // agy keeps no busy/idle registry: a session it has open (Cosmin working in it, even over remote control)
        // must not read as closed.
        let agy = AgentEntry {
            name: "hearth-neon".into(),
            id: "a3ea2d32-4f48-41c9-84d4-047ef816f03d".into(),
            provider: Provider::Google,
            repo: "hearth".into(),
            title: "Neon".into(),
            updated_at: Some(t0()),
            live: None,
        };
        let open: HashSet<String> = [agy.id.clone()].into();
        let text = format_agents(std::slice::from_ref(&agy), &open, t0());
        assert!(text.contains(" open ") && !text.contains(" closed ") && text.contains("open: agy has it open"), "{text}");
        // A provider with no sign of its own says nothing rather than "closed".
        let oc = AgentEntry { provider: Provider::OpenCode, id: "oc-1".into(), ..agy.clone() };
        let text = format_agents(std::slice::from_ref(&oc), &HashSet::new(), t0());
        assert!(!text.contains("closed") && text.contains(" — "), "{text}");
    }

    #[test]
    fn agy_open_ids_needs_the_conversation_log() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let e = AgentEntry {
            name: "n".into(),
            id: "a3ea2d32-4f48-41c9-84d4-047ef816f03d".into(),
            provider: Provider::Google,
            repo: "hearth".into(),
            title: "t".into(),
            updated_at: Some(t0()),
            live: None,
        };
        // No write-ahead log: not open, and no process scan needed to say so.
        assert!(agy_open_ids(&paths, std::slice::from_ref(&e)).is_empty());
    }
}
