//! `hearth inbox --hook=stop|context|agy-pre|agy-stop`: mail reaches a live Claude Code or Antigravity (`agy`)
//! session without a new turn. Stdin accepts both Claude Code (`session_id`, `stop_hook_active`) and `agy`
//! (`conversationId`, `continuationActive`):
//! - `stop` (Claude Code Stop) prints `{"decision":"block","reason":<digest>}`.
//! - `context` (Claude Code UserPromptSubmit) adds the digest to the prompt Cosmin just typed.
//! - `agy-pre` (`agy` PreInvocation) prints `{"injectSteps":[{"systemMessage":{"systemMessage":<digest>}}]}`.
//! - `agy-stop` (`agy` Stop) prints `{"decision":"continue","reason":<digest>}`.
//! - `tool` (Claude Code PostToolUse) adds the digest after a tool's result, so a session busy for an hour sees mail
//!   between two steps without its turn being cut. It looks when mail came since its last look, or once a minute:
//!   two file times say so before hearth.db is opened (`tool_look_due`), so most tool calls cost nothing.
//! - `text` prints the bare digest, for harnesses that wrap the call themselves (the OpenCode plugin appends it to a
//!   tool's output); throttled like `tool`.
//!
//! A Stop hook keeps a turn going only for mail that opens a conversation (depth 0: a question gets its one answer)
//! or asks for work (`--needs write|build`) less than [`STOP_MAX_DEPTH`] replies deep; replies and deep chains wait
//! for the next turn (the `tool` and `context` hooks
//! still show them, and those never start or extend a turn). Replies count one deeper however their mail arrived
//! (`REPLY_WINDOW_SECS`), so two sessions whose Stop hooks hand each other's replies back stop after a few rounds.
//! When `stop_hook_active` / `continuationActive` is true only such mail newer than the last delivery blocks. An empty inbox costs no serve call: Claude Code prints nothing,
//! while `agy` prints `{}` for its strict protojson parser. A hook never fails the session: errors go to stderr
//! and the exit code stays 0.
//!
//! Each delivery is recorded with its route (tool, prompt or stop hook: see `mailbox::delivery_log`). A hook that
//! fires inside a subagent prints nothing and notes the parent's unread mail as held ("subagent context"),
//! straight in hearth.db, at most once a minute per session for the per-tool hooks.

use chrono::{DateTime, Utc};
use clap::ValueEnum;
use hearth_core::mailbox::{
    build_digest, tool_look_due, AgentMessage, DeliveryLimits, DeliveryRoute, Digest, HELD_SUBAGENT,
};
use hearth_core::NeedsAction;
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthDb, HearthPaths};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookArg {
    /// Claude Code's Stop hook: block the end of the turn with the digest.
    Stop,
    /// Claude Code's UserPromptSubmit hook: add the digest to the prompt.
    Context,
    /// Antigravity (`agy`) PreInvocation hook: inject the digest as a system message step.
    #[value(name = "agy-pre")]
    AgyPre,
    /// Antigravity (`agy`) Stop hook: continue the turn with the digest.
    #[value(name = "agy-stop")]
    AgyStop,
    /// Claude Code's PostToolUse hook: add the digest after the tool's result.
    Tool,
    /// The bare digest as text (for a plugin that places it itself).
    Text,
}

impl HookArg {
    fn is_stop(self) -> bool {
        matches!(self, Self::Stop | Self::AgyStop)
    }

    fn is_agy(self) -> bool {
        matches!(self, Self::AgyPre | Self::AgyStop)
    }

    /// Runs on every tool call: throttled.
    fn is_per_tool(self) -> bool {
        matches!(self, Self::Tool | Self::Text)
    }

    /// The route a delivery by this hook is recorded under.
    pub fn route(self) -> DeliveryRoute {
        match self {
            Self::Stop | Self::AgyStop => DeliveryRoute::StopHook,
            Self::Context | Self::AgyPre => DeliveryRoute::PromptHook,
            Self::Tool | Self::Text => DeliveryRoute::ToolHook,
        }
    }
}

