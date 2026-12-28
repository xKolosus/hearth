//! `hearth_wait`: an agent waits for time to pass, for a job to end, or for a message, whichever is first, instead of
//! sleeping. The same loop as `hearth wait`. A wait runs on a thread of its own (see `server::process_stream`), so the
//! other tools answer meanwhile, and one that the client calls off ends without marking any mail read.

use crate::anvil_tools::{fetch_inbox_bounded, holds_slot, opt_u32};
use crate::identity;
use crate::server::{opt_str, tool_result};
use hearth_core::anvil::SlotState;
use hearth_core::serve::{
    wait_for, KeptClient, SlotEvent, SlotView, SlotWait, WaitEnd, WaitPlan, WAIT_PAUSE,
};
use hearth_core::HearthPaths;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const WAIT_TOOL: &str = "hearth_wait";
/// A wait holds up the whole chat, the person's messages too, so it is short; a longer one goes to the background.
const LONGEST_MINUTES: u32 = 2;

pub fn tool_def() -> Value {
    json!({
        "name": WAIT_TOOL,
        "description": "Wait for a message to you (returned, marked read), for Anvil slot `slot` to end (your own in line: to start), or for `minutes`, whichever is first; never sleep. It holds up your chat: what the person writes waits too. If you can run a shell command in the background and are told when it ends, run `hearth wait 30m` there instead (`--slot <n>` for a job; outside Claude Code add `--session <your session id>`).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "minutes": { "type": "integer", "minimum": 1, "maximum": LONGEST_MINUTES, "description": "Default 2." },
                "slot": { "type": "integer" },
                "until": { "type": "string", "enum": ["started", "ended"] },
                "session_id": { "type": "string", "description": identity::SESSION_ID }
            }
        }
    })
}

/// Runs the tool; `None` if `name` is not it.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>, stopped: &dyn Fn() -> bool) -> Option<Value> {
    if name != WAIT_TOOL {
        return None;
    }
    Some(match wait(paths, args, Duration::from_secs(60), stopped) {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    })
}

/// `minute` is how long one is: tests shorten it.
pub(crate) fn wait(
    paths: &HearthPaths,
    args: &Map<String, Value>,
    minute: Duration,
    stopped: &dyn Fn() -> bool,
) -> Result<String, String> {
    let minutes_given = args.get("minutes").is_some_and(|v| !v.is_null());
    let minutes = opt_u32(args, "minutes")?.unwrap_or(LONGEST_MINUTES).clamp(1, LONGEST_MINUTES);
    let slot = opt_u32(args, "slot")?.map(u64::from);
    let until = match opt_str(args, "until")? {
        None => None,
        Some("ended") => Some(SlotEvent::Ended),
        Some("started") => Some(SlotEvent::Started),
        Some(other) => return Err(format!("Invalid until '{other}': expected started or ended.")),
    };
    let session = match opt_str(args, "session_id")? {
        None => identity::bind(paths, None).ok(),
        Some(named) => {
            let me = identity::bind(paths, Some(named))?;
            if me != named {
                return Err(format!("This Hearth server speaks for session {me}; it cannot wait for {named}'s mail."));
            }
            Some(me)
        }
    };
    let session = session.as_deref();

    // Fail fast instead of sleeping when nothing can wake this wait.
    if session.is_none() && slot.is_none() && !minutes_given {
        return Err(
            "Nothing to wait for: pass session_id (for mail), slot (for a job), or minutes (for a timed wait)."
                .into(),
        );
    }

    // Register before entering the wait loop so a wrong/stolen session_id fails immediately instead of looping on unread mail.
    if session.is_some() {
        identity::ensure_registered(paths, None)?;
    }

    // A slot held by this server only ends when this agent calls `hearth_release_slot`.
    if let Some(id) = slot.filter(|&id| holds_slot(id)) {
        if until == Some(SlotEvent::Ended) {
            return Err(format!(
                "Slot {id} is held by you and only ends when you call hearth_release_slot — do not wait for it to end."
            ));
        }
    }

    let mut client = KeptClient::new(paths);
    let until = match (until, slot) {
        (Some(until), _) => until,
        (None, Some(id)) if holds_slot(id) => SlotEvent::Started,
        _ => SlotEvent::Ended,
    };
    let mut last: Option<SlotView> = None;
    let plan = WaitPlan {
        limit: Some(minute * minutes),
        slot: slot.map(|id| SlotWait { id, until, keep_lease: false }),
        session,
        pause: WAIT_PAUSE.min(minute),
    };
    let end = wait_for(
        &mut |req| client.call(req),
        &plan,
        &mut |view| {
            last = Some(view.clone());
            Ok(())
        },
        stopped,
    )?;
    let still = last.as_ref().map_or(String::new(), |v| format!("; slot {} is still {}", v.slot.id, v.slot.state.as_str()));
    match end {
        WaitEnd::Slot(view) => Ok(match (&view.slot.failed, view.slot.state) {
            (Some(reason), _) => format!("Slot {} failed: {reason}", view.slot.id),
            (None, SlotState::Running) => format!("Slot {} started.", view.slot.id),
            (None, SlotState::Expired) => {
                format!("Slot {} expired. Request a new slot or use `hearth run` in a shell.", view.slot.id)
            }
            (None, state) => format!("Slot {} {}.", view.slot.id, state.as_str()),
        }),
        WaitEnd::SlotGone(id) => Ok(format!("Slot {id} ended.")),
        WaitEnd::TimeUp => {
            let deaf = if session.is_none() {
                " (Hearth does not know your session_id yet, so no message could end this.)".to_string()
            } else {
                let running = hearth_core::hand_over::active_for_asker(paths, session.unwrap_or_default());
                if running.is_empty() {
                    String::new()
                } else {
                    format!(" ({} hand-over(s) still running.)", running.len())
                }
            };
            let longer = " For a longer wait run `hearth wait 30m` in the background, or end your turn.";
            Ok(format!("{minutes} min passed{still}.{deaf}{longer}"))
        }
        // Called off just now: the mail stays unread.
        WaitEnd::Mail if stopped() => Err("The wait was called off.".into()),
        WaitEnd::Mail => Ok(format!("A message came{still}.\n{}", read_mail(paths, session.unwrap_or_default())?)),
        WaitEnd::Stopped => Err("The wait was called off.".into()),
    }
}

