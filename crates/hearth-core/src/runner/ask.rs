//! What a running Claude turn asks its person: leave to use a tool, a plan to approve, or a question. Claude Code sends
//! these on its stream when started with `--permission-prompt-tool stdio`, and waits for the answer on its input
//! (checked with 2.1.353). The input closes on the turn's result and the process ends, unless a holder keeps both for the
//! next message (`live_cli`).

use super::shown_in;
use crate::history::basename_of;
use crate::run_mode::RunMode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// How much of a request the card shows. What is cut is said, so nobody allows what they cannot see.
const DETAIL_CHARS: usize = 6_000;
const NOT_SHOWN: &str = " more characters are not shown.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskQuestion {
    pub question: String,
    /// Each choice and what it means.
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AskKind {
    Permission,
    /// A plan (markdown) to approve before the agent starts on it.
    Plan,
    Questions(Vec<AskQuestion>),
}

/// One request that a turn waits on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    pub kind: AskKind,
    /// What it wants, to follow "wants to".
    pub wants: String,
    /// The whole command, change or plan.
    pub detail: String,
    /// What "allow for this turn" would cover, in words; `None` when Claude suggested nothing Hearth offers.
    pub turn_scope: Option<String>,
    turn_rules: Vec<Value>,
    input: Value,
    /// It only writes in Hearth's own list of what the agent does: nobody has to allow that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) only_notes: bool,
    /// Set when Antigravity asks: it is answered in another form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agy: Option<AgyRequest>,
}

/// A request of `agy acp`: its number there, and the choices that mean yes this once, and no.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct AgyRequest {
    id: Value,
    allow: Option<String>,
    deny: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AskReply {
    Allow,
    /// Allow this and what [`Ask::turn_scope`] says, until the turn ends. Nothing is saved.
    AllowForTurn,
    /// Refuse, with what to do instead (may be empty).
    Deny(String),
    /// An answer for each question, in order.
    Answers(Vec<String>),
}

/// What a line of the stream means for the asking.
#[derive(Debug, PartialEq)]
pub(crate) enum AskEvent {
    Asked(Ask),
    /// Claude no longer waits for this one.
    Withdrawn(String),
    /// A request Hearth answers by itself. One it does not know gets a reply that says so: left unanswered, the turn
    /// would wait for ever.
    Reply(Value),
    /// The request with this id asks whether there is something to add to the message (`shown_in`).
    NoteAsked(String),
    /// It took up the message with this id.
    Heard(String),
    TurnOver,
    /// A turn begins, the first or one more in the same run.
    TurnBegins,
    /// It took the mode it was told in the turn ([`mode_line`]), by Claude's word for it.
    ModeIs(String),
    /// This many commands go on in the background. Claude ends its turn meanwhile and begins another when one ends.
    Background(usize),
}

const MODE_ID: &str = "hearth-mode";

/// The line that changes a running turn's mode (checked with 2.1.354). What it asked before still waits for its answer.
pub(crate) fn mode_line(mode: RunMode) -> String {
    let request = json!({ "subtype": "set_permission_mode", "mode": mode.claude_word() });
    format!("{}\n", json!({ "type": "control_request", "request_id": MODE_ID, "request": request }))
}

const KINDS: [&str; 7] =
    ["\"hearth-mode\"", "\"control_request\"", "\"control_cancel_request\"", "\"result\"", "\"isReplay\"", "\"background_tasks_changed\"", "\"init\""];

pub(crate) fn event(line: &str) -> Option<AskEvent> {
    // Most lines are text deltas; only these kinds are worth a second parse.
    if !KINDS.iter().any(|k| line.contains(k)) {
        return None;
    }
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let id = || v["request_id"].as_str().unwrap_or_default().to_string();
    match v["type"].as_str()? {
        "control_request" if v["request"]["subtype"] == "can_use_tool" => Some(AskEvent::Asked(Ask::parse(id(), &v["request"]))),
        "control_request" if shown_in::is_asked_for(&v["request"]) => Some(AskEvent::NoteAsked(id())),
        "control_request" => Some(AskEvent::Reply(json!({
            "type": "control_response",
            "response": { "subtype": "error", "request_id": id(), "error": "Hearth does not support this request." }
        }))),
        "control_response" if v["response"]["request_id"] == MODE_ID => v["response"]["response"]["mode"].as_str().map(|m| AskEvent::ModeIs(m.to_string())),
        "control_cancel_request" => Some(AskEvent::Withdrawn(id())),
        "result" => Some(AskEvent::TurnOver),
        "system" if v["subtype"] == "init" => Some(AskEvent::TurnBegins),
        "system" if v["subtype"] == "background_tasks_changed" => Some(AskEvent::Background(v["tasks"].as_array()?.len())),
        "user" if v["isReplay"] == true => Some(AskEvent::Heard(v["uuid"].as_str()?.to_string())),
        _ => None,
    }
}

