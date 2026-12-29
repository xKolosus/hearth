//! What a session is working on: its plan (the steps the agent keeps) and what it is doing now, read from the tool
//! calls in its transcript. Nothing is stored for a plan but the call itself, so any agent that calls a plan tool shows one.

use crate::history::{basename_of, unquote_arg};
use crate::model::{truncate_clean, TokenUsage};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Hearth's own plan tool (`hearth-mcp`), for agents that have none.
pub const PLAN_TOOL: &str = "hearth_plan";
const MAX_STEPS: usize = 40;
const STEP_CHARS: usize = 160;
const DOING_CHARS: usize = 110;
const MAX_PAGES: usize = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StepState {
    #[default]
    Pending,
    Active,
    Done,
}

impl StepState {
    fn parse(s: &str) -> StepState {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "in_progress" | "active" | "running" => StepState::Active,
            "completed" | "done" | "complete" | "cancelled" => StepState::Done,
            _ => StepState::Pending,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    #[serde(default)]
    pub state: StepState,
}

/// How much an assistant reads again with the next message: all that its last call to the model read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Context {
    pub tokens: u64,
    /// When that call was made. The provider keeps what it read ready for a while, and then it counts in full again.
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Work {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlanStep>,
    /// The HTML pages it wrote, newest last. An answer often does not say where it put one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<PathBuf>,
    /// The tool call in progress, in words. `None` while the agent thinks or writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// When `doing` last changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// When its last turn began, by the assistant's own notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_began: Option<DateTime<Utc>>,
    /// The size of the conversation. `None` when its transcript does not say, or was last read by an older Hearth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    /// The id of the call behind `doing`, so that its own result ends it and another's does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call_id: Option<String>,
}

impl Work {
    pub fn done_count(&self) -> usize {
        self.plan.iter().filter(|s| s.state == StepState::Done).count()
    }

    /// The step in progress and its 1-based number.
    pub fn current_step(&self) -> Option<(usize, &PlanStep)> {
        self.plan.iter().enumerate().find(|(_, s)| s.state == StepState::Active).map(|(i, s)| (i + 1, s))
    }

    pub fn is_plan_finished(&self) -> bool {
        self.plan.iter().all(|s| s.state == StepState::Done)
    }

    /// Takes one tool call: a plan call changes the plan, any other becomes what the agent is doing.
    pub(crate) fn tool_call(&mut self, name: &str, args: Option<&Value>, id: Option<&str>, at: Option<DateTime<Utc>>) {
        if self.kept_call(name, args) {
            return;
        }
        self.doing = Some(describe(name, args));
        self.since = at;
        self.call_id = id.map(str::to_string);
    }

    /// What outlives the call itself: a page it writes, a change of the plan (`true`: that is all the call was).
    pub(crate) fn kept_call(&mut self, name: &str, args: Option<&Value>) -> bool {
        if matches!(name, "Write" | "write_to_file") {
            let file = args.and_then(|a| field(a, &["file_path", "TargetFile"])).map(PathBuf::from);
            if let Some(page) = file.filter(|p| p.is_absolute() && is_page(p)) {
                self.pages.retain(|p| *p != page);
                self.pages.push(page);
                let over = self.pages.len().saturating_sub(MAX_PAGES);
                self.pages.drain(..over);
            }
        }
        self.plan_call(name, args)
    }

    /// A tool's result arrived. With an id it ends only the call it belongs to.
    pub(crate) fn tool_result(&mut self, id: Option<&str>, at: Option<DateTime<Utc>>) {
        if id.is_none() || self.call_id.is_none() || self.call_id.as_deref() == id {
            self.idle(at);
        }
    }

    /// The person wrote: a turn begins, and its time counts from here.
    pub(crate) fn asked(&mut self, at: Option<DateTime<Utc>>) {
        self.doing = None;
        self.call_id = None;
        self.since = at;
    }

    /// The turn is over, whatever its last call was.
    pub(crate) fn settle(&mut self) {
        self.asked(None);
    }