fn read_mail(paths: &HearthPaths, session: &str) -> Result<String, String> {
    match fetch_inbox_bounded(paths, session, false, false, false)? {
        Some(text) => Ok(text),
        None => Ok("It was shown to you meanwhile.".into()),
    }
}

/// The waits going on, by the id of the request that started each, so the client can call one off.
#[derive(Default)]
pub struct Waits(Mutex<HashMap<String, Arc<AtomicBool>>>);

impl Waits {
    /// Whether `request` is a call of this tool.
    pub fn starts_one(request: &Value) -> bool {
        request["method"] == "tools/call" && request["params"]["name"] == WAIT_TOOL && request.get("id").is_some()
    }

    /// Notes a wait; the flag says when it was called off.
    pub fn begin(&self, request_id: &Value) -> Arc<AtomicBool> {
        let off = Arc::new(AtomicBool::new(false));
        self.each(|waits| waits.insert(request_id.to_string(), Arc::clone(&off)));
        off
    }

    pub fn end(&self, request_id: &Value) {
        self.each(|waits| waits.remove(&request_id.to_string()));
    }

    /// Calls a wait off when `message` is the client's word that it no longer wants the answer.
    pub fn heed(&self, message: &Value) {
        if message["method"] == "notifications/cancelled" {
            let id = message["params"]["requestId"].to_string();
            self.each(|waits| {
                if let Some(off) = waits.get(&id) {
                    off.store(true, Ordering::SeqCst);
                }
            });
        }
    }

    /// Calls every wait off: the client is gone.
    pub fn end_all(&self) {
        self.each(|waits| waits.values().for_each(|off| off.store(true, Ordering::SeqCst)));
    }

    fn each<T>(&self, act: impl FnOnce(&mut HashMap<String, Arc<AtomicBool>>) -> T) -> T {
        act(&mut self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn paths(dir: &TempDir) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn a_wait_for_time_alone_needs_no_serve_and_says_no_message_could_end_it() {
        let dir = TempDir::new().unwrap();
        let text = wait(&paths(&dir), &args(json!({ "minutes": 1 })), Duration::from_millis(5), &|| false).unwrap();
        assert!(text.starts_with("1 min passed.") && text.contains("does not know your session_id"), "{text}");
        assert!(!dir.path().join("state").exists());
        let text = wait(&paths(&dir), &args(json!({ "minutes": 500 })), Duration::from_millis(1), &|| false).unwrap();
        assert!(text.starts_with("2 min passed") && text.contains("in the background"), "two at most: {text}");
        assert!(wait(&paths(&dir), &args(json!({ "until": "soon" })), Duration::ZERO, &|| false).is_err());
    }

    #[test]
    fn a_wait_is_called_off_by_its_request_id_or_with_all_the_others() {
        let waits = Waits::default();
        let (one, two) = (waits.begin(&json!(7)), waits.begin(&json!("seven")));
        let off = |flag: &Arc<AtomicBool>| flag.load(Ordering::SeqCst);
        waits.heed(&json!({ "method": "notifications/initialized", "params": { "requestId": 7 } }));
        waits.heed(&json!({ "method": "notifications/cancelled", "params": { "requestId": 8 } }));
        assert!(!off(&one) && !off(&two));
        waits.heed(&json!({ "method": "notifications/cancelled", "params": { "requestId": 7 } }));
        assert!(off(&one) && !off(&two));
        waits.end(&json!(7));
        waits.end_all();
        assert!(off(&two));
        let dir = TempDir::new().unwrap();
        let ended = wait(&paths(&dir), &args(json!({ "minutes": 1 })), Duration::from_secs(60), &|| off(&one));
        assert_eq!(ended, Err("The wait was called off.".into()));
        // No session, no slot, and no explicit minutes fails immediately instead of waiting.
        let empty = wait(&paths(&dir), &args(json!({})), Duration::from_secs(60), &|| false);
        assert!(empty.unwrap_err().contains("Nothing to wait for"));
    }

    #[test]
    fn the_tools_text_stays_small() {
        let chars = tool_def().to_string().chars().count();
        assert!(chars < 850, "every conversation carries it: {chars} characters");
    }

    #[test]
    fn it_says_how_to_wait_without_holding_up_the_chat() {
        let def = tool_def().to_string();
        assert!(def.contains("in the background") && def.contains("run `hearth wait 30m` there"), "{def}");
        // Only Claude Code names its session to the commands it runs.
        assert!(def.contains("outside Claude Code add `--session <your session id>`"), "{def}");
    }
}
