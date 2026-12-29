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
    /// It stands among sessions of other projects, so its row shows whose it is.
    pub mixed: bool,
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
    /// What the agent thought before it answered or acted: never its answer.
    Thought,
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

/// A project of the PC, with the copies beside its main folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectInfo {
    pub name: String,
    pub default_branch: Option<String>,
    /// Changes not committed in the main folder, or `None` if unknown.
    pub main_dirty: Option<u64>,
    pub worktrees: Vec<WorktreeInfo>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeInfo {
    pub slug: String,
    pub branch: String,
    pub session_id: Option<String>,
    pub dirty: Option<u64>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    pub merged: bool,
    /// Hearth made it.
    pub own: bool,
}

/// What a session changed, and the lines of one file when that was asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiffSummary {
    pub id: String,
    pub project: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub files: Vec<DiffFile>,
    pub total_files: u64,
    pub file: Option<String>,
    pub patch: Option<String>,
    /// The patch is only the start of the change.
    pub truncated: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiffFile {
    pub path: String,
    /// `None` for binary files.
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// One folder or file of a project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoEntry {
    pub name: String,
    /// From the project's main folder, with `/`.
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// `M` changed, `A` added, `?` not tracked.
    pub status: Option<String>,
    /// It may hold keys: the PC never sends what is in it.
    pub sensitive: bool,
}

/// What one folder of a project holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectDir {
    pub project: String,
    pub path: String,
    pub entries: Vec<RepoEntry>,
}

/// One file of a project, to read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileView {
    pub project: String,
    pub path: String,
    pub text: Option<String>,
    pub binary: bool,
    pub sensitive: bool,
    /// The text is only the start of the file.
    pub truncated: bool,
    pub size: u64,
    pub note: Option<String>,
}

/// Models the PC can start a new session with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelCatalog {
    pub providers: Vec<ProviderModels>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderModels {
    pub provider: String,
    pub label: String,
    pub startable: bool,
    pub installed: bool,
    pub logged_in: bool,
    pub efforts: Vec<String>,
    pub models: Vec<ModelChoice>,
    pub stale: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
    pub older: bool,
}

/// Answer to `POST /session/new`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartedSession {
    pub session_id: Option<String>,
    pub branch: Option<String>,
    pub note: Option<String>,
}

/// Answer to `POST /worktree/plan`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LandingPlan {
    pub project: String,
    pub branch: String,
    pub into: String,
    pub head: String,
    pub base_head: String,
    pub commits: u64,
    pub newer: u64,
    pub uncommitted: u64,
    pub files: Vec<DiffFile>,
    pub total_files: u64,
    pub clashes: Vec<String>,
    pub blocked: Option<String>,
    pub ready: bool,
}

/// Answer to `POST /worktree/land`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LandedWorktree {
    pub done: bool,
    pub into: Option<String>,
    pub branch: Option<String>,
    pub note: Option<String>,
}

/// What a line of a patch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Same,
    Added,
    Removed,
    /// Where in the file: `@@ ... @@`.
    Place,
    /// What git says about the file.
    About,
}