    /// A call to the model read this much. It takes the last one's place; a line without figures says nothing.
    pub(crate) fn model_read(&mut self, used: &TokenUsage, at: Option<DateTime<Utc>>) {
        let tokens = used.input.saturating_add(used.cache_read).saturating_add(used.cache_creation);
        if let Some(at) = at.filter(|_| tokens > 0) {
            self.context = Some(Context { tokens, at });
        }
    }

    /// The agent is between tool calls.
    pub(crate) fn idle(&mut self, at: Option<DateTime<Utc>>) {
        if self.doing.take().is_some() || self.since.is_none() {
            self.since = at;
        }
        self.call_id = None;
    }

    /// Applies `name` if it is a plan tool; `false` for any other tool.
    pub(crate) fn plan_call(&mut self, name: &str, args: Option<&Value>) -> bool {
        let parsed;
        let (name, args) = match (short_name(name), args) {
            // agy wraps every MCP call in one tool; the inner arguments may be JSON kept as text.
            ("call_mcp_tool", Some(a)) => {
                let Some(inner) = a.get("ToolName").and_then(unquote_arg) else { return false };
                if !is_plan_tool(&inner) {
                    return false;
                }
                parsed = a.get("Arguments").map(as_object).unwrap_or(Value::Null);
                (PLAN_TOOL, Some(&parsed))
            }
            (n, a) => (n, a),
        };
        if !is_plan_tool(name) {
            return false;
        }
        let Some(args) = args else { return true };
        match name {
            "TaskCreate" => {
                if let Some(text) = field(args, &["subject", "description"]) {
                    if self.is_plan_finished() {
                        self.plan.clear();
                    }
                    self.push(text, StepState::Pending);
                }
            }
            "TaskUpdate" => self.task_update(args),
            "wrap_up" => {
                for s in self.plan.iter_mut().filter(|s| s.state == StepState::Active) {
                    s.state = StepState::Done;
                }
            }
            _ => self.plan_update(args),
        }
        true
    }

    /// What a plan call with these arguments would show.
    pub fn preview_plan(&mut self, args: &Value) {
        self.plan_update(args);
    }

    fn push(&mut self, text: String, state: StepState) {
        if self.plan.len() < MAX_STEPS {
            self.plan.push(PlanStep { text: truncate_clean(&text, STEP_CHARS), state });
        }
    }

    /// Claude Code numbers its tasks from 1 in the order they were made.
    fn task_update(&mut self, args: &Value) {
        let id = args.get("taskId").and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()));
        let Some(step) = id.and_then(|n| (n as usize).checked_sub(1)).and_then(|i| self.plan.get_mut(i)) else { return };
        if let Some(text) = field(args, &["subject"]) {
            step.text = truncate_clean(&text, STEP_CHARS);
        }
        match args.get("status").and_then(Value::as_str) {
            // Kept in place, so that the numbers after it stay right.
            Some("deleted") => step.state = StepState::Done,
            Some(s) => step.state = StepState::parse(s),
            None => {}
        }
    }

    /// A whole new list, or `advance` / `done` / `start` on the one there is.
    fn plan_update(&mut self, args: &Value) {
        let list = ["items", "todos", "steps", "plan"].iter().find_map(|k| args.get(*k).map(as_object));
        if let Some(Value::Array(items)) = list {
            self.plan.clear();
            for item in &items {
                let text = item.as_str().map(str::to_string).or_else(|| field(item, &["content", "text", "step", "title"]));
                let state = item.get("status").and_then(Value::as_str).map(StepState::parse).unwrap_or_default();
                if let Some(text) = text {
                    self.push(text, state);
                }
            }
        }
        let number = |v: &Value| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).and_then(|n| (n as usize).checked_sub(1));
        for i in args.get("done").and_then(Value::as_array).into_iter().flatten().filter_map(number) {
            if let Some(s) = self.plan.get_mut(i) {
                s.state = StepState::Done;
            }
        }
        let advance = args.get("advance").is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
        let next = if advance {
            for s in self.plan.iter_mut().filter(|s| s.state == StepState::Active) {
                s.state = StepState::Done;
            }
            self.plan.iter().position(|s| s.state == StepState::Pending)
        } else {
            args.get("start").and_then(number)
        };
        if let Some(s) = next.and_then(|i| self.plan.get_mut(i)) {
            s.state = StepState::Active;
        }
    }
}