/// What the hook reads from its stdin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookInput {
    pub session_id: String,
    pub stop_hook_active: bool,
    /// The hook fired inside a subagent (Claude Code's `agent_id`). A subagent carries its parent's `session_id`,
    /// so its hooks must leave the parent's mail alone: shown there, it would count as read and never reach the parent.
    pub in_subagent: bool,
}

/// The hook's stdin; accepts Claude Code snake_case and Antigravity camelCase. Anything unreadable reads as no session.
pub fn parse_input(text: &str) -> HookInput {
    let v: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    HookInput {
        session_id: v
            .get("session_id")
            .or_else(|| v.get("conversationId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        stop_hook_active: v
            .get("stop_hook_active")
            .or_else(|| v.get("continuationActive"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        in_subagent: v.get("agent_id").and_then(Value::as_str).is_some_and(|a| !a.trim().is_empty()),
    }
}

/// How deep in a reply chain mail may be and still keep a turn going: the waker's own limit.
pub const STOP_MAX_DEPTH: u32 = DeliveryLimits::DEFAULT_MAX_DEPTH;

/// Mail worth keeping a turn going for: it opens a conversation (an answer is enough, and gets one), or it asks for
/// work and is not deep in a reply chain. An answer to an answer never keeps a turn going.
pub fn keeps_turn_going(m: &AgentMessage) -> bool {
    match m.needs_action {
        NeedsAction::None => m.depth == 0,
        NeedsAction::Write | NeedsAction::Build => m.depth < STOP_MAX_DEPTH,
    }
}

/// Whether a Stop hook may block. A turn already continued by a Stop hook blocks again only for mail that came
/// after the last delivery: mail the last digest only counted ("+N more") waits for the next turn.
pub fn stop_may_block(stop_hook_active: bool, unread: &[AgentMessage], last_delivery: Option<DateTime<Utc>>) -> bool {
    if unread.is_empty() {
        return false;
    }
    match (stop_hook_active, last_delivery) {
        (false, _) | (true, None) => true,
        (true, Some(at)) => unread.iter().any(|m| m.created_at > at),
    }
}

/// The longest note to the person.
const NOTE_CHARS: usize = 500;

/// What the person sent from Hearth among the mail handed over, for the agent's app to show them (Claude Code prints a
/// hook's `systemMessage`): the message reaches the agent as added context, which its window does not show. A long one
/// is cut: they know what they wrote, and a hook may say only so much.
pub fn person_note(unread: &[AgentMessage], listed: &[i64]) -> Option<String> {
    let sent: Vec<&str> = unread
        .iter()
        .filter(|m| m.from_session_id.is_none() && listed.contains(&m.id))
        .map(|m| m.body.trim())
        .collect();
    let sent = sent.join("\n\n");
    let cut = if sent.chars().count() > NOTE_CHARS { "…" } else { "" };
    (!sent.is_empty()).then(|| format!("Sent from Hearth: {}{cut}", sent.chars().take(NOTE_CHARS).collect::<String>()))
}

/// The one JSON line the hook prints (Claude Code's hook output or `agy`'s strict protojson contract). `note` is shown
/// to the person where the agent's app can.
pub fn hook_output(kind: HookArg, digest: &Digest, note: Option<&str>) -> String {
    let text = digest.text.trim_end();
    let mut line = match kind {
        HookArg::Stop => json!({ "decision": "block", "reason": text }),
        HookArg::Context => json!({
            "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": text }
        }),
        HookArg::AgyPre => json!({
            "injectSteps": [{ "systemMessage": { "systemMessage": text } }]
        }),
        HookArg::AgyStop => json!({ "decision": "continue", "reason": text }),
        HookArg::Tool => json!({
            "hookSpecificOutput": { "hookEventName": "PostToolUse", "additionalContext": text }
        }),
        HookArg::Text => return text.to_string(),
    };
    if let (false, Some(note)) = (kind.is_agy(), note) {
        line["systemMessage"] = note.into();
    }
    line.to_string()
}

fn write_empty(kind: HookArg, out: &mut impl Write) -> Result<(), String> {
    if kind.is_agy() {
        writeln!(out, "{{}}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn cmd_inbox_hook(paths: &HearthPaths, kind: HookArg, stdin: &mut impl Read, out: &mut impl Write) -> Result<(), String> {
    let mut text = String::new();
    let _ = stdin.read_to_string(&mut text);
    if let Err(e) = deliver(paths, kind, &parse_input(&text), out) {
        eprintln!("hearth inbox --hook: {e}");
    }
    Ok(())
}

/// The digest without what another hook of the session, running at the same time, showed first; `None` when that was all.
fn only_marked(session: &str, unread: &[AgentMessage], digest: Digest, marked: &[i64], now: DateTime<Utc>) -> Option<Digest> {
    if digest.listed.iter().all(|id| marked.contains(id)) {
        return Some(digest);
    }
    let mine: Vec<AgentMessage> = unread.iter().filter(|m| marked.contains(&m.id)).cloned().collect();
    build_digest(session, &mine, now)
}

fn deliver(paths: &HearthPaths, kind: HookArg, input: &HookInput, out: &mut impl Write) -> Result<(), String> {
    let session = input.session_id.as_str();
    if session.is_empty() {
        return write_empty(kind, out);
    }
    if input.in_subagent {
        if let Err(e) = note_left_for_parent(paths, kind, session) {
            eprintln!("hearth inbox --hook: {e}");
        }
        return write_empty(kind, out);
    }
    if kind.is_per_tool() {
        if !tool_look_due(&paths.hearth_state_dir, session, SystemTime::now()) {
            return write_empty(kind, out);
        }
    }
    // A peek straight from hearth.db: an empty inbox costs no serve start and no tokens.
    let db = HearthDb::open(paths)?;
    let unread = db.read_inbox(session, false, false, Utc::now())?;
    if kind.is_stop() {
        let worth: Vec<AgentMessage> = unread.iter().filter(|m| keeps_turn_going(m)).cloned().collect();
        if !stop_may_block(input.stop_hook_active, &worth, db.last_delivery_at(session)?) {
            return write_empty(kind, out);
        }
    }
    let Some(digest) = build_digest(session, &unread, Utc::now()) else { return write_empty(kind, out) };
    // Marked read through serve, the one writer, before it is printed: what the agent is shown counts as delivered.
    // No session key: the hook runs from the agent's own harness, which names its session on stdin.
    let mark = Request::MarkRead {
        session: session.to_string(),
        ids: digest.listed.clone(),
        key: None,
        route: Some(kind.route()),
        tell: true,
    };
    let digest = match Client::connect_or_start(paths)?.call(mark)? {
        Response::Marked { ids } => only_marked(session, &unread, digest, &ids, Utc::now()),
        // A serve from before `tell`.
        Response::Ok => Some(digest),
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    };
    let Some(digest) = digest else { return write_empty(kind, out) };
    writeln!(out, "{}", hook_output(kind, &digest, person_note(&unread, &digest.listed).as_deref())).map_err(|e| e.to_string())
}

/// A subagent's hook leaves its parent's mail unread; its records say so. Written straight to hearth.db (no serve
/// start from inside a subagent), only for mail not already noted so, and for per-tool hooks at most once a
/// minute per session (a stamp of its own, so the parent's own checks are not delayed).
fn note_left_for_parent(paths: &HearthPaths, kind: HookArg, session: &str) -> Result<(), String> {
    if kind.is_per_tool() {
        if !tool_look_due(&paths.hearth_state_dir, &format!("{session}-sub"), SystemTime::now()) {
            return Ok(());
        }
    }
    // A note that may be skipped: never hold up a subagent's tool call behind another writer.
    if !paths.db_path().is_file() {
        return Ok(());
    }
    let skip_busy = |r: Result<(), String>| match r {
        Err(e) if hearth_core::db::is_busy(&e) => Ok(()),
        other => other,
    };
    skip_busy((|| {
        let db = HearthDb::open_brief(paths, SUBAGENT_NOTE_WAIT_MS)?;
        let now = Utc::now();
        let unread: Vec<i64> = db.read_inbox(session, false, false, now)?.iter().map(|m| m.id).collect();
        if !unread.is_empty() {
            db.note_held(session, &unread, HELD_SUBAGENT, None, now)?;
        }
        Ok(())
    })())
}

/// How long a subagent's hook waits for hearth.db before it skips its note.
const SUBAGENT_NOTE_WAIT_MS: u32 = 200;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use hearth_core::{NeedsAction, NewMessage, Provider};
    use tempfile::TempDir;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap() + Duration::seconds(secs)
    }

    fn msg(id: i64, created: i64) -> AgentMessage {
        AgentMessage {
            id,
            from_provider: Some(Provider::Google),
            from_session_id: Some("neon-1".into()),
            to_provider: None,
            to_session_id: "me-1".into(),
            repo: None,
            body: "hello".into(),
            created_at: t(created),
            read_at: None,
            needs_action: NeedsAction::None,
            depth: 0,
            sender: hearth_core::mailbox::SenderCheck::Checked,
            from_person: false,
        }
    }

    #[test]
    fn mail_another_hook_showed_first_is_not_shown_again() {
        let mut second = msg(2, 5);
        second.body = "and stop the job".into();
        let unread = [msg(1, 0), second];
        let shown = |marked: &[i64]| only_marked("me-1", &unread, build_digest("me-1", &unread, t(9)).unwrap(), marked, t(9));
        assert_eq!(shown(&[1, 2]).unwrap().listed, [1, 2]);
        let rest = shown(&[2]).unwrap();
        assert!(rest.listed == [2] && rest.text.contains("and stop the job") && !rest.text.contains("hello"), "{}", rest.text);
        assert!(shown(&[]).is_none());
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
    fn the_hooks_stdin_gives_the_session_and_whether_a_stop_hook_already_continued_it() {
        let i = parse_input(r#"{"session_id":"abc-1","transcript_path":"x","hook_event_name":"Stop","stop_hook_active":true}"#);
        assert_eq!(i, HookInput { session_id: "abc-1".into(), stop_hook_active: true, in_subagent: false });
        assert!(!parse_input(r#"{"session_id":"abc-1"}"#).stop_hook_active);
        assert_eq!(parse_input("not json"), HookInput::default());
        assert_eq!(parse_input(""), HookInput::default());
    }

    #[test]
    fn a_stop_hook_blocks_for_mail_but_never_loops_on_mail_it_already_announced() {
        assert!(!stop_may_block(false, &[], None), "no mail, no block");
        assert!(stop_may_block(false, &[msg(1, 0)], Some(t(100))), "a fresh turn end reads all unread mail");
        assert!(stop_may_block(true, &[msg(1, 0)], None));
        assert!(!stop_may_block(true, &[msg(1, 0)], Some(t(10))), "older than the last delivery: no loop");
        assert!(stop_may_block(true, &[msg(1, 0), msg(2, 20)], Some(t(10))), "newer mail blocks again");
    }

    #[test]
    fn stop_prints_a_block_decision_and_context_prints_added_context() {
        let d = Digest { text: "Hearth mail: 1 new message.\n#1 from neon-1: hi\n".into(), listed: vec![1], more: 0 };
        let stop: Value = serde_json::from_str(&hook_output(HookArg::Stop, &d, None)).unwrap();
        assert_eq!(stop["decision"], "block");
        assert_eq!(stop["reason"], "Hearth mail: 1 new message.\n#1 from neon-1: hi");
        let ctx: Value = serde_json::from_str(&hook_output(HookArg::Context, &d, None)).unwrap();
        assert_eq!(ctx["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        assert!(ctx["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("#1 from neon-1"));
        assert!(!hook_output(HookArg::Stop, &d, None).contains('\n'), "one line");
    }

    #[test]
    fn what_the_person_sent_from_hearth_is_shown_to_them_and_another_agents_mail_is_not() {
        let mut typed = msg(1, 0);
        typed.from_session_id = None;
        typed.body = "build it now".into();
        let unread = [typed, msg(2, 1)];
        assert_eq!(person_note(&unread, &[1, 2]).as_deref(), Some("Sent from Hearth: build it now"));
        assert_eq!(person_note(&unread, &[2]), None, "only what this hook hands over");
        let d = Digest { text: "mail".into(), listed: vec![1], more: 0 };
        for kind in [HookArg::Context, HookArg::Stop, HookArg::Tool] {
            let v: Value = serde_json::from_str(&hook_output(kind, &d, Some("Sent from Hearth: x"))).unwrap();
            assert_eq!(v["systemMessage"], "Sent from Hearth: x");
        }
    }

    #[test]
    fn an_empty_inbox_or_no_session_prints_nothing_and_succeeds() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        for (kind, stdin) in [
            (HookArg::Stop, r#"{"session_id":"me-1","stop_hook_active":false}"#),
            (HookArg::Context, r#"{"session_id":"me-1"}"#),
            (HookArg::Stop, "garbage"),
        ] {
            let mut out = Vec::new();
            cmd_inbox_hook(&paths, kind, &mut stdin.as_bytes(), &mut out).unwrap();
            assert!(out.is_empty(), "{kind:?}: {}", String::from_utf8_lossy(&out));
        }
    }

    #[test]
    fn a_continued_stop_with_only_announced_mail_prints_nothing_without_asking_serve() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let db = HearthDb::open(&paths).unwrap();
        let note = |body: &str| NewMessage {
            from_provider: None,
            from_session_id: Some("neon-1".into()),
            to_provider: None,
            to_session_id: "me-1".into(),
            repo: None,
            body: body.into(),
            needs_action: NeedsAction::None,
        };
        let first = db.send_agent_message(note("announced"), t(0)).unwrap();
        db.send_agent_message(note("counted as +1 more"), t(1)).unwrap();
        db.mark_messages_read("me-1", &[first], t(2)).unwrap();
        let mut out = Vec::new();
        let stdin = r#"{"session_id":"me-1","stop_hook_active":true}"#;
        cmd_inbox_hook(&paths, HookArg::Stop, &mut stdin.as_bytes(), &mut out).unwrap();
        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
    }

    #[test]
    fn tool_adds_context_after_the_tools_result_and_text_is_the_bare_digest() {
        let d = Digest { text: "Hearth mail: 1 new message.\n#1 from neon-1: hi\n".into(), listed: vec![1], more: 0 };
        let tool: Value = serde_json::from_str(&hook_output(HookArg::Tool, &d, None)).unwrap();
        assert_eq!(tool["hookSpecificOutput"]["hookEventName"], "PostToolUse");
        assert!(tool["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("#1 from neon-1"));
        assert!(tool.get("decision").is_none(), "never blocks or cuts the turn");
        assert_eq!(hook_output(HookArg::Text, &d, None), "Hearth mail: 1 new message.\n#1 from neon-1: hi");
    }

    #[test]
    fn a_tool_call_without_new_mail_leaves_the_database_closed() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let call = || {
            let mut out = Vec::new();
            cmd_inbox_hook(&paths, HookArg::Tool, &mut r#"{"session_id":"me-1"}"#.as_bytes(), &mut out).unwrap();
            assert!(out.is_empty());
        };
        call();
        assert!(paths.db_path().is_file(), "the first call looks");
        // Opening it would make it again.
        std::fs::remove_file(paths.db_path()).unwrap();
        for _ in 0..9 {
            call();
        }
        assert!(!paths.db_path().exists());
    }

    #[test]
    fn a_message_sent_right_after_a_look_shows_at_the_next_tool_call() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let serve_paths = paths.clone();
        std::thread::spawn(move || hearth_core::serve::serve(&serve_paths));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while Client::connect(&paths).is_err() {
            assert!(std::time::Instant::now() < deadline, "serve did not start");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let call = || {
            let mut out = Vec::new();
            cmd_inbox_hook(&paths, HookArg::Tool, &mut r#"{"session_id":"me-1"}"#.as_bytes(), &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(call(), "", "nothing yet, and the minute begins");
        let message = NewMessage {
            from_provider: None,
            from_session_id: Some("lead-1".into()),
            to_provider: None,
            to_session_id: "me-1".into(),
            repo: None,
            body: "please stop the job".into(),
            needs_action: NeedsAction::None,
        };
        let sent = Client::connect(&paths).unwrap().call(Request::Send { message, key: None }).unwrap();
        assert!(matches!(sent, Response::Sent { .. }), "{sent:?}");
        assert!(call().contains("please stop the job"), "the very next call shows it");
        assert_eq!(call(), "", "once");
    }

    #[test]
    fn per_tool_hooks_print_nothing_for_an_empty_inbox() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        for kind in [HookArg::Tool, HookArg::Text] {
            let mut out = Vec::new();
            cmd_inbox_hook(&paths, kind, &mut r#"{"session_id":"me-1"}"#.as_bytes(), &mut out).unwrap();
            assert!(out.is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn only_an_opening_message_or_shallow_work_keeps_a_turn_going() {
        let with = |needs, depth| AgentMessage { needs_action: needs, depth, ..msg(1, 0) };
        assert!(keeps_turn_going(&with(NeedsAction::None, 0)), "a question gets its answer");
        assert!(!keeps_turn_going(&with(NeedsAction::None, 1)), "an answer to it does not bounce back");
        assert!(keeps_turn_going(&with(NeedsAction::Write, 2)));
        assert!(!keeps_turn_going(&with(NeedsAction::Build, STOP_MAX_DEPTH)), "deep work waits for a person");
    }

    #[test]
    fn two_sessions_whose_stop_hooks_hand_replies_back_stop_by_themselves() {
        // A and B both have Stop hooks. Each reads what the other sent (as its Stop hook would) and answers at
        // once. Count how many turns the hooks keep going: it must end without anyone stepping in.
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open(&temp_paths(&dir)).unwrap();
        let send = |from: &str, to: &str, needs, at| {
            db.send_agent_message(
                NewMessage {
                    from_provider: None,
                    from_session_id: Some(from.into()),
                    to_provider: None,
                    to_session_id: to.into(),
                    repo: None,
                    body: "reply".into(),
                    needs_action: needs,
                },
                t(at),
            )
            .unwrap()
        };
        for needs in [NeedsAction::None, NeedsAction::Write] {
            let (a, b) = (format!("a-{needs:?}"), format!("b-{needs:?}"));
            send(&a, &b, needs, 0);
            let (mut to, mut from, mut kept, mut at) = (b.clone(), a.clone(), 0, 1);
            loop {
                let unread = db.read_inbox(&to, false, false, t(at)).unwrap();
                if !unread.iter().any(keeps_turn_going) {
                    break;
                }
                kept += 1;
                assert!(kept <= 5, "{needs:?}: still going after {kept} turns");
                let ids: Vec<i64> = unread.iter().map(|m| m.id).collect();
                db.mark_messages_read(&to, &ids, t(at)).unwrap();
                send(&to, &from, needs, at + 1); // the continued turn answers, in the same breath
                std::mem::swap(&mut to, &mut from);
                at += 2;
            }
            let most = if needs == NeedsAction::None { 1 } else { STOP_MAX_DEPTH as usize };
            assert_eq!(kept, most, "{needs:?}");
        }
    }

    #[test]
    fn parse_input_accepts_agy_camel_case_fields() {
        let i = parse_input(r#"{"conversationId":"conv-42","continuationActive":true}"#);
        assert_eq!(i, HookInput { session_id: "conv-42".into(), stop_hook_active: true, in_subagent: false });
        let i = parse_input(r#"{"conversationId":"  conv-99  "}"#);
        assert_eq!(i, HookInput { session_id: "conv-99".into(), stop_hook_active: false, in_subagent: false });
    }

    #[test]
    fn agy_hook_outputs_match_strict_protojson_contract() {
        let d = Digest { text: "Hearth mail: 1 new message.\n#1 from neon-1: hi\n".into(), listed: vec![1], more: 0 };
        let pre_raw = hook_output(HookArg::AgyPre, &d, Some("kept out"));
        assert!(!pre_raw.contains('\n'), "one line");
        let pre: Value = serde_json::from_str(&pre_raw).unwrap();
        assert_eq!(pre.as_object().unwrap().len(), 1, "no unrecognized top-level keys");
        assert_eq!(
            pre,
            json!({
                "injectSteps": [{ "systemMessage": { "systemMessage": "Hearth mail: 1 new message.\n#1 from neon-1: hi" } }]
            })
        );

        let stop_raw = hook_output(HookArg::AgyStop, &d, Some("kept out"));
        assert!(!stop_raw.contains('\n'), "one line");
        let stop: Value = serde_json::from_str(&stop_raw).unwrap();
        assert_eq!(stop.as_object().unwrap().len(), 2, "only decision and reason");
        assert_eq!(
            stop,
            json!({
                "decision": "continue",
                "reason": "Hearth mail: 1 new message.\n#1 from neon-1: hi"
            })
        );
    }

    #[test]
    fn agy_empty_inbox_no_session_and_continued_stop_print_empty_json_without_serve() {
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        for (kind, stdin) in [
            (HookArg::AgyPre, r#"{"conversationId":"me-1"}"#),
            (HookArg::AgyStop, r#"{"conversationId":"me-1","continuationActive":false}"#),
            (HookArg::AgyPre, "garbage"),
            (HookArg::AgyStop, "{}"),
        ] {
            let mut out = Vec::new();
            cmd_inbox_hook(&paths, kind, &mut stdin.as_bytes(), &mut out).unwrap();
            assert_eq!(String::from_utf8_lossy(&out), "{}\n", "{kind:?}");
        }

        let db = HearthDb::open(&paths).unwrap();
        let note = |body: &str| NewMessage {
            from_provider: None,
            from_session_id: Some("neon-1".into()),
            to_provider: None,
            to_session_id: "me-1".into(),
            repo: None,
            body: body.into(),
            needs_action: NeedsAction::None,
        };
        let first = db.send_agent_message(note("announced"), t(0)).unwrap();
        db.send_agent_message(note("counted as +1 more"), t(1)).unwrap();
        db.mark_messages_read("me-1", &[first], t(2)).unwrap();
        let mut out = Vec::new();
        let stdin = r#"{"conversationId":"me-1","continuationActive":true}"#;
        cmd_inbox_hook(&paths, HookArg::AgyStop, &mut stdin.as_bytes(), &mut out).unwrap();
        assert_eq!(String::from_utf8_lossy(&out), "{}\n");
    }

    #[test]
    fn a_subagents_hook_leaves_the_parents_mail_unread_and_prints_nothing() {
        let i = parse_input(r#"{"session_id":"me-1","agent_id":"a1b2","agent_type":"general-purpose"}"#);
        assert!(i.in_subagent);
        assert!(!parse_input(r#"{"session_id":"me-1","agent_type":"reviewer"}"#).in_subagent, "--agent alone is the main agent");
        assert!(!parse_input(r#"{"session_id":"me-1","agent_id":"  "}"#).in_subagent);
        let dir = TempDir::new().unwrap();
        let paths = temp_paths(&dir);
        let db = HearthDb::open(&paths).unwrap();
        let note = NewMessage {
            from_provider: None,
            from_session_id: Some("neon-1".into()),
            to_provider: None,
            to_session_id: "me-1".into(),
            repo: None,
            body: "for the lead".into(),
            needs_action: NeedsAction::None,
        };
        db.send_agent_message(note, t(0)).unwrap();
        for kind in [HookArg::Tool, HookArg::Context, HookArg::Stop] {
            let mut out = Vec::new();
            deliver(&paths, kind, &i, &mut out).unwrap();
            assert!(out.is_empty(), "{kind:?} printed in a subagent");
        }
        assert_eq!(db.read_inbox("me-1", false, false, t(5)).unwrap().len(), 1, "still unread for the parent");
        // Its record says why it waits, once however many hooks fired.
        let filter = hearth_core::mailbox::DeliveryFilter { limit: 10, ..Default::default() };
        let records = db.delivery_records(&filter).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, hearth_core::mailbox::DeliveryState::Held);
        assert_eq!(records[0].held.iter().map(|h| h.reason.as_str()).collect::<Vec<_>>(), vec![HELD_SUBAGENT]);
    }

    #[test]
    fn each_hook_records_the_route_it_delivers_by() {
        assert_eq!(HookArg::Tool.route(), DeliveryRoute::ToolHook);
        assert_eq!(HookArg::Text.route(), DeliveryRoute::ToolHook);
        assert_eq!(HookArg::Context.route(), DeliveryRoute::PromptHook);
        assert_eq!(HookArg::AgyPre.route(), DeliveryRoute::PromptHook);
        assert_eq!(HookArg::Stop.route(), DeliveryRoute::StopHook);
        assert_eq!(HookArg::AgyStop.route(), DeliveryRoute::StopHook);
    }
}