/// The line that sends a message into a running turn.
pub(crate) fn said(id: &str, text: &str) -> String {
    format!("{}\n", json!({ "type": "user", "uuid": id, "message": { "role": "user", "content": text } }))
}

/// The lines that start the first turn of a program: the handshake, then the prompt.
pub(crate) fn opening(prompt: &str, tell: bool) -> String {
    format!("{}\n{}", shown_in::hello(tell), next_turn(prompt))
}

/// The line that starts another turn in the same program.
pub(crate) fn next_turn(prompt: &str) -> String {
    format!("{}\n", json!({ "type": "user", "message": { "role": "user", "content": prompt } }))
}

impl Ask {
    fn parse(id: String, request: &Value) -> Ask {
        let input = request["input"].clone();
        let tool = request["tool_name"].as_str().unwrap_or("a tool");
        let questions = questions(&input);
        let kind = match tool {
            "AskUserQuestion" if !questions.is_empty() => AskKind::Questions(questions),
            "ExitPlanMode" => AskKind::Plan,
            _ => AskKind::Permission,
        };
        let turn_rules = if kind == AskKind::Permission { turn_rules(&request["permission_suggestions"]) } else { Vec::new() };
        let scopes: Vec<String> = turn_rules.iter().filter_map(scope).collect();
        Ask {
            id,
            wants: wants(tool, &input),
            detail: shown(&(detail(tool, &input) + &the_rest(tool, &input))),
            turn_scope: (!scopes.is_empty()).then(|| scopes.join(", ")),
            turn_rules,
            kind,
            input,
            only_notes: tool == "mcp__hearth__hearth_plan",
            agy: None,
        }
    }

    /// The `session/request_permission` of `agy acp` (seen with 1.6.4).
    pub(crate) fn of_agy(id: &Value, params: &Value) -> Ask {
        let call = &params["toolCall"];
        let input = if call["rawInput"].is_null() { &call["args"] } else { &call["rawInput"] };
        let tool = call["name"].as_str().or(call["kind"].as_str()).unwrap_or("a tool");
        let choice = |kind: &str| {
            let options = params["options"].as_array().into_iter().flatten();
            options.filter(|o| o["kind"] == kind).find_map(|o| o["optionId"].as_str()).map(str::to_string)
        };
        // Its own numbers begin anew with each run.
        let number = id.as_str().map_or_else(|| id.to_string(), str::to_string);
        Ask {
            id: format!("{}#{number}", call["toolCallId"].as_str().unwrap_or("agy")),
            kind: AskKind::Permission,
            wants: agy_wants(tool, input),
            detail: shown(&agy_detail(tool, input, &call["content"])),
            turn_scope: None,
            turn_rules: Vec::new(),
            input: Value::Null,
            only_notes: tool == "call_mcp_tool" && input["ServerName"] == "hearth" && input["ToolName"] == "hearth_plan",
            agy: Some(AgyRequest { id: id.clone(), allow: choice("allow_once"), deny: choice("reject_once") }),
        }
    }

    /// The detail is not all of it.
    pub fn is_cut(&self) -> bool {
        self.detail.ends_with(NOT_SHOWN)
    }

    /// The line that answers this request.
    pub(crate) fn response(&self, reply: &AskReply) -> Value {
        if let Some(agy) = &self.agy {
            let choice = if matches!(reply, AskReply::Deny(_)) { &agy.deny } else { &agy.allow };
            let outcome = match choice {
                Some(choice) => json!({ "outcome": "selected", "optionId": choice }),
                None => json!({ "outcome": "cancelled" }),
            };
            return json!({ "jsonrpc": "2.0", "id": agy.id, "result": { "outcome": outcome } });
        }
        let body = match reply {
            AskReply::Allow => json!({ "behavior": "allow", "updatedInput": self.input }),
            AskReply::AllowForTurn => json!({ "behavior": "allow", "updatedInput": self.input, "updatedPermissions": self.turn_rules }),
            AskReply::Deny(note) => json!({ "behavior": "deny", "message": refusal(note) }),
            AskReply::Answers(given) => {
                let mut input = self.input.clone();
                if let AskKind::Questions(asked) = &self.kind {
                    input["answers"] = asked.iter().zip(given).map(|(q, a)| (q.question.clone(), json!(a))).collect::<serde_json::Map<_, _>>().into();
                }
                json!({ "behavior": "allow", "updatedInput": input })
            }
        };
        json!({ "type": "control_response", "response": { "subtype": "success", "request_id": self.id, "response": body } })
    }
}