/// `mcp__server__tool` without its server.
fn is_page(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["html", "htm"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn short_name(name: &str) -> &str {
    name.rsplit("__").next().unwrap_or(name)
}

/// The tools that keep a plan: Claude Code's, the Claude app's and Hearth's own. The feed leaves them out, since the
/// plan itself is shown.
pub fn is_plan_tool(name: &str) -> bool {
    let app_turn = name.starts_with("mcp__ccd_turn__") || !name.contains("__");
    match short_name(name) {
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => !name.contains("__"),
        "update_plan" | "wrap_up" => app_turn,
        PLAN_TOOL => true,
        _ => false,
    }
}

/// JSON kept as text becomes the value it holds.
fn as_object(v: &Value) -> Value {
    v.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| v.clone())
}

fn field(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(unquote_arg))
}

/// A tool call in words: the agent's own description when it gave one, else a plain phrase.
pub fn describe(name: &str, args: Option<&Value>) -> String {
    let get = |keys: &[&str]| args.and_then(|a| field(a, keys));
    let file = || get(&["file_path", "TargetFile", "Path", "path", "notebook_path"]).map(|p| basename_of(&p).to_string());
    let with = |verb: &str, what: Option<String>, bare: &str| what.map_or(bare.to_string(), |w| format!("{verb} {w}"));
    let quoted = |q: String| format!("\u{201c}{q}\u{201d}");
    let short = short_name(name);
    let own = get(&["toolSummary", "description"]);
    let phrase = match short {
        "Agent" | "Task" | "invoke_subagent" => with("Starting an agent:", own.or_else(|| get(&["Role"])), "Starting an agent"),
        _ if own.is_some() => own.unwrap_or_default(),
        "Read" | "read_file" | "view_file" | "read" => with("Reading", file(), "Reading a file"),
        "Write" | "write_file" | "write_to_file" | "write" => with("Writing", file(), "Writing a file"),
        "Edit" | "MultiEdit" | "NotebookEdit" | "edit_file" | "replace_file_content" | "edit" => {
            with("Editing", file(), "Editing a file")
        }
        "Grep" | "Glob" | "grep_search" | "grep" | "glob" => with("Searching for", get(&["pattern", "Query", "query"]).map(quoted), "Searching"),
        "WebSearch" | "search_web" => with("Searching the web for", get(&["query"]).map(quoted), "Searching the web"),
        "WebFetch" | "read_url_content" | "webfetch" => "Reading a web page".to_string(),
        "AskUserQuestion" | "ask_question" => "Asking you a question".to_string(),
        "SendMessage" | "send_message" => "Sending a message".to_string(),
        "ToolSearch" => "Looking for a tool".to_string(),
        "Skill" => with("Using the skill", get(&["skill"]), "Using a skill"),
        "Bash" | "PowerShell" | "run_command" | "bash" => {
            with("Running", get(&["command", "CommandLine"]).map(|c| truncate_clean(&c, 60)), "Running a command")
        }
        "call_mcp_tool" => with("Using", get(&["ToolName"]).map(|t| spaced(&t)), "Using a tool"),
        other => format!("Using {}", spaced(other)),
    };
    truncate_clean(&phrase, DOING_CHARS)
}

