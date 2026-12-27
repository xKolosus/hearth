//! What the PC said, in the form the screens need. Whatever is missing or odd in an answer is left out, never a reason to fail.

use crate::words::seconds;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    /// The PC it is on, as the phone keeps it; and its name, where that is worth saying.
    pub pc: String,
    pub on: Option<String>,
    pub id: String,
    pub title: String,
    pub project: String,
    pub provider: String,
    pub needs_you: bool,
    /// What it does now, or nothing when it rests.
    pub doing: Option<String>,
    /// Its turn is over: it is not only quiet in the middle of one. An older PC does not say.
    pub ended: bool,
    pub last: i64,
}

impl Session {
    pub fn works(&self) -> bool {
        self.doing.is_some() && !self.needs_you
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub running: bool,
    pub position: u64,
    pub who: String,
    pub project: String,
    pub kind: String,
    /// When it began to run or to wait.
    pub since: i64,
    /// How long such a job usually takes, in seconds.
    pub expected: Option<i64>,
    pub tonight: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    /// Those that run or wait.
    pub jobs: Vec<Job>,
    /// The last ones that ended: whose, and how it went.
    pub ended: Vec<(String, &'static str)>,
    pub queued: usize,
    pub free_cores: Option<u64>,
    pub free_ram_mb: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub provider: String,
    pub name: String,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub name: String,
    /// Percent.
    pub left: u32,
    pub resets: Option<i64>,
    /// It began anew since the reading: `left` no longer holds.
    pub over: bool,
}

/// One thing said or done in a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub who: Who,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    You,
    Agent,
    Tool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>,
}

/// What a turn waits for, and can be answered from here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    pub id: String,
    pub kind: WantKind,
    /// To follow "wants to".
    pub wants: String,
    pub detail: String,
    /// All of it is shown: only then it can be allowed from here.
    pub whole: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum WantKind {
    #[default]
    Permission,
    Plan,
    Questions(Vec<Choice>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub text: String,
    /// Each option, and what it means.
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

/// An answer about one conversation: all that is new since `next` of the one before, or all of its end when `fresh`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub project: String,
    pub provider: String,
    pub doing: Option<String>,
    pub questions: Vec<Question>,
    pub items: Vec<Item>,
    pub next: Option<u64>,
    pub more: bool,
    pub older: bool,
    pub fresh: bool,
    pub note: Option<String>,
    /// The PC lets this phone answer and send.
    pub may_act: bool,
    /// Hearth itself runs what works there, so it can be stopped from here.
    pub runs_here: bool,
    pub want: Option<Want>,
}

/// More than Hearth ever sends: a PC that sends more is not let to fill the phone.
const MOST_SESSIONS: usize = 3_000;
const MOST_IN_A_LIST: usize = 100;
const MOST_OPTIONS: usize = 20;
const MOST_CHARS: usize = 10_000;

fn cut(s: &str) -> &str {
    s.char_indices().nth(MOST_CHARS).map_or(s, |(end, _)| &s[..end])
}
fn text(v: &Value, key: &str) -> String {
    cut(v[key].as_str().unwrap_or_default()).to_string()
}
fn some_text(v: &Value, key: &str) -> Option<String> {
    Some(text(v, key)).filter(|s| !s.is_empty())
}
fn list<T>(v: &Value, key: &str, most: usize, one: impl Fn(&Value) -> T) -> Vec<T> {
    v[key].as_array().map_or_else(Vec::new, |a| a.iter().take(most).map(one).collect())
}

/// Those that need you, then those at work, then by when something last happened.
pub fn sessions(v: &Value) -> Vec<Session> {
    let mut all = list(v, "sessions", MOST_SESSIONS, |s| Session {
        pc: String::new(),
        on: None,
        id: text(s, "id"),
        title: some_text(s, "title").unwrap_or_else(|| "Untitled".into()),
        project: text(s, "project"),
        provider: text(s, "provider"),
        needs_you: s["needs_you"] == true || s["question"] == true,
        doing: some_text(s, "doing"),
        ended: s["ended"].as_bool().unwrap_or(false),
        last: s["last_activity"].as_str().and_then(seconds).unwrap_or(0),
    });
    all.sort_by_key(|s| (!s.needs_you, !s.works(), -s.last));
    all
}

/// `now`: the job's times are ages at the moment of the answer.
pub fn queue(v: &Value, now: i64) -> Queue {
    let mut ended = Vec::new();
    let mut jobs = Vec::new();
    for j in v["jobs"].as_array().into_iter().flatten().take(MOST_IN_A_LIST) {
        let private = j["private"] == true;
        let job = Job {
            running: j["state"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("running")),
            position: j["position"].as_u64().unwrap_or(0),
            who: if private { "Private project".into() } else { some_text(j, "who").unwrap_or_else(|| "A job".into()) },
            project: text(j, "project"),
            kind: text(j, "kind"),
            since: now - j["secs"].as_i64().unwrap_or(0),
            expected: j["expected"].as_i64().filter(|e| *e > 0),
            tonight: j["tonight"] == true,
        };
        let how = match j["state"].as_str().unwrap_or_default() {
            "queued" | "running" => {
                jobs.push(job);
                continue;
            }
            "done" => "Finished",
            "cancelled" => "Cancelled",
            "timed_out" => "Ran out of time",
            _ => "Stopped",
        };
        ended.push((format!("{} · {}", job.who, job.kind), how));
    }
    jobs.sort_by_key(|j| (!j.running, j.position));
    Queue { queued: v["queued"].as_u64().unwrap_or(0) as usize, jobs, ended, free_cores: v["free_cores"].as_u64(), free_ram_mb: v["free_ram_mb"].as_u64() }
}

pub fn plans(v: &Value) -> Vec<Plan> {
    list(v, "plans", MOST_IN_A_LIST, |p| Plan {
        provider: text(p, "provider"),
        name: match text(p, "provider") {
            id if provider_name(&id) != id => provider_name(&id).to_string(),
            _ => text(p, "name"),
        },
        windows: list(p, "windows", MOST_OPTIONS, |w| Window {
            name: window_name(if one_group(p) { "" } else { w["group"].as_str().unwrap_or("") }, &text(w, "window")),
            left: w["left_percent"].as_u64().unwrap_or(0).min(100) as u32,
            resets: w["resets_at"].as_str().and_then(seconds),
            over: w["over"] == true,
        }),
    })
}

/// A plan with one group of models needs no name for it.
fn one_group(plan: &Value) -> bool {
    let mut groups = plan["windows"].as_array().into_iter().flatten().map(|w| w["group"].as_str().unwrap_or(""));
    let first = groups.next();
    groups.all(|g| Some(g) == first)
}

/// `5h` and `week` as the PC's Usage page calls them, after the group when the plan has several.
fn window_name(group: &str, window: &str) -> String {
    let window = match window {
        "5h" => "5 hours",
        "week" => "Week",
        other => other,
    };
    // "Claude and GPT models, week" does not fit beside what is left of it.
    let words = group.len().checked_sub(7).filter(|n| group.get(*n..).is_some_and(|end| end.eq_ignore_ascii_case(" models")));
    match words.map_or(group, |n| &group[..n]) {
        "" => window.to_string(),
        g if window.is_empty() || g.eq_ignore_ascii_case(window) => g.to_string(),
        g => format!("{g}, {}", window.to_lowercase()),
    }
}

pub fn page(v: &Value) -> Page {
    Page {
        id: text(v, "id"),
        title: some_text(v, "title").unwrap_or_else(|| "Untitled".into()),
        project: text(v, "project"),
        provider: text(v, "provider"),
        doing: some_text(v, "doing"),
        questions: list(v, "questions", MOST_OPTIONS, |q| Question { text: text(q, "text"), options: list(q, "options", MOST_OPTIONS, |o| cut(o.as_str().unwrap_or_default()).to_string()) }),
        items: list(v, "items", 5 * MOST_IN_A_LIST, |i| Item {
            who: match i["who"].as_str() {
                Some("you") => Who::You,
                Some("tool") => Who::Tool,
                _ => Who::Agent,
            },
            text: text(i, "text"),
        }),
        next: v["next"].as_u64(),
        more: v["more"] == true,
        older: v["older"] == true,
        fresh: v["fresh"] == true,
        note: some_text(v, "note"),
        may_act: v["may_act"] == true,
        runs_here: v["runs_here"] == true,
        want: v["ask"].is_object().then(|| want(&v["ask"])),
    }
}

fn want(v: &Value) -> Want {
    let option = |o: &Value| (text(o, "label"), text(o, "means"));
    let choice = |q: &Value| Choice { text: text(q, "text"), options: list(q, "options", MOST_OPTIONS, option), multi: q["multi"] == true };
    let kind = match v["kind"].as_str() {
        Some("questions") => WantKind::Questions(list(v, "questions", MOST_OPTIONS, choice)),
        Some("plan") => WantKind::Plan,
        _ => WantKind::Permission,
    };
    let all_of = |key: &str| v[key].as_str().is_none_or(|s| cut(s).len() == s.len());
    Want { id: text(v, "id"), kind, wants: text(v, "wants"), detail: text(v, "detail"), whole: v["whole"] == true && all_of("wants") && all_of("detail") }
}

pub fn provider_name(id: &str) -> &str {
    match id {
        "anthropic" => "Claude",
        "google" => "Antigravity",
        "opencode" => "OpenCode",
        "openrouter" => "OpenRouter",
        "mistral" => "Mistral",
        "groq" => "Groq",
        "google_api" => "Google AI Studio",
        "vercel" => "Vercel",
        other => other,
    }
}