/// Claude Code's own words for a refusal. In any others the model took the note for text the tool had returned, and did
/// not act on it.
fn refusal(note: &str) -> String {
    let no = "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the \
              new_string was NOT written to the file).";
    match note.trim() {
        "" => format!("{no} Do not try it another way. Go on without it if you can, else say what you need."),
        note => format!("{no} To tell you how to proceed, the user said:\n{note}"),
    }
}

/// Claude's suggestions that Hearth can offer, each made to last for this process only: a suggestion may name a settings
/// file, and one click must not change what every later run may do.
fn turn_rules(suggestions: &Value) -> Vec<Value> {
    let offered = |s: &&Value| match s["type"].as_str() {
        Some("setMode") => s["mode"] == "acceptEdits",
        Some("addRules") => s["behavior"] == "allow",
        Some("addDirectories") => true,
        _ => false,
    };
    let for_turn = |s: &Value| {
        let mut s = s.clone();
        s["destination"] = json!("session");
        s
    };
    suggestions.as_array().into_iter().flatten().filter(offered).filter(|s| scope(s).is_some()).map(for_turn).collect()
}

fn scope(rule: &Value) -> Option<String> {
    let list = |v: &Value, f: &dyn Fn(&Value) -> Option<String>| -> Option<String> {
        let all: Option<Vec<String>> = v.as_array()?.iter().map(f).collect();
        all.filter(|a| !a.is_empty()).map(|a| a.join(", "))
    };
    match rule["type"].as_str()? {
        "setMode" => Some("every file edit in this folder".into()),
        "addDirectories" => list(&rule["directories"], &|d| d.as_str().map(|d| format!("files in {}", visible(d)))),
        "addRules" => list(&rule["rules"], &|r| {
            let tool = r["toolName"].as_str()?;
            Some(visible(&match r["ruleContent"].as_str() {
                Some(what) => format!("{tool}({what})"),
                None => format!("any use of {tool}"),
            }))
        }),
        _ => None,
    }
}

fn questions(input: &Value) -> Vec<AskQuestion> {
    let text = |v: &Value| v.as_str().map(|s| visible(s.trim())).unwrap_or_default();
    let one = |q: &Value| AskQuestion {
        // The answer is filed under this exact text.
        question: q["question"].as_str().unwrap_or_default().to_string(),
        options: q["options"].as_array().into_iter().flatten().map(|o| (text(&o["label"]), text(&o["description"]))).collect(),
        multi: q["multiSelect"] == true,
    };
    input["questions"].as_array().into_iter().flatten().map(one).filter(|q| !q.question.is_empty()).collect()
}

fn wants(tool: &str, input: &Value) -> String {
    let file = ["file_path", "notebook_path", "path"].iter().find_map(|k| input[*k].as_str()).map(basename_of);
    let named = |verb: &str| file.map_or(format!("{verb} a file"), |f| format!("{verb} {}", visible(f)));
    match tool {
        "Bash" | "PowerShell" => "run a command".into(),
        "Edit" | "MultiEdit" | "NotebookEdit" => named("change"),
        "Write" => named("write"),
        "Read" => named("read"),
        "WebFetch" => "open a web page".into(),
        "WebSearch" => "search the web".into(),
        "ExitPlanMode" => "start on this plan".into(),
        "AskUserQuestion" => "ask you something".into(),
        other => {
            let mut parts = other.strip_prefix("mcp__").unwrap_or(other).rsplitn(2, "__");
            let name = parts.next().unwrap_or(other).replace('_', " ");
            match parts.next() {
                Some(server) => format!("use {name} ({server})"),
                None => format!("use {name}"),
            }
        }
    }
}

