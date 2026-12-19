//! `hearth inbox --hook=stop|context|agy-pre|agy-stop`: mail reaches a live Claude Code or Antigravity (`agy`)
//! session without a new turn. Stdin accepts both Claude Code (`session_id`, `stop_hook_active`) and `agy`
//! (`conversationId`, `continuationActive`):
//! - `stop` (Claude Code Stop) prints `{"decision":"block","reason":<digest>}`.
//! - `context` (Claude Code UserPromptSubmit) adds the digest to the prompt Cosmin just typed.
//! - `agy-pre` (`agy` PreInvocation) prints `{"injectSteps":[{"systemMessage":{"systemMessage":<digest>}}]}`.
//! - `agy-stop` (`agy` Stop) prints `{"decision":"continue","reason":<digest>}`.
//!
//! For both Stop hooks, when `stop_hook_active` / `continuationActive` is true only mail newer than the last
//! delivery blocks, so the agent cannot loop. An empty inbox costs no serve call: Claude Code prints nothing,
//! while `agy` prints `{}` for its strict protojson parser. A hook never fails the session: errors go to stderr
//! and the exit code stays 0.

use chrono::{DateTime, Utc};
use clap::ValueEnum;
use hearth_core::mailbox::{build_digest, AgentMessage, Digest};
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthDb, HearthPaths};
use serde_json::{json, Value};
use std::io::{Read, Write};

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
}

impl HookArg {
    fn is_stop(self) -> bool {
        matches!(self, Self::Stop | Self::AgyStop)
    }

    fn is_agy(self) -> bool {
        matches!(self, Self::AgyPre | Self::AgyStop)
    }
}

/// What the hook reads from its stdin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookInput {
    pub session_id: String,
    pub stop_hook_active: bool,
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

/// The one JSON line the hook prints (Claude Code's hook output or `agy`'s strict protojson contract).
pub fn hook_output(kind: HookArg, digest: &Digest) -> String {
    let text = digest.text.trim_end();
    let line = match kind {
        HookArg::Stop => json!({ "decision": "block", "reason": text }),
        HookArg::Context => json!({
            "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": text }
        }),
        HookArg::AgyPre => json!({
            "injectSteps": [{ "systemMessage": { "systemMessage": text } }]
        }),
        HookArg::AgyStop => json!({ "decision": "continue", "reason": text }),
    };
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

fn deliver(paths: &HearthPaths, kind: HookArg, input: &HookInput, out: &mut impl Write) -> Result<(), String> {
    let session = input.session_id.as_str();
    if session.is_empty() {
        return write_empty(kind, out);
    }
    // A peek straight from hearth.db: an empty inbox costs no serve start and no tokens.
    let db = HearthDb::open(paths)?;
    let unread = db.read_inbox(session, false, false, Utc::now())?;
    if kind.is_stop() && !stop_may_block(input.stop_hook_active, &unread, db.last_delivery_at(session)?) {
        return write_empty(kind, out);
    }
    let Some(digest) = build_digest(session, &unread) else { return write_empty(kind, out) };
    // Marked read through serve, the one writer, before it is printed: what the agent is shown counts as delivered.
    // No session key: the hook runs from the agent's own harness, which names its session on stdin.
    let mark = Request::MarkRead { session: session.to_string(), ids: digest.listed.clone(), key: None };
    match Client::connect_or_start(paths)?.call(mark)? {
        Response::Ok => {}
        Response::Error { message } => return Err(message),
        other => return Err(format!("unexpected reply: {other:?}")),
    }
    writeln!(out, "{}", hook_output(kind, &digest)).map_err(|e| e.to_string())
}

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
        }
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
        assert_eq!(i, HookInput { session_id: "abc-1".into(), stop_hook_active: true });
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
        let stop: Value = serde_json::from_str(&hook_output(HookArg::Stop, &d)).unwrap();
        assert_eq!(stop["decision"], "block");
        assert_eq!(stop["reason"], "Hearth mail: 1 new message.\n#1 from neon-1: hi");
        let ctx: Value = serde_json::from_str(&hook_output(HookArg::Context, &d)).unwrap();
        assert_eq!(ctx["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        assert!(ctx["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("#1 from neon-1"));
        assert!(!hook_output(HookArg::Stop, &d).contains('\n'), "one line");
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
    fn parse_input_accepts_agy_camel_case_fields() {
        let i = parse_input(r#"{"conversationId":"conv-42","continuationActive":true}"#);
        assert_eq!(i, HookInput { session_id: "conv-42".into(), stop_hook_active: true });
        let i = parse_input(r#"{"conversationId":"  conv-99  "}"#);
        assert_eq!(i, HookInput { session_id: "conv-99".into(), stop_hook_active: false });
    }

    #[test]
    fn agy_hook_outputs_match_strict_protojson_contract() {
        let d = Digest { text: "Hearth mail: 1 new message.\n#1 from neon-1: hi\n".into(), listed: vec![1], more: 0 };
        let pre_raw = hook_output(HookArg::AgyPre, &d);
        assert!(!pre_raw.contains('\n'), "one line");
        let pre: Value = serde_json::from_str(&pre_raw).unwrap();
        assert_eq!(pre.as_object().unwrap().len(), 1, "no unrecognized top-level keys");
        assert_eq!(
            pre,
            json!({
                "injectSteps": [{ "systemMessage": { "systemMessage": "Hearth mail: 1 new message.\n#1 from neon-1: hi" } }]
            })
        );

        let stop_raw = hook_output(HookArg::AgyStop, &d);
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
}
