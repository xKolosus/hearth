//! Claude Code's program while it runs: one that a holder started stays for the next message, which then begins at once
//! (17 ms against half a second, or seconds with MCP servers; measured with 2.1.354 on 27 Dec 2026). While it waits it asks
//! the provider for nothing. Which program may stay, and which turn may use it, is decided here by what the turn was and
//! what it did; `holder::warm` decides by the PC. Antigravity's stays the same way ([`LiveProcess`]; `crate::acp`).

use super::{asking_cli_args, from_phone, is_slash_command, RunRequest, HAND_OVER_TAG};
use crate::acp::LiveAcp;
use crate::model::Provider;
use crate::run_control::ProcessTree;
use crate::run_mode::RunMode;
use crate::session_guard::SessionLock;
use crate::stderr_tail::Tail;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::ChildStdin;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long a program that is told to leave may take to end by itself: it runs the person's `SessionEnd` hooks then.
const LEAVE_WITHIN: Duration = Duration::from_secs(2);

/// Tools that leave something running, or change how the program works from then on.
const LASTING_TOOLS: [&str; 7] =
    ["EnterPlanMode", "ExitPlanMode", "CronCreate", "ScheduleWakeup", "Monitor", "EnterWorktree", "ExitWorktree"];

/// What comes to whoever listens to the program.
pub(crate) enum FromCli {
    Line(String),
    /// Nothing from the program: an order for its holder lies ready.
    Ring,
    /// Its output has ended.
    Ended,
}

/// What a program was started with, but for the conversation it resumes. A turn that would start one with anything else
/// (another model, mode or folder, a phone's turn) does not use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Key {
    provider: Provider,
    bin: String,
    /// For Antigravity, which is told once it runs, what it is set to.
    args: Vec<String>,
    cwd: Option<PathBuf>,
    /// A phone's turn is asked about more. The arguments say so too; this holds whatever becomes of them.
    from_phone: bool,
}

impl Key {
    pub(crate) fn of(req: &RunRequest, bin: &str) -> Key {
        let args = if req.provider == Provider::Google {
            let wish = |name: &str, wish: &Option<String>| format!("{name}={}", wish.as_deref().unwrap_or_default().trim());
            vec![wish("model", &req.model), wish("effort", &req.effort), format!("mode={:?}", req.mode)]
        } else {
            asking_cli_args(&RunRequest { session_id: None, ..req.clone() })
        };
        Key { provider: req.provider, bin: bin.to_string(), args, cwd: folder_of(req), from_phone: from_phone(req) }
    }

    pub(crate) fn cwd(&self) -> Option<&PathBuf> {
        self.cwd.as_ref()
    }
}

/// The folder a run's program starts in; one that is not there is left out.
pub(super) fn folder_of(req: &RunRequest) -> Option<PathBuf> {
    req.cwd.clone().filter(|dir| dir.is_dir())
}

/// Whether a turn like this one may leave its program for the next, or use one that waits.
pub(crate) fn suits(req: &RunRequest, can_answer: bool) -> bool {
    let mode_suits = match req.provider {
        Provider::Anthropic => req.mode != RunMode::Plan,
        Provider::Google => req.mode == RunMode::Default,
        _ => false,
    };
    mode_suits
        && can_answer
        && req.tag.as_deref() != Some(HAND_OVER_TAG)
        && !req.skip_permissions
        // A command may change the program itself: its model, its mode, its conversation.
        && !is_slash_command(&req.prompt)
}

/// How a program said it began a turn: its `init` record.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Init {
    mode: Option<String>,
    model: Option<String>,
    session: String,
}

impl Init {
    fn read(line: &str) -> Option<Init> {
        if !line.contains("\"init\"") {
            return None;
        }
        let v: Value = serde_json::from_str(line.trim()).ok()?;
        (v["type"] == "system" && v["subtype"] == "init").then(|| Init {
            mode: v["permissionMode"].as_str().map(str::to_string),
            model: v["model"].as_str().map(str::to_string),
            session: v["session_id"].as_str().unwrap_or_default().to_string(),
        })
    }
}

/// What a run keeps of its program beside the process and its input, which the run's control has.
pub(super) struct Wire {
    pub(super) from: Receiver<FromCli>,
    bell: Sender<FromCli>,
    pub(super) stderr: Option<JoinHandle<Tail>>,
    /// `None`: nothing keeps this program.
    key: Option<Key>,
    has_note_hook: bool,
    init: Option<Init>,
}