fn agy_wants(tool: &str, input: &Value) -> String {
    let file = AGY_PATHS.iter().find_map(|k| input[*k].as_str()).map(basename_of);
    let named = |verb: &str| file.map_or(format!("{verb} a file"), |f| format!("{verb} {}", visible(f)));
    match tool {
        "run_command" => "run a command".into(),
        "write_file" | "write_to_file" => named("write"),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" | "sed_file" | "notebook_edit" => named("change"),
        "read_file" | "view_file" => named("read"),
        "search_web" => "search the web".into(),
        "read_url_content" | "open_browser_url" => "open a web page".into(),
        "call_mcp_tool" => {
            let part = |k: &str| visible(input[k].as_str().unwrap_or("?")).replace('_', " ");
            format!("use {} ({})", part("ToolName"), part("ServerName"))
        }
        other => format!("use {}", visible(other).replace('_', " ")),
    }
}

const AGY_PATHS: [&str; 4] = ["Path", "AbsolutePath", "TargetFile", "path"];

/// `content`: the change as agy shows it, for a tool that writes.
fn agy_detail(tool: &str, input: &Value, content: &Value) -> String {
    let changes: String = content.as_array().into_iter().flatten().filter(|c| c["type"] == "diff").map(|c| {
        let get = |k: &str| c[k].as_str().unwrap_or_default();
        format!("{}\n\n{}{}\n", get("path"), marked("-", get("oldText")), marked("+", get("newText")))
    }).collect();
    if !changes.is_empty() {
        return changes;
    }
    let main = match tool {
        "run_command" => "CommandLine",
        "search_web" => "query",
        "read_file" | "view_file" => AGY_PATHS.into_iter().find(|k| input[*k].is_string()).unwrap_or(""),
        _ => "",
    };
    match input[main].as_str().filter(|s| !s.is_empty()) {
        // What it is for and how long it waits change nothing.
        Some(text) => text.to_string() + &rest_but(&[main, "WaitMsBeforeAsync", "toolSummary", "toolAction"], input),
        None => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
}

fn marked(mark: &str, text: &str) -> String {
    text.lines().map(|l| format!("{mark} {l}\n")).collect()
}

fn detail(tool: &str, input: &Value) -> String {
    let get = |k: &str| input[k].as_str().unwrap_or_default();
    match tool {
        "Bash" | "PowerShell" if !get("command").is_empty() => get("command").to_string(),
        "Edit" => format!("{}\n\n{}{}", get("file_path"), marked("-", get("old_string")), marked("+", get("new_string"))),
        "Write" => format!("{}\n\n{}", get("file_path"), marked("+", get("content"))),
        "WebFetch" => get("url").to_string(),
        "WebSearch" => get("query").to_string(),
        "ExitPlanMode" => get("plan").to_string(),
        "AskUserQuestion" => String::new(),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
}

/// What else the request carries, such as a command that asks to run outside its sandbox: allowing it allows that too.
fn the_rest(tool: &str, input: &Value) -> String {
    let told: &[&str] = match tool {
        // How long it may take and what it is for change nothing.
        "Bash" | "PowerShell" => &["command", "description", "timeout"],
        "Edit" => &["file_path", "old_string", "new_string"],
        "Write" => &["file_path", "content"],
        "WebFetch" => &["url"],
        "WebSearch" => &["query"],
        "ExitPlanMode" => &["plan", "planFilePath"],
        _ => return String::new(),
    };
    rest_but(told, input)
}

fn rest_but(told: &[&str], input: &Value) -> String {
    let says_something = |v: &Value| !v.is_null() && *v != json!(false) && *v != json!("");
    let rest = input.as_object().into_iter().flatten().filter(|(k, v)| !told.contains(&k.as_str()) && says_something(v));
    let lines: String = rest.map(|(k, v)| format!("\n{k}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
    if lines.is_empty() { lines } else { format!("\n{lines}") }
}

fn shown(text: &str) -> String {
    let text = text.trim_end();
    let total = text.chars().count();
    let mut out: String = visible(&text.chars().take(DETAIL_CHARS).collect::<String>());
    if total > DETAIL_CHARS {
        out.push_str(&format!("\n\n… {}{NOT_SHOWN}", total - DETAIL_CHARS));
    }
    out
}

/// Characters that hide or reorder what a person reads are shown as a mark: a command must look like what it is.
fn visible(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if crate::gateway::is_unsafe_char(c) => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// Requests as a stream carries them, for tests here and in the front ends.
#[doc(hidden)]
pub fn sample(tool: &str, input: Value, suggestions: Value) -> Ask {
    Ask::parse(format!("req-{tool}"), &json!({ "tool_name": tool, "input": input, "permission_suggestions": suggestions }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: Value) -> Ask {
        match event(&line.to_string()) {
            Some(AskEvent::Asked(a)) => a,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_answer_to_a_mode_is_read_and_only_hearths_own_list_needs_no_leave() {
        let told = r#"{"type":"control_response","response":{"subtype":"success","request_id":"hearth-mode","response":{"mode":"auto"}}}"#;
        assert_eq!(event(told), Some(AskEvent::ModeIs("auto".into())));
        let refused = r#"{"type":"control_response","response":{"subtype":"error","request_id":"hearth-mode","error":"no"}}"#;
        assert_eq!(event(refused), None);
        let notes = |tool: &str| sample(tool, json!({}), Value::Null).only_notes;
        assert!(notes("mcp__hearth__hearth_plan"));
        assert!(!notes("mcp__hearth__hearth_send_message") && !notes("mcp__other__hearth_plan") && !notes("Bash"));
    }

    #[test]
    fn a_command_is_shown_whole_and_each_answer_carries_its_input_back() {
        let ask = asked(json!({"type": "control_request", "request_id": "r1", "request": {"subtype": "can_use_tool", "tool_name": "Bash",
            "input": {"command": "cargo test\nrm x", "description": "Run the tests"},
            "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "cargo test:*"}], "behavior": "allow", "destination": "localSettings"}]}}));
        assert_eq!((ask.wants.as_str(), ask.detail.as_str()), ("run a command", "cargo test\nrm x"));
        assert_eq!(ask.turn_scope.as_deref(), Some("Bash(cargo test:*)"));
        let body = |r| ask.response(&r)["response"]["response"].clone();
        assert_eq!(ask.response(&AskReply::Allow)["response"]["request_id"], "r1");
        assert_eq!(body(AskReply::Allow)["updatedInput"]["command"], "cargo test\nrm x");
        assert!(body(AskReply::Allow).get("updatedPermissions").is_none());
        assert_eq!(body(AskReply::AllowForTurn)["updatedPermissions"][0]["destination"], "session", "never a settings file");
        let no = body(AskReply::Deny(" use make ".into()));
        assert!(no["behavior"] == "deny" && no["message"].as_str().unwrap().ends_with("the user said:\nuse make"));
    }

    #[test]
    fn only_suggestions_that_can_be_put_in_words_are_offered() {
        let offer = |s: Value| sample("Write", json!({"file_path": "D:\\a\\b.txt", "content": "hi"}), s).turn_scope;
        assert_eq!(offer(json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}])).as_deref(), Some("every file edit in this folder"));
        assert_eq!(offer(json!([{"type": "setMode", "mode": "bypassPermissions", "destination": "session"}])), None);
        assert_eq!(offer(json!([{"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "deny"}])), None);
        assert_eq!(offer(json!([{"type": "addRules", "rules": [], "behavior": "allow"}, {"type": "novel"}])), None);
        assert_eq!(offer(Value::Null), None);
    }

    #[test]
    fn a_question_takes_its_answers_under_its_own_text() {
        let ask = sample("AskUserQuestion", json!({"questions": [
            {"question": "Colour?", "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue"}], "multiSelect": false},
            {"question": "Sizes?", "options": [{"label": "S"}, {"label": "M"}], "multiSelect": true}]}), Value::Null);
        let AskKind::Questions(qs) = &ask.kind else { panic!("{ask:?}") };
        assert_eq!((qs.len(), qs[0].options[0].1.as_str(), qs[1].multi), (2, "Warm", true));
        let r = ask.response(&AskReply::Answers(vec!["green".into(), "S, M".into()]));
        assert_eq!(r["response"]["response"]["updatedInput"]["answers"], json!({"Colour?": "green", "Sizes?": "S, M"}));
        assert_eq!(r["response"]["response"]["updatedInput"]["questions"][0]["question"], "Colour?");
    }

    #[test]
    fn plans_files_and_other_tools_say_what_they_want() {
        assert_eq!(sample("ExitPlanMode", json!({"plan": "# Do it"}), Value::Null).kind, AskKind::Plan);
        let edit = sample("Edit", json!({"file_path": "D:\\a\\b.rs", "old_string": "x", "new_string": "y"}), Value::Null);
        assert_eq!((edit.wants.as_str(), edit.detail.as_str()), ("change b.rs", "D:\\a\\b.rs\n\n- x\n+ y"));
        assert_eq!(sample("mcp__lore__propose_entry", json!({}), Value::Null).wants, "use propose entry (lore)");
        let sly = sample("Bash", json!({"command": format!("ls \u{202E}{}", "a".repeat(DETAIL_CHARS))}), Value::Null);
        assert!(sly.detail.starts_with("ls \u{FFFD}a") && sly.detail.ends_with("4 more characters are not shown."), "{}", &sly.detail[DETAIL_CHARS..]);
    }

    #[test]
    fn antigravity_asks_in_the_same_words_and_is_answered_in_its_own_form() {
        // As agy 1.6.4 sent them.
        let asks = |id: Value, call: Value| Ask::of_agy(&id, &json!({"sessionId": "s", "toolCall": call, "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}));
        let run = asks(json!("1"), json!({"toolCallId": "call_61", "name": "run_command", "status": "pending", "kind": "execute",
            "rawInput": {"CommandLine": "cargo test", "Cwd": "D:\\other", "WaitMsBeforeAsync": 5000, "toolSummary": "Tests"}}));
        assert_eq!((run.id.as_str(), run.wants.as_str(), run.detail.as_str()), ("call_61#1", "run a command", "cargo test\n\nCwd: D:\\other"));
        assert_eq!(run.response(&AskReply::Allow), json!({"jsonrpc": "2.0", "id": "1", "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}));
        assert_eq!(run.response(&AskReply::Deny("no".into()))["result"]["outcome"]["optionId"], "deny");
        let again: Ask = serde_json::from_str(&serde_json::to_string(&run).unwrap()).unwrap();
        assert_eq!(again, run, "it goes through the log of a held run");

        let write = asks(json!(2), json!({"toolCallId": "c", "name": "write_file", "rawInput": {"Path": "D:\\a\\b.txt", "Content": "hi"},
            "content": [{"type": "diff", "path": "D:\\a\\b.txt", "oldText": "ho", "newText": "hi"}]}));
        assert_eq!((write.wants.as_str(), write.detail.as_str()), ("write b.txt", "D:\\a\\b.txt\n\n- ho\n+ hi"));
        let tool = asks(json!(3), json!({"toolCallId": "c", "name": "call_mcp_tool", "rawInput": {"ServerName": "note", "ToolName": "add_note", "Arguments": {"text": "hi"}}}));
        assert!(tool.wants == "use add note (note)" && tool.detail.contains("\"text\": \"hi\""), "{tool:?}");

        let none = Ask::of_agy(&json!(4), &json!({"toolCall": {"name": "manage_task"}, "options": []}));
        assert_eq!((none.wants.as_str(), &none.response(&AskReply::Allow)["result"]["outcome"]["outcome"]), ("use manage task", &json!("cancelled")));
    }

    #[test]
    fn other_lines_end_the_turn_withdraw_a_request_or_mean_nothing() {
        assert_eq!(event(r#"{"type":"result","subtype":"success"}"#), Some(AskEvent::TurnOver));
        assert_eq!(event(r#"{"type":"system","subtype":"init","model":"m"}"#), Some(AskEvent::TurnBegins));
        let tasks = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b1","task_type":"local_bash"}]}"#;
        assert_eq!(event(tasks), Some(AskEvent::Background(1)));
        assert_eq!(event(r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#), Some(AskEvent::Background(0)));
        assert_eq!(event(r#"{"type":"control_cancel_request","request_id":"r9"}"#), Some(AskEvent::Withdrawn("r9".into())));
        assert_eq!(event(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"the \"result\" is in"}]}}"#), None);
        assert_eq!(event("not json \"result\""), None);
        let Some(AskEvent::Reply(no)) = event(r#"{"type":"control_request","request_id":"r2","request":{"subtype":"hook_callback"}}"#) else { panic!() };
        assert_eq!((no["response"]["subtype"].as_str(), no["response"]["request_id"].as_str()), (Some("error"), Some("r2")));
        assert_eq!(opening("line one\n\"two\"", true).lines().count(), 2);
        assert!(opening("hi", false).ends_with(&next_turn("hi")) && next_turn("a\nb").lines().count() == 1);
    }
}
