//! `hearth mail auto on|off|status`, `hearth mail log` and `hearth agents`: the switch for serve's mail waker,
//! what became of each message (and what the waker ran or held), and the address book of live sessions. The
//! tables are built by pure functions.

use chrono::{DateTime, Local, Utc};
use clap::{Subcommand, ValueEnum};
use hearth_core::mailbox::{
    address_book, format_record, parse_since, AgentEntry, AutoSwitch, AutoTurn, DeliveryFilter, DeliveryLimits,
    DeliveryRecord, TurnOutcome,
};
use hearth_core::serve::AnvilSettings;
use hearth_core::mailbox::SystemSessionProbe;
use hearth_core::session_guard;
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
    /// One line per message, newest first: sent, delivered (and by which route), read, answered, and every reason
    /// it was held; then the turns serve woke for mail.
    Log {
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Only mail sent since: an age (90s, 30m, 2h, 1d, 1w), a date (2026-12-20) or an RFC 3339 time.
        #[arg(long)]
        since: Option<String>,
        /// Only mail sent to or by this session (its full id).
        #[arg(long)]
        session: Option<String>,
        /// The message records as JSON (an array, newest first), for a bench to read.
        #[arg(long)]
        json: bool,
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
        MailCmd::Log { limit, since, session, json } => {
            let now = Utc::now();
            let since = since.as_deref().map(|s| parse_since(s, now)).transpose()?;
            let db = HearthDb::open(paths)?;
            let filter = DeliveryFilter { since, session: session.clone(), limit };
            let records = db.delivery_records(&filter)?;
            if json {
                let text = serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?;
                return writeln!(out, "{text}").map_err(|e| e.to_string());
            }
            let turns = db.auto_turns_where(session.as_deref(), since, limit)?;
            write!(out, "{}", format_mail_log(&records, &turns, now)).map_err(|e| e.to_string())
        }
    }
}