impl Wire {
    /// Reads `stdout` on a thread of its own, so that its holder can wait for a line and for an order at once.
    pub(super) fn new(stdout: impl Read + Send + 'static, stderr: Option<JoinHandle<Tail>>, key: Option<Key>, has_note_hook: bool) -> Wire {
        let (bell, from) = channel();
        let tx = bell.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(FromCli::Line(line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(FromCli::Ended);
        });
        Wire { from, bell, stderr, key, has_note_hook, init: None }
    }
}

/// Watches a turn: whether it began as the program's first one did, and whether it did what would go on after it.
pub(super) struct Watch {
    init: Option<Init>,
    /// The program had a turn before this one: until it has said how it begins this one, it may do nothing.
    again: bool,
    begun: bool,
    lasting: bool,
    /// The mode the person gave it in this turn.
    told_mode: Option<String>,
}

impl Watch {
    pub(super) fn new(wire: &Wire) -> Watch {
        Watch { init: wire.init.clone(), again: wire.init.is_some(), begun: false, lasting: false, told_mode: None }
    }

    /// The person gave it this mode and it took it. It goes on in it, and does not stay.
    pub(super) fn told_mode(&mut self, mode: String) {
        self.told_mode = Some(mode);
        self.lasting = true;
    }

    /// Takes in one line; false when the program must be ended: it goes on with another permission mode or conversation
    /// than it had, begins the turn with another model, or acts before it said with which.
    pub(super) fn see(&mut self, line: &str) -> bool {
        if let Some(init) = Init::read(line) {
            let begins = !std::mem::replace(&mut self.begun, true);
            let first = self.init.get_or_insert_with(|| init.clone());
            let same = *first == init;
            // Later in the turn the person may have asked for another model or mode. It then does what it was told, and does
            // not stay.
            let mode_fine = init.mode == first.mode || (self.told_mode.is_some() && init.mode == self.told_mode);
            let asked_for = !begins && mode_fine && Init { model: first.model.clone(), mode: first.mode.clone(), ..init } == *first;
            self.lasting |= !same;
            return same || asked_for || !self.again;
        }
        self.lasting |= uses_lasting_tool(line);
        self.begun || !self.again || !acts(line)
    }

    /// Whether the program may stay after the turn that `result` ends.
    pub(super) fn may_stay(&self, result: &str, session: &str) -> bool {
        let ended_well = serde_json::from_str::<Value>(result.trim())
            .is_ok_and(|v| v["type"] == "result" && v["subtype"] == "success" && v["is_error"] != true);
        let known = self.init.as_ref().is_some_and(|i| i.mode.is_some() && i.session == session);
        ended_well && known && self.begun && !self.lasting
    }
}

/// A line that shows the program at work.
fn acts(line: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return false };
    v["type"] == "assistant" || v["type"] == "stream_event" || (v["type"] == "control_request" && v["request"]["subtype"] == "can_use_tool")
}

fn uses_lasting_tool(line: &str) -> bool {
    if !LASTING_TOOLS.iter().any(|t| line.contains(t)) {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return false };
    let lasting = |name: &Value| name.as_str().is_some_and(|n| LASTING_TOOLS.contains(&n));
    let called = v["message"]["content"].as_array().into_iter().flatten().any(|c| c["type"] == "tool_use" && lasting(&c["name"]));
    called || lasting(&v["event"]["content_block"]["name"]) || lasting(&v["request"]["tool_name"])
}

/// A line that a program which only waits does not write.
fn stirs(line: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return false };
    match v["type"].as_str() {
        Some("assistant" | "stream_event" | "control_request" | "result") => true,
        Some("system") if v["subtype"] == "init" => true,
        Some("system") if v["subtype"] == "background_tasks_changed" => v["tasks"].as_array().is_some_and(|t| !t.is_empty()),
        _ => false,
    }
}

/// A program between two turns. Dropped, it ends with all it started.
pub(crate) struct LiveCli {
    tree: ProcessTree,
    stdin: ChildStdin,
    wire: Wire,
}

/// Either assistant's program between two turns. Dropped, it ends with all it started.
pub(crate) enum LiveProcess {
    Claude(LiveCli),
    Agy(LiveAcp),
}

impl LiveProcess {
    pub(crate) fn provider(&self) -> Provider {
        match self {
            LiveProcess::Claude(_) => Provider::Anthropic,
            LiveProcess::Agy(_) => Provider::Google,
        }
    }