/// More than Hearth ever sends: a PC that sends more is not let to fill the phone.
const MOST_SESSIONS: usize = 3_000;
const MOST_IN_A_LIST: usize = 100;
const MAX_MODELS: usize = 200;
const MOST_OPTIONS: usize = 20;
const MOST_CHARS: usize = 10_000;
/// Of one patch: what is kept of it, the lines shown, their length, and how many stand in one block.
const MOST_PATCH: usize = 96 * 1024;
const MOST_LINES: usize = 1_500;
const MOST_BLOCKS: usize = 600;
const MOST_LINE: usize = 600;
const MOST_IN_A_BLOCK: usize = 60;
/// Of one folder.
const MOST_ENTRIES: usize = 300;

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
fn strings(v: &Value, key: &str, most: usize) -> Vec<String> {
    list(v, key, most, |s| cut(s.as_str().unwrap_or_default()).trim().to_string()).into_iter().filter(|s| !s.is_empty()).collect()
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
        mixed: false,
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
        items: list(v, "items", 5 * MOST_IN_A_LIST, item).into_iter().flatten().collect(),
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

/// `None` for a thought without words, and for what a newer PC sends and this app does not know: it is nobody's answer.
fn item(i: &Value) -> Option<Item> {
    let (who, words) = match i["who"].as_str()? {
        "you" => (Who::You, "text"),
        "agent" => (Who::Agent, "text"),
        "tool" => (Who::Tool, "text"),
        // Not in `text`: an app from before thoughts would show it as the agent's answer.
        "thought" => (Who::Thought, "thought"),
        _ => return None,
    };
    let text = text(i, words);
    (who != Who::Thought || !text.trim().is_empty()).then_some(Item { who, text })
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

pub fn projects(v: &Value) -> Vec<ProjectInfo> {
    let tree = |w: &Value| WorktreeInfo {
        slug: text(w, "slug"),
        branch: text(w, "branch"),
        session_id: some_text(w, "session_id"),
        dirty: w["dirty"].as_u64(),
        ahead: w["ahead"].as_u64(),
        behind: w["behind"].as_u64(),
        merged: w["merged"] == true,
        // Said to be another's only when the PC says so.
        own: w["own"] != false,
    };
    list(v, "projects", MOST_IN_A_LIST, |p| ProjectInfo {
        name: some_text(p, "name").unwrap_or_else(|| "A project".into()),
        default_branch: some_text(p, "default_branch"),
        main_dirty: p["main_dirty"].as_u64(),
        worktrees: list(p, "worktrees", MOST_IN_A_LIST, tree),
    })
}

pub fn diff(v: &Value) -> DiffSummary {
    let files = list(v, "files", 2 * MOST_IN_A_LIST, |f| DiffFile {
        path: text(f, "path"),
        added: f["added"].as_u64(),
        removed: f["removed"].as_u64(),
    });
    let (patch, cut) = start_of(v["patch"].as_str().filter(|p| !p.is_empty()));
    let truncated = v["truncated"] == true || cut;
    DiffSummary {
        id: text(v, "id"),
        project: text(v, "project"),
        branch: some_text(v, "branch"),
        base: some_text(v, "base"),
        total_files: v["total_files"].as_u64().unwrap_or(0).max(files.len() as u64),
        files,
        file: some_text(v, "file"),
        patch: patch.map(str::to_string),
        truncated,
        note: some_text(v, "note"),
    }
}

/// What is kept of a long text, and whether that is not all of it.
fn start_of(text: Option<&str>) -> (Option<&str>, bool) {
    let Some(all) = text.filter(|t| t.len() > MOST_PATCH) else { return (text, false) };
    let end = (0..=MOST_PATCH).rev().find(|&i| all.is_char_boundary(i)).unwrap_or(0);
    (Some(&all[..end]), true)
}

pub fn project_dir(v: &Value) -> ProjectDir {
    let mut entries = list(v, "entries", MOST_ENTRIES, |e| RepoEntry {
        name: text(e, "name"),
        path: text(e, "path"),
        is_dir: e["is_dir"] == true,
        size: e["size"].as_u64(),
        status: some_text(e, "status"),
        sensitive: e["sensitive"] == true,
    });
    entries.retain(|e| !e.name.is_empty() && !e.path.is_empty());
    // Folders first, each kind in the PC's order.
    entries.sort_by_key(|e| !e.is_dir);
    ProjectDir { project: text(v, "project"), path: text(v, "path"), entries }
}

pub fn file_view(v: &Value) -> FileView {
    let (kept, cut) = start_of(v["text"].as_str());
    let sensitive = v["sensitive"] == true;
    FileView {
        project: text(v, "project"),
        path: text(v, "path"),
        // Never shown for a file that is said to be hidden, whatever came with it.
        text: kept.filter(|_| !sensitive).map(str::to_string),
        binary: v["binary"] == true,
        sensitive,
        truncated: v["truncated"] == true || cut,
        size: v["size"].as_u64().unwrap_or(0),
        note: some_text(v, "note"),
    }
}

pub fn model_catalog(v: &Value) -> ModelCatalog {
    let mut providers = list(v, "providers", MOST_IN_A_LIST, |p| {
        let provider = text(p, "provider");
        let label = some_text(p, "label").unwrap_or_else(|| provider_name(&provider).to_string());
        let mut models = list(p, "models", MAX_MODELS, |m| {
            let id = text(m, "id");
            ModelChoice {
                label: some_text(m, "label").unwrap_or_else(|| id.clone()),
                id,
                efforts: strings(m, "efforts", MOST_OPTIONS),
                older: m["older"] == true,
            }
        });
        models.retain(|m| !m.id.is_empty());
        ProviderModels {
            provider,
            label,
            startable: p["startable"] == true,
            installed: p["installed"] == true,
            logged_in: p["logged_in"] == true,
            efforts: strings(p, "efforts", MOST_OPTIONS),
            models,
            stale: p["stale"] == true,
        }
    });
    providers.retain(|p| !p.provider.is_empty());
    ModelCatalog { providers }
}

pub fn started_session(v: &Value) -> Option<StartedSession> {
    if v["done"] != true {
        return None;
    }
    Some(StartedSession {
        session_id: some_text(v, "session_id"),
        branch: some_text(v, "branch"),
        note: some_text(v, "note"),
    })
}

pub fn landing_plan(v: &Value) -> LandingPlan {
    let head = text(v, "head");
    let base_head = text(v, "base_head");
    let uncommitted = v["uncommitted"].as_u64().unwrap_or(0);
    let mut files = list(v, "files", 2 * MOST_IN_A_LIST, |f| DiffFile {
        path: text(f, "path"),
        added: f["added"].as_u64(),
        removed: f["removed"].as_u64(),
    });
    files.retain(|f| !f.path.is_empty());
    let total_files = v["total_files"].as_u64().unwrap_or(0).max(files.len() as u64);
    let clashes = strings(v, "clashes", MOST_IN_A_LIST);
    let blocked = some_text(v, "blocked");
    let ready = v["ready"] == true && clashes.is_empty() && blocked.is_none() && uncommitted == 0 && !head.is_empty() && !base_head.is_empty();
    LandingPlan {
        project: text(v, "project"),
        branch: text(v, "branch"),
        into: text(v, "into"),
        head,
        base_head,
        commits: v["commits"].as_u64().unwrap_or(0),
        newer: v["newer"].as_u64().unwrap_or(0),
        uncommitted,
        files,
        total_files,
        clashes,
        blocked,
        ready,
    }
}

pub fn landed_worktree(v: &Value) -> LandedWorktree {
    LandedWorktree {
        done: v["done"] == true,
        into: some_text(v, "into"),
        branch: some_text(v, "branch"),
        note: some_text(v, "note"),
    }
}

/// A line as it is shown: no tabs, and not without end.
fn shown_line(line: &str) -> String {
    let mut shown = line.replace('\t', "    ");
    if let Some((end, _)) = shown.char_indices().nth(MOST_LINE) {
        shown.truncate(end);
        shown.push('…');
    }
    shown
}

/// A file's text as blocks of lines, and whether some of it was left out.
pub fn file_blocks(text: &str) -> (Vec<String>, bool) {
    let mut lines = text.lines();
    let shown: Vec<String> = lines.by_ref().take(MOST_LINES).map(shown_line).collect();
    (shown.chunks(MOST_IN_A_BLOCK).map(|block| block.join("\n")).collect(), lines.next().is_some())
}

/// A patch as blocks of lines of one kind, and whether some of it was left out.
pub fn patch_blocks(patch: &str) -> (Vec<(Line, String)>, bool) {
    let mut out: Vec<(Line, String)> = Vec::new();
    // Before the first `@@` of a file, `---` and `+++` name it; after it they are lines that went or came.
    let (mut inside, mut in_block) = (false, 0);
    for (n, line) in patch.lines().enumerate() {
        if n >= MOST_LINES {
            return (out, true);
        }
        let kind = if line.starts_with("diff --git ") {
            inside = false;
            Line::About
        } else if line.starts_with("@@") {
            inside = true;
            Line::Place
        } else if !inside {
            Line::About
        } else if line.starts_with('+') {
            Line::Added
        } else if line.starts_with('-') {
            Line::Removed
        } else {
            Line::Same
        };
        let shown = shown_line(line);
        if let Some((last, block)) = out.last_mut().filter(|(last, _)| *last == kind && in_block < MOST_IN_A_BLOCK) {
            let _ = last;
            block.push('\n');
            block.push_str(&shown);
            in_block += 1;
        } else if out.len() >= MOST_BLOCKS {
            return (out, true);
        } else {
            out.push((kind, shown));
            in_block = 1;
        }
    }
    (out, false)
}

/// For the query of an address: everything but letters, digits and `-_.~` as `%XX`.
pub fn encoded(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_thought_is_read_as_one_and_an_empty_or_unknown_item_is_left_out() {
        let v = json!({"items": [
            {"who": "you", "text": "Go on"},
            {"who": "thought", "thought": "First the hours."},
            {"who": "thought", "thought": " \n "},
            {"who": "thought"},
            {"who": "tool", "text": "Read a.rs"},
            {"who": "dream", "text": "of a newer PC"},
            {"text": "of nobody"},
            7,
            {"who": "agent", "text": "Done."},
        ]});
        let of = |who, text: &str| Item { who, text: text.into() };
        assert_eq!(page(&v).items, [of(Who::You, "Go on"), of(Who::Thought, "First the hours."), of(Who::Tool, "Read a.rs"), of(Who::Agent, "Done.")]);
    }

    #[test]
    fn projects_are_read_and_what_is_missing_is_left_out() {
        let v = json!({"projects": [
            {"name": "hearth", "default_branch": "main", "main_dirty": 2, "worktrees": [
                {"slug": "fix-ui", "branch": "hearth/fix-ui", "session_id": "abc-123", "dirty": 1, "ahead": 2, "behind": 3, "merged": true, "own": false},
                {"slug": "bare", "session_id": null},
            ]},
            {"default_branch": null},
        ]});
        let all = projects(&v);
        assert_eq!((all[0].name.as_str(), all[0].default_branch.as_deref(), all[0].main_dirty), ("hearth", Some("main"), Some(2)));
        let fix = WorktreeInfo { slug: "fix-ui".into(), branch: "hearth/fix-ui".into(), session_id: Some("abc-123".into()), dirty: Some(1), ahead: Some(2), behind: Some(3), merged: true, own: false };
        assert_eq!(all[0].worktrees, [fix, WorktreeInfo { slug: "bare".into(), own: true, ..WorktreeInfo::default() }]);
        assert_eq!(all[1], ProjectInfo { name: "A project".into(), ..ProjectInfo::default() });
        assert!(projects(&json!({"projects": 7})).is_empty());
    }

    #[test]
    fn changes_are_read_with_and_without_the_optional_fields() {
        let v = json!({"id": "a", "project": "hearth", "branch": "b", "base": "main", "files": [{"path": "src/main.rs", "added": 12, "removed": 3}], "total_files": 5, "file": "src/main.rs", "patch": "@@ -1 +1 @@", "truncated": true, "note": "n"});
        let d = diff(&v);
        assert_eq!(d.files, [DiffFile { path: "src/main.rs".into(), added: Some(12), removed: Some(3) }]);
        assert_eq!((d.branch.as_deref(), d.base.as_deref(), d.total_files, d.truncated), (Some("b"), Some("main"), 5, true));
        assert_eq!((d.file.as_deref(), d.patch.as_deref(), d.note.as_deref()), (Some("src/main.rs"), Some("@@ -1 +1 @@"), Some("n")));
        let bare = diff(&json!({"id": "a", "branch": null, "files": [{"path": "img.png", "added": null, "removed": null}]}));
        assert_eq!(bare.files, [DiffFile { path: "img.png".into(), added: None, removed: None }]);
        assert_eq!((bare.branch, bare.base, bare.file, bare.patch, bare.note, bare.truncated, bare.total_files), (None, None, None, None, None, false, 1));
    }

    #[test]
    fn a_folder_is_read_with_folders_first_and_odd_entries_left_out() {
        let v = json!({"project": "hearth", "path": "crates", "entries": [
            {"name": ".env", "path": ".env", "is_dir": false, "size": 42, "status": null, "sensitive": true},
            {"name": "src", "path": "crates/src", "is_dir": true, "size": null, "status": "M"},
            {"name": "", "path": "crates/x"},
            7,
        ]});
        let d = project_dir(&v);
        assert_eq!((d.project.as_str(), d.path.as_str()), ("hearth", "crates"));
        let src = RepoEntry { name: "src".into(), path: "crates/src".into(), is_dir: true, status: Some("M".into()), ..RepoEntry::default() };
        let env = RepoEntry { name: ".env".into(), path: ".env".into(), size: Some(42), sensitive: true, ..RepoEntry::default() };
        assert_eq!(d.entries, [src, env]);
        assert_eq!(project_dir(&json!({"entries": "no"})), ProjectDir::default());
    }

    #[test]
    fn a_file_is_read_and_a_hidden_one_has_no_text() {
        let v = json!({"project": "hearth", "path": "src/lib.rs", "text": "pub fn a() {}", "binary": false, "sensitive": false, "truncated": true, "size": 4200, "note": "n"});
        let f = file_view(&v);
        assert_eq!((f.path.as_str(), f.text.as_deref(), f.truncated, f.size, f.note.as_deref()), ("src/lib.rs", Some("pub fn a() {}"), true, 4200, Some("n")));
        assert_eq!(file_view(&json!({"text": "KEY=1", "sensitive": true})).text, None);
        assert_eq!(file_view(&json!({"binary": true, "text": null})), FileView { binary: true, ..FileView::default() });
        // Longer than a short text of the PC's, and shown whole all the same.
        assert_eq!(file_view(&json!({"text": "a".repeat(20_000)})).text.map(|t| t.len()), Some(20_000));
        let big = file_view(&json!({"text": "é".repeat(MOST_PATCH)}));
        assert!(big.truncated && big.text.is_some_and(|t| t.len() <= MOST_PATCH));
    }

    #[test]
    fn a_files_lines_come_in_blocks_and_a_huge_one_is_cut() {
        let lines = |n: usize| (0..n).map(|i| format!("{i}\r\n")).collect::<String>();
        let (blocks, cut) = file_blocks(&lines(MOST_IN_A_BLOCK + 1));
        assert!(!cut && blocks.len() == 2 && blocks[0].starts_with("0\n1\n") && blocks[1] == MOST_IN_A_BLOCK.to_string());
        let (blocks, cut) = file_blocks(&lines(MOST_LINES + 5));
        assert!(cut && blocks.len() == MOST_LINES.div_ceil(MOST_IN_A_BLOCK));
        let (long, _) = file_blocks(&format!("\t{}", "x".repeat(2 * MOST_LINE)));
        assert!(long[0].starts_with("    x") && long[0].ends_with('…') && long[0].chars().count() == MOST_LINE + 1);
        assert_eq!(file_blocks(""), (Vec::new(), false));
    }

    #[test]
    fn a_path_is_encoded_for_a_query() {
        assert_eq!(encoded("abc-123_.~"), "abc-123_.~");
        assert_eq!(encoded("src/a b&c=d?e#f+g%.rs"), "src%2Fa%20b%26c%3Dd%3Fe%23f%2Bg%25.rs");
        assert_eq!(encoded("ñ"), "%C3%B1");
    }

    #[test]
    fn a_patch_falls_into_blocks_and_a_huge_one_is_cut() {
        let patch = "diff --git a/q b/q\n--- a/q\n+++ b/q\n@@ -1,3 +1,3 @@\n same\n--- gone\n+\tnew\n+more";
        let b = |k: Line, t: &str| (k, t.to_string());
        let want = [b(Line::About, "diff --git a/q b/q\n--- a/q\n+++ b/q"), b(Line::Place, "@@ -1,3 +1,3 @@"), b(Line::Same, " same"), b(Line::Removed, "--- gone"), b(Line::Added, "+    new\n+more")];
        assert_eq!(patch_blocks(patch), (want.to_vec(), false));
        let (blocks, cut) = patch_blocks(&format!("@@\n{}", "+a\n-b\n".repeat(5_000)));
        assert!(cut && blocks.len() == MOST_BLOCKS);
        let big = diff(&json!({"patch": "é".repeat(MOST_PATCH)}));
        assert!(big.truncated && big.patch.is_some_and(|p| p.len() <= MOST_PATCH));
    }

    #[test]
    fn model_catalog_parses_defensively_and_skips_odd_entries() {
        let v = json!({"providers": [
            {"provider": "anthropic", "label": "Claude", "startable": true, "installed": true, "logged_in": true, "efforts": ["low", "", 7, "high"], "stale": true, "models": [
                {"id": "claude-next", "label": "Claude Next", "efforts": ["low", "high"], "older": false},
                {"id": "claude-old", "older": true},
                {"id": "", "label": "Unnamed"},
                42,
            ]},
            {"provider": "", "startable": true},
            {"provider": "opencode", "startable": "yes"},
        ]});
        let cat = model_catalog(&v);
        assert_eq!(cat.providers.len(), 2);
        let a = &cat.providers[0];
        assert_eq!((a.provider.as_str(), a.label.as_str(), a.startable, a.installed, a.logged_in, a.stale), ("anthropic", "Claude", true, true, true, true));
        assert_eq!(a.efforts, ["low", "high"]);
        assert_eq!(a.models.len(), 2);
        assert_eq!(a.models[0], ModelChoice { id: "claude-next".into(), label: "Claude Next".into(), efforts: vec!["low".into(), "high".into()], older: false });
        assert_eq!(a.models[1], ModelChoice { id: "claude-old".into(), label: "claude-old".into(), efforts: Vec::new(), older: true });
        assert_eq!((cat.providers[1].label.as_str(), cat.providers[1].startable), ("OpenCode", false));
        assert!(model_catalog(&json!({"providers": "bad"})).providers.is_empty());
    }

    #[test]
    fn started_session_requires_done_and_allows_missing_session_id() {
        assert_eq!(started_session(&json!({})), None);
        assert_eq!(started_session(&json!({"done": false, "session_id": "s-42"})), None);
        assert_eq!(started_session(&json!({"session_id": "s-42"})), None);
        let s = started_session(&json!({"done": true, "session_id": "s-42", "branch": "hearth/fix", "note": "Started."})).unwrap();
        assert_eq!(s, StartedSession { session_id: Some("s-42".into()), branch: Some("hearth/fix".into()), note: Some("Started.".into()) });
        let naming = started_session(&json!({"done": true, "session_id": null, "branch": "hearth/fix", "note": "Started; still naming session."})).unwrap();
        assert_eq!(naming, StartedSession { session_id: None, branch: Some("hearth/fix".into()), note: Some("Started; still naming session.".into()) });
        let bare = started_session(&json!({"done": true, "session_id": "", "branch": null, "note": ""})).unwrap();
        assert_eq!(bare, StartedSession { session_id: None, branch: None, note: None });
    }

    #[test]
    fn landing_plan_and_landed_worktree_parse_defensively() {
        let ready = landing_plan(&json!({
            "project": "harbour",
            "branch": "hearth/fix",
            "into": "main",
            "head": "aaa111",
            "base_head": "bbb222",
            "commits": 2,
            "newer": 1,
            "uncommitted": 0,
            "files": [{"path": "src/lib.rs", "added": 5, "removed": 2}, {"path": ""}],
            "total_files": 4,
            "clashes": [],
            "blocked": null,
            "ready": true
        }));
        assert!(ready.ready);
        assert_eq!((ready.commits, ready.newer, ready.uncommitted, ready.total_files, ready.files.len()), (2, 1, 0, 4, 1));
        assert_eq!(ready.files[0], DiffFile { path: "src/lib.rs".into(), added: Some(5), removed: Some(2) });

        // Never ready if clashes, blocked, uncommitted, or missing SHAs are present.
        let clashed = landing_plan(&json!({"head": "a", "base_head": "b", "clashes": ["src/a.rs", ""], "ready": true}));
        assert!(!clashed.ready && clashed.clashes == ["src/a.rs"]);
        let blocked = landing_plan(&json!({"head": "a", "base_head": "b", "blocked": "Session is running", "ready": true}));
        assert!(!blocked.ready && blocked.blocked.as_deref() == Some("Session is running"));
        let dirty = landing_plan(&json!({"head": "a", "base_head": "b", "uncommitted": 1, "ready": true}));
        assert!(!dirty.ready);
        let no_sha = landing_plan(&json!({"head": "", "base_head": "b", "ready": true}));
        assert!(!no_sha.ready);

        let landed = landed_worktree(&json!({"done": true, "into": "main", "branch": "hearth/fix", "note": "Brought in."}));
        assert_eq!(landed, LandedWorktree { done: true, into: Some("main".into()), branch: Some("hearth/fix".into()), note: Some("Brought in.".into()) });
        assert_eq!(landed_worktree(&json!({})), LandedWorktree::default());
    }
}