/// `hearth mail log`: the messages, then the woken turns and holds when there are any.
pub fn format_mail_log(records: &[DeliveryRecord], turns: &[AutoTurn], now: DateTime<Utc>) -> String {
    let mut out = String::new();
    if records.is_empty() {
        out.push_str("No mail.\n");
    } else {
        out.push_str(&format!("Mail ({}, newest first):\n", records.len()));
        for r in records {
            out.push_str(&format_record(r, now));
            out.push('\n');
        }
    }
    out.push('\n');
    out.push_str(&format_log(turns, now));
    out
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
pub fn cmd_agents(paths: &HearthPaths, json: bool, all: bool, out: &mut impl Write) -> Result<(), String> {
    let now = Utc::now();
    let book = load_fast_snapshot(paths).map(|s| address_book(&s.all_sessions, now)).unwrap_or_default();
    if json {
        let text = serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?;
        return writeln!(out, "{text}").map_err(|e| e.to_string());
    }
    let open = agy_open_ids(paths, &book);
    write!(out, "{}", format_agents(&book, &open, all, now)).map_err(|e| e.to_string())
}

/// The agy sessions agy itself has open: an agy process holds the conversation's presence lock (the sign the resume
/// guard trusts first; see `session_guard::agy_presence_lock`). Asked per conversation of the file, no process list.
fn agy_open_ids(paths: &HearthPaths, book: &[AgentEntry]) -> HashSet<String> {
    let agy = book.iter().filter(|e| e.state().is_none() && e.provider == Provider::Google).map(|e| e.id.as_str());
    session_guard::agy_open_ids(paths, agy, &SystemSessionProbe)
}

/// How many closed sessions are listed when not all are asked for.
const CLOSED_SHOWN: usize = 5;

/// One line per session. STATE: busy or idle from Claude's live registry, or busy when the transcript says it works; `open` when agy has the session open (agy
/// says no more than that); `closed` when the provider's own sign says no process holds it; `—` for providers that
/// give no such sign. Closed ones come last, the newest few of them, and those of one quick prompt are only counted;
/// `all` lists every one.
pub fn format_agents(book: &[AgentEntry], open: &HashSet<String>, all: bool, now: DateTime<Utc>) -> String {
    if book.is_empty() {
        return "No live sessions (active in the last day). `hearth serve` keeps the list fresh.\n".into();
    }
    let mut out = format!("{:<28} {:<7} {:<6} {:<38} {:>6}  {}\n", "NAME", "PROV", "STATE", "ID", "LAST", "TITLE");
    out.push_str(&format!("{}\n", "-".repeat(100)));
    let (closed, live): (Vec<_>, Vec<_>) = book.iter().partition(|e| state_label(e, open) == "closed");
    let (short, closed): (Vec<_>, Vec<_>) = closed.into_iter().partition(|e| !all && e.short_run);
    let short = short.len();
    let shown = if all { closed.len() } else { closed.len().min(CLOSED_SHOWN) };
    for e in live.iter().chain(&closed[..shown]) {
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
    if closed.len() > shown {
        out.push_str(&format!("{} more closed: `hearth agents --all` shows every one.\n", closed.len() - shown));
    }
    if short > 0 {
        let runs = if short == 1 { "1 short run, closed, is".to_string() } else { format!("{short} short runs, closed, are") };
        out.push_str(&format!("{runs} not listed: `hearth agents --all` shows every one.\n"));
    }
    if shown > 0 {
        out.push_str("closed: no running process (stopped, or archived in its app); mail waits until it runs again\n");
    }
    if book.iter().any(|e| state_label(e, open) == "open") {
        out.push_str("open: agy has it open (agy does not say whether it is busy or idle)\n");
    }
    out
}

fn state_label(e: &AgentEntry, open: &HashSet<String>) -> &'static str {
    match e.state() {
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

    fn log(paths: &HearthPaths, since: Option<&str>, session: Option<&str>, json: bool) -> String {
        let mut out = Vec::new();
        let cmd = MailCmd::Log { limit: 5, since: since.map(str::to_string), session: session.map(str::to_string), json };
        cmd_mail(paths, cmd, &mut out).unwrap();
        String::from_utf8_lossy(&out).to_string()
    }

    #[test]
    fn the_log_reads_from_a_temp_hearth_db() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let text = log(&paths, None, None, false);
        assert!(text.starts_with("No mail.") && text.contains("No woken turns yet"), "{text}");
        assert_eq!(log(&paths, None, None, true).trim(), "[]");
    }

    #[test]
    fn the_log_has_one_record_per_message_with_its_route_read_and_answer() {
        use hearth_core::mailbox::DeliveryRoute;
        use hearth_core::{NeedsAction, NewMessage};
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let db = HearthDb::open(&paths).unwrap();
        let now = Utc::now();
        let note = |from: &str, to: &str, body: &str| NewMessage {
            from_provider: None,
            from_session_id: Some(from.into()),
            to_provider: None,
            to_session_id: to.into(),
            repo: None,
            body: body.into(),
            needs_action: NeedsAction::None,
        };
        let asked = db.send_agent_message(note("lead-0001", "kid-00002", "Is the scan planner done?"), now - Duration::minutes(9)).unwrap();
        db.mark_delivered("kid-00002", &[asked], Some(DeliveryRoute::ToolHook), false, now - Duration::minutes(8)).unwrap();
        let answer = db.send_agent_message(note("kid-00002", "lead-0001", "Yes."), now - Duration::minutes(7)).unwrap();
        let waiting = db.send_agent_message(note("lead-0001", "other-003", "ping"), now - Duration::minutes(1)).unwrap();
        db.note_held("other-003", &[waiting], "subagent", None, now).unwrap();

        let text = log(&paths, None, None, false);
        let line = |id: i64| text.lines().find(|l| l.starts_with(&format!("#{id} "))).unwrap_or_default().to_string();
        let first = line(asked);
        assert!(first.contains("lead-000→kid-0000") && first.contains("tool hook +1m 00s"), "{text}");
        // The digest line held the whole one-line question, so it was read when it was delivered.
        assert!(first.contains("read +1m 00s") && first.contains(&format!("answered +2m 00s (#{answer})")), "{text}");
        assert!(line(waiting).contains("held: subagent context"), "{text}");

        let only_other = log(&paths, None, Some("other-003"), false);
        assert!(only_other.contains(&format!("#{waiting} ")) && !only_other.contains(&format!("#{asked} ")), "{only_other}");
        let recent = log(&paths, Some("5m"), None, false);
        assert!(recent.contains(&format!("#{waiting} ")) && !recent.contains(&format!("#{asked} ")), "{recent}");
        let json: serde_json::Value = serde_json::from_str(&log(&paths, None, None, true)).unwrap();
        let rec = json.as_array().unwrap().iter().find(|r| r["id"] == asked).unwrap().clone();
        assert_eq!((rec["route"].as_str(), rec["state"].as_str(), rec["answer_id"].as_i64()), (Some("tool_hook"), Some("answered"), Some(answer)));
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
            working: false,
            short_run: false,
        }];
        let none = HashSet::new();
        let text = format_agents(&book, &none, false, t0());
        assert!(text.contains("hearth-neon") && text.contains("agy") && text.contains("aaaa1111-x"), "{text}");
        assert!(text.contains("busy") && !text.contains("closed"), "{text}");
        let closed = [AgentEntry { live: None, ..book[0].clone() }];
        let text = format_agents(&closed, &none, false, t0());
        assert!(text.contains(" closed ") && text.contains("mail waits until it runs again"), "{text}");
        // One quick prompt and closed: counted, and listed when asked. One that runs is listed anyway.
        let quick = AgentEntry { name: "payments-refund".into(), short_run: true, ..closed[0].clone() };
        let both = [quick.clone(), closed[0].clone(), quick.clone()];
        let text = format_agents(&both, &none, false, t0());
        assert!(text.contains("hearth-neon") && !text.contains("payments-refund") && text.contains("2 short runs, closed, are"), "{text}");
        let text = format_agents(&both, &none, true, t0());
        assert!(text.matches("payments-refund").count() == 2 && !text.contains("not listed"), "{text}");
        let open: HashSet<String> = [quick.id.clone()].into();
        assert!(format_agents(&both, &open, false, t0()).contains("payments-refund"), "agy has it open");
        assert!(format_agents(&[], &none, false, t0()).starts_with("No live sessions"));
    }

    #[test]
    fn closed_sessions_come_last_and_only_a_few() {
        let entry = |name: &str, live| AgentEntry {
            name: name.into(),
            id: format!("id-{name}"),
            provider: Provider::Google,
            repo: "hearth".into(),
            title: "Neon".into(),
            updated_at: Some(t0()),
            live,
            working: false,
            short_run: false,
        };
        let mut book: Vec<AgentEntry> = (0..8).map(|i| entry(&format!("gone-{i}"), None)).collect();
        book.push(entry("agy-open", None));
        let open: HashSet<String> = ["id-agy-open".to_string()].into();
        let text = format_agents(&book, &open, false, t0());
        assert!(text.find("agy-open").unwrap() < text.find("gone-0").unwrap(), "{text}");
        assert!(text.contains("gone-4") && !text.contains("gone-5") && text.contains("3 more closed: `hearth agents --all`"), "{text}");
        let text = format_agents(&book, &open, true, t0());
        assert!(text.contains("gone-7") && !text.contains("more closed"), "{text}");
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
            working: false,
            short_run: false,
        };
        let open: HashSet<String> = [agy.id.clone()].into();
        let text = format_agents(std::slice::from_ref(&agy), &open, false, t0());
        assert!(text.contains(" open ") && !text.contains(" closed ") && text.contains("open: agy has it open"), "{text}");
        // A provider with no sign of its own says nothing rather than "closed".
        let oc = AgentEntry { provider: Provider::OpenCode, id: "oc-1".into(), ..agy.clone() };
        let text = format_agents(std::slice::from_ref(&oc), &HashSet::new(), false, t0());
        assert!(!text.contains("closed") && text.contains(" — "), "{text}");
    }

    #[test]
    fn agy_open_ids_go_by_the_presence_lock_agy_holds() {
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
            working: false,
            short_run: false,
        };
        // No presence lock, or one no process holds: not open.
        assert!(agy_open_ids(&paths, std::slice::from_ref(&e)).is_empty());
        let lock = hearth_core::session_guard::agy_presence_lock(&paths, &e.id);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        assert!(agy_open_ids(&paths, std::slice::from_ref(&e)).is_empty());
        // Held open, as agy holds the conversation it has open.
        let held = std::fs::File::open(&lock).unwrap();
        assert_eq!(agy_open_ids(&paths, std::slice::from_ref(&e)), HashSet::from([e.id.clone()]));
        drop(held);
    }
}