    /// The conversation it is in.
    pub(crate) fn session(&self) -> &str {
        match self {
            LiveProcess::Claude(cli) => cli.session(),
            LiveProcess::Agy(acp) => acp.session(),
        }
    }

    pub(crate) fn pid(&self) -> u32 {
        match self {
            LiveProcess::Claude(cli) => cli.pid(),
            LiveProcess::Agy(acp) => acp.pid(),
        }
    }

    pub(crate) fn was_started_as(&self, key: &Key) -> bool {
        match self {
            LiveProcess::Claude(cli) => cli.was_started_as(key),
            LiveProcess::Agy(acp) => acp.was_started_as(key),
        }
    }

    pub(crate) fn cwd(&self) -> Option<&PathBuf> {
        match self {
            LiveProcess::Claude(cli) => cli.cwd(),
            LiveProcess::Agy(acp) => acp.cwd(),
        }
    }

    /// Whether it asks for the note with each message; one that does not cannot be told. Only Claude Code does.
    pub(crate) fn has_note_hook(&self) -> bool {
        matches!(self, LiveProcess::Claude(cli) if cli.has_note_hook())
    }

    /// To call it ends a [`LiveProcess::waits`].
    pub(crate) fn bell(&self) -> Box<dyn Fn() + Send + Sync> {
        match self {
            LiveProcess::Claude(cli) => {
                let bell = cli.bell();
                Box::new(move || drop(bell.send(FromCli::Ring)))
            }
            LiveProcess::Agy(acp) => acp.bell(),
        }
    }

    /// Waits up to `within` for a line or a ring; false when it has ended or begun something by itself.
    pub(crate) fn waits(&self, within: Duration) -> bool {
        match self {
            LiveProcess::Claude(cli) => cli.waits(within),
            LiveProcess::Agy(acp) => acp.waits(within),
        }
    }

    /// The same for all that lies ready now.
    pub(crate) fn waited(&self) -> bool {
        match self {
            LiveProcess::Claude(cli) => cli.waited(),
            LiveProcess::Agy(acp) => acp.waited(),
        }
    }
}

/// A program that waits and its conversation's lock, which nobody else may take meanwhile. The program goes first.
pub(crate) struct Kept {
    pub(crate) cli: LiveProcess,
    pub(crate) lock: SessionLock,
}

impl LiveCli {
    pub(super) fn rests((tree, stdin): (ProcessTree, ChildStdin), wire: Wire, watch: Watch) -> LiveCli {
        LiveCli { tree, stdin, wire: Wire { init: watch.init, ..wire } }
    }

    pub(super) fn wakes(self) -> (ProcessTree, ChildStdin, Wire) {
        (self.tree, self.stdin, self.wire)
    }

    /// The conversation it is in.
    fn session(&self) -> &str {
        self.wire.init.as_ref().map_or("", |i| i.session.as_str())
    }

    fn pid(&self) -> u32 {
        self.tree.pid()
    }

    fn was_started_as(&self, key: &Key) -> bool {
        self.wire.key.as_ref() == Some(key)
    }

    fn cwd(&self) -> Option<&PathBuf> {
        self.wire.key.as_ref()?.cwd.as_ref()
    }

    /// Whether it asks for the note with each message; one that does not cannot be told.
    fn has_note_hook(&self) -> bool {
        self.wire.has_note_hook
    }

    /// Sending [`FromCli::Ring`] on it ends a [`LiveCli::waits`].
    fn bell(&self) -> Sender<FromCli> {
        self.wire.bell.clone()
    }