fn spaced(name: &str) -> String {
    name.replace(['_', '-'], " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn states(w: &Work) -> String {
        w.plan.iter().map(|s| match s.state { StepState::Pending => 'p', StepState::Active => 'a', StepState::Done => 'd' }).collect()
    }

    #[test]
    fn the_claude_apps_plan_is_replayed_call_by_call() {
        let mut w = Work::default();
        let call = |w: &mut Work, args: Value| assert!(w.plan_call("mcp__ccd_turn__update_plan", Some(&args)));
        call(&mut w, json!({"items": [
            {"content": "Look", "status": "in_progress"}, {"content": "Fix", "status": "pending"},
            {"content": "Test", "status": "pending"}, {"content": "Push", "status": "pending"}]}));
        assert_eq!((states(&w).as_str(), w.current_step().unwrap().0), ("appp", 1));
        call(&mut w, json!({"advance": true}));
        assert_eq!(states(&w), "dapp");
        call(&mut w, json!({"done": [2, 3], "start": 4}));
        assert_eq!(states(&w), "ddda");
        call(&mut w, json!({"done": [0, 99], "start": 0}));
        assert_eq!(states(&w), "ddda", "numbers outside the list change nothing");
        assert!(w.plan_call("mcp__ccd_turn__wrap_up", Some(&json!({"recap": "x"}))));
        assert!(w.is_plan_finished());
        call(&mut w, json!({"items": [{"content": "Next", "status": "in_progress"}]}));
        assert_eq!((w.plan.len(), w.plan[0].text.as_str()), (1, "Next"), "a new list replaces the old one");
    }

    #[test]
    fn the_pages_it_writes_are_kept_once_each_and_newest_last() {
        let mut w = Work::default();
        let root = std::env::temp_dir();
        let at = |n: &str| root.join(n);
        for (tool, key, file) in [("Write", "file_path", "game.html"), ("Write", "file_path", "notes.md"), ("write_to_file", "TargetFile", "Report.HTM"), ("Read", "file_path", "seen.html"), ("Write", "file_path", "game.html")] {
            w.tool_call(tool, Some(&json!({ key: at(file) })), None, None);
        }
        w.tool_call("Write", Some(&json!({"file_path": "relative.html"})), None, None);
        assert_eq!(w.pages, [at("Report.HTM"), at("game.html")]);
        assert!(w.doing.is_some(), "it is still what the agent is doing");
    }

    #[test]
    fn claude_codes_todos_and_tasks_make_a_plan() {
        let mut w = Work::default();
        w.plan_call("TodoWrite", Some(&json!({"todos": [{"content": "One", "status": "completed"}, {"content": "Two", "status": "in_progress"}]})));
        assert_eq!(states(&w), "da");
        w.plan_call("TodoWrite", Some(&json!({"todos": []})));
        for s in ["A", "B", "C"] {
            w.plan_call("TaskCreate", Some(&json!({"subject": s, "description": "long"})));
        }
        w.plan_call("TaskUpdate", Some(&json!({"taskId": "2", "status": "in_progress"})));
        w.plan_call("TaskUpdate", Some(&json!({"taskId": "1", "status": "deleted"})));
        assert_eq!(states(&w), "dap");
    }

    #[test]
    fn hearths_plan_tool_works_from_claude_and_through_agys_wrapper() {
        let mut claude = Work::default();
        claude.plan_call("mcp__hearth__hearth_plan", Some(&json!({"steps": [{"text": "One", "status": "in_progress"}, "Two"]})));
        assert_eq!(states(&claude), "ap");
        let mut agy = Work::default();
        // agy keeps argument values as quoted text.
        let args = json!({"ServerName": "\"hearth\"", "ToolName": "\"hearth_plan\"",
            "Arguments": "{\"steps\": [{\"text\": \"One\", \"status\": \"in_progress\"}, \"Two\"]}"});
        assert!(agy.plan_call("call_mcp_tool", Some(&args)));
        assert_eq!(agy.plan, claude.plan);
        assert!(!agy.plan_call("call_mcp_tool", Some(&json!({"ToolName": "hearth_claims"}))));
    }

    #[test]
    fn a_plan_tool_of_another_server_is_not_ours() {
        assert!(!is_plan_tool("mcp__jira__update_plan") && !is_plan_tool("mcp__x__TodoWrite") && !is_plan_tool("Bash"));
        assert!(is_plan_tool("mcp__ccd_turn__wrap_up") && is_plan_tool("TaskUpdate"));
    }

    #[test]
    fn what_it_does_now_is_in_words_and_ends_with_its_own_result() {
        let mut w = Work::default();
        let at = DateTime::from_timestamp(1_000, 0);
        w.tool_call("Bash", Some(&json!({"command": "cargo test", "description": "Run every test"})), Some("t1"), at);
        assert_eq!((w.doing.as_deref(), w.since), (Some("Run every test"), at));
        w.tool_call("Read", Some(&json!({"file_path": r"D:\a\b.rs"})), Some("t2"), at);
        w.tool_result(Some("t1"), at);
        assert_eq!(w.doing.as_deref(), Some("Reading b.rs"), "another call's result does not end this one");
        w.tool_result(Some("t2"), DateTime::from_timestamp(1_005, 0));
        assert_eq!((w.doing.clone(), w.since), (None, DateTime::from_timestamp(1_005, 0)));
        w.idle(DateTime::from_timestamp(1_009, 0));
        assert_eq!(w.since, DateTime::from_timestamp(1_005, 0), "still thinking since the same moment");
        w.asked(DateTime::from_timestamp(9_000, 0));
        assert_eq!(w.since, DateTime::from_timestamp(9_000, 0), "a new question starts the clock again");
    }

    #[test]
    fn phrases_are_plain() {
        let d = |n: &str, a: Value| describe(n, Some(&a));
        assert_eq!(d("Agent", json!({"description": "Review the diff"})), "Starting an agent: Review the diff");
        assert_eq!(d("Grep", json!({"pattern": "fn main"})), "Searching for \u{201c}fn main\u{201d}");
        assert_eq!(d("run_command", json!({"CommandLine": "\"cargo build\""})), "Running cargo build");
        assert_eq!(d("write_file", json!({"Path": "\"D:\\\\x\\\\calc.py\""})), "Writing calc.py");
        assert_eq!(d("Edit", json!({"file_path": "D:/x/calc.py"})), "Editing calc.py");
        assert_eq!(d("mcp__hearth__hearth_route_pick", json!({"role": "deep"})), "Using hearth route pick");
        assert_eq!(describe("Bash", None), "Running a command");
    }

    #[test]
    fn the_size_of_the_conversation_is_that_of_the_last_call() {
        let mut w = Work::default();
        let at = DateTime::from_timestamp(1_000, 0);
        let used = |input, cache_read, cache_creation| TokenUsage { input, output: 900, thinking: 50, cache_read, cache_creation };
        w.model_read(&used(5, 160_000, 2_000), at);
        assert_eq!(w.context, at.map(|at| Context { tokens: 162_005, at }), "what it wrote is not counted");
        w.model_read(&used(0, 0, 0), DateTime::from_timestamp(2_000, 0));
        assert_eq!(w.context.unwrap().tokens, 162_005, "a line without figures changes nothing");
        w.model_read(&used(10, 30_000, 0), DateTime::from_timestamp(3_000, 0));
        assert_eq!(w.context, DateTime::from_timestamp(3_000, 0).map(|at| Context { tokens: 30_010, at }), "never added up");
    }

    #[test]
    fn it_survives_the_database_and_old_rows_read_as_empty() {
        let mut w = Work::default();
        w.model_read(&TokenUsage { input: 7, ..Default::default() }, DateTime::from_timestamp(1_000, 0));
        w.plan_call("TodoWrite", Some(&json!({"todos": [{"content": "One", "status": "in_progress"}]})));
        w.tool_call("Bash", None, Some("t1"), None);
        assert_eq!(serde_json::from_str::<Work>(&serde_json::to_string(&w).unwrap()).unwrap(), w);
        assert_eq!(serde_json::from_str::<Work>("{}").unwrap(), Work::default());
    }
}