    /// Waits up to `within` for a line or a ring; false when it has ended or begun something by itself.
    fn waits(&self, within: Duration) -> bool {
        match self.wire.from.recv_timeout(within) {
            Ok(FromCli::Line(line)) => !stirs(&line),
            Ok(FromCli::Ring) | Err(RecvTimeoutError::Timeout) => true,
            Ok(FromCli::Ended) | Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// The same for all that lies ready now.
    fn waited(&self) -> bool {
        loop {
            match self.wire.from.try_recv() {
                Ok(FromCli::Line(line)) if stirs(&line) => return false,
                Ok(FromCli::Line(_) | FromCli::Ring) => {}
                Err(TryRecvError::Empty) => return true,
                Ok(FromCli::Ended) | Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    fn leave(self) {
        let LiveCli { mut tree, stdin, wire } = self;
        drop(stdin);
        tree.exits_within(LEAVE_WITHIN);
        tree.end();
        tree.exits_within(LEAVE_WITHIN);
        drop(wire);
    }

    fn cut(mut self) {
        self.tree.end();
        self.tree.exits_within(LEAVE_WITHIN);
    }
}

impl Kept {
    /// Lets the program end by itself, ends what is left of it, and only then frees the conversation.
    pub(crate) fn leave(self) {
        let Kept { cli, lock } = self;
        match cli {
            LiveProcess::Claude(cli) => cli.leave(),
            LiveProcess::Agy(acp) => acp.leave(),
        }
        drop(lock);
    }

    /// Ends the program at once.
    pub(crate) fn cut(self) {
        let Kept { cli, lock } = self;
        match cli {
            LiveProcess::Claude(cli) => cli.cut(),
            // Dropped, it is ended and waited for.
            LiveProcess::Agy(acp) => drop(acp),
        }
        drop(lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init(mode: &str, session: &str) -> String {
        format!(r#"{{"type":"system","subtype":"init","session_id":"{session}","permissionMode":"{mode}","tools":["ExitPlanMode","Monitor"]}}"#)
    }

    fn init_with(model: &str) -> String {
        init("default", "s1").replace("\"tools\"", &format!("\"model\":\"{model}\",\"tools\""))
    }

    const WELL: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done"}"#;
    const WORDS: &str = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Use \"Monitor\" or CronCreate"}]}}"#;

    fn watch(init: Option<Init>) -> Watch {
        Watch { again: init.is_some(), init, begun: false, lasting: false, told_mode: None }
    }

    #[test]
    fn a_program_stays_only_after_a_turn_that_ended_well_and_left_nothing_behind() {
        let after = |lines: &[&str], result: &str, session: &str| {
            let mut w = watch(None);
            assert!(w.see(&init("default", "s1")) && lines.iter().all(|l| w.see(l)));
            w.may_stay(result, session)
        };
        assert!(after(&[WORDS], WELL, "s1"), "a tool that is only named was not used");
        assert!(!after(&[], WELL, "s2"), "another conversation than it began with");
        assert!(!after(&[], r#"{"type":"result","subtype":"success","is_error":true}"#, "s1"));
        assert!(!after(&[], r#"{"type":"result","subtype":"error_during_execution"}"#, "s1"));
        assert!(!after(&[&init("plan", "s1")], WELL, "s1"), "its mode changed on the way");
        for tool in LASTING_TOOLS {
            let whole = format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"{tool}"}}]}}}}"#);
            let begun = format!(r#"{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"tool_use","name":"{tool}"}}}}}}"#);
            let asked = format!(r#"{{"type":"control_request","request_id":"r","request":{{"subtype":"can_use_tool","tool_name":"{tool}"}}}}"#);
            assert!([whole, begun, asked].iter().all(|l| !after(&[l], WELL, "s1")), "{tool}");
        }
        let mut old = watch(None);
        old.see(r#"{"type":"system","subtype":"init","session_id":"s1"}"#);
        assert!(!old.may_stay(WELL, "s1"), "one that does not name its mode cannot be checked later");
        assert!(!watch(None).may_stay(WELL, ""), "it never said how it began");
    }

    #[test]
    fn a_later_turn_begins_as_the_first_did_or_not_at_all() {
        let first = Init::read(&init("default", "s1")).unwrap();
        let again = || watch(Some(first.clone()));
        let mut fine = again();
        assert!(fine.see(r#"{"type":"control_request","request_id":"h","request":{"subtype":"hook_callback"}}"#), "a hook may come first");
        assert!(fine.see(&init("default", "s1")) && fine.see(WORDS) && fine.may_stay(WELL, "s1"));
        assert!(!again().see(&init("bypassPermissions", "s1")));
        assert!(!again().see(&init("default", "s2")));
        assert!(!again().see(WORDS), "it works before it said how");
    }

    #[test]
    fn a_later_turn_with_another_model_does_not_begin_and_a_change_on_the_way_is_the_last_turn() {
        let first = Init::read(&init_with("fig-1")).unwrap();
        assert_eq!(first.model.as_deref(), Some("fig-1"));
        let again = || watch(Some(first.clone()));
        assert!(!again().see(&init_with("fig-2")));
        assert!(!again().see(&init("default", "s1")), "nor one that no longer names it");

        let mut asked = again();
        assert!(asked.see(&init_with("fig-1")) && asked.may_stay(WELL, "s1"));
        assert!(asked.see(&init_with("fig-2")), "the person asked for it: it is not cut off");
        assert!(!asked.may_stay(WELL, "s1"));
        assert!(!asked.see(&init("plan", "s1")), "another mode is never fine");

        let mut told = again();
        assert!(told.see(&init_with("fig-1")));
        told.told_mode("auto".into());
        assert!(told.see(&init_with("fig-1").replace("default", "auto")), "unless the person gave it that mode");
        assert!(!told.may_stay(WELL, "s1") && !told.see(&init_with("fig-1").replace("default", "plan")));
    }

    #[test]
    fn what_a_waiting_program_may_say_is_told_from_what_it_may_not() {
        for line in [WORDS, WELL, &init("default", "s1"), r#"{"type":"stream_event"}"#, r#"{"type":"control_request"}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b"}]}"#] {
            assert!(stirs(line), "{line}");
        }
        for line in ["", "warming up", r#"{"type":"system","subtype":"ui_status","text":"82%"}"#, r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#] {
            assert!(!stirs(line), "{line}");
        }
    }

    #[test]
    fn a_program_is_known_by_all_it_was_started_with_but_its_conversation() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let base = RunRequest {
            provider: Provider::Anthropic,
            session_id: None,
            repo: "tide".into(),
            cwd: Some(dirs[0].path().into()),
            model: Some("opus".into()),
            effort: Some("high".into()),
            mode: RunMode::Default,
            tag: None,
            prompt: "Sort the shells".into(),
            skip_permissions: false,
            handoff_from: None,
        };
        let key = Key::of(&base, "claude.exe");
        let next = RunRequest { session_id: Some("s1".into()), prompt: "And the pearls".into(), repo: "sea".into(), ..base.clone() };
        assert_eq!(Key::of(&next, "claude.exe"), key);
        let pasted = format!("look at {}\\paste-1.png", crate::pasted_dir().display());
        for other in [
            RunRequest { model: Some("sonnet".into()), ..next.clone() },
            RunRequest { effort: None, ..next.clone() },
            RunRequest { mode: RunMode::Auto, ..next.clone() },
            RunRequest { cwd: Some(dirs[1].path().into()), ..next.clone() },
            RunRequest { tag: Some(crate::runner::PHONE_TAG.into()), ..next.clone() },
            RunRequest { prompt: pasted, ..next.clone() },
            RunRequest { skip_permissions: true, ..next.clone() },
        ] {
            assert_ne!(Key::of(&other, "claude.exe"), key, "{other:?}");
        }
        assert_ne!(Key::of(&next, "other.exe"), key);
        let phone = Key::of(&RunRequest { tag: Some(crate::runner::PHONE_TAG.into()), ..next.clone() }, "claude.exe");
        assert!(phone.from_phone && !key.from_phone);
        assert_ne!(Key { from_phone: true, ..key.clone() }, key, "a phone's, even with the same arguments");

        assert!(suits(&next, true) && !suits(&next, false));
        for never in [
            RunRequest { skip_permissions: true, ..next.clone() },
            RunRequest { mode: RunMode::Plan, ..next.clone() },
            RunRequest { tag: Some(HAND_OVER_TAG.into()), ..next.clone() },
            RunRequest { prompt: " /model opus".into(), ..next.clone() },
            RunRequest { prompt: "\u{feff}/model opus".into(), ..next.clone() },
            RunRequest { provider: Provider::OpenCode, ..next.clone() },
        ] {
            assert!(!suits(&never, true), "{never:?}");
        }

        // Antigravity stays only where it asks.
        let agy = RunRequest { provider: Provider::Google, ..next.clone() };
        assert!(suits(&agy, true) && !suits(&agy, false));
        for mode in [RunMode::Auto, RunMode::Plan] {
            assert!(!suits(&RunRequest { mode, ..agy.clone() }, true));
        }
        let agys = Key::of(&agy, "agy.exe");
        assert_ne!(Key::of(&agy, "claude.exe"), key, "another assistant's, even under that name");
        assert_eq!(Key::of(&RunRequest { prompt: "Other words".into(), session_id: None, model: Some(" opus ".into()), ..agy.clone() }, "agy.exe"), agys);
        for other in [
            RunRequest { model: None, ..agy.clone() },
            RunRequest { effort: Some("low".into()), ..agy.clone() },
            RunRequest { cwd: Some(dirs[1].path().into()), ..agy.clone() },
            RunRequest { tag: Some(crate::runner::PHONE_TAG.into()), ..agy.clone() },
        ] {
            assert_ne!(Key::of(&other, "agy.exe"), agys, "{other:?}");
        }
    }
}
