use crate::platforms::PlatformId;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Written everywhere as its [`Provider::db_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Provider {
    Google,
    Anthropic,
    OpenCode,
    OpenRouter,
    Mistral,
    Groq,
    GoogleApi,
    /// Vercel AI Gateway.
    Vercel,
    /// An OpenAI-compatible platform the person added in Settings.
    Added(PlatformId),
}

impl Serialize for Provider {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.db_text())
    }
}

impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Provider::from_db_text(&text).ok_or_else(|| serde::de::Error::custom(format!("unknown provider {text:?}")))
    }
}

impl Provider {
    /// The built-in ones. [`HearthConfig::providers`](crate::HearthConfig::providers) has the added ones too.
    pub const ALL: &'static [Provider] = &[
        Provider::Google,
        Provider::Anthropic,
        Provider::OpenCode,
        Provider::OpenRouter,
        Provider::Mistral,
        Provider::Groq,
        Provider::GoogleApi,
        Provider::Vercel,
    ];

    /// The built-in providers, then the added ones among `seen`.
    pub fn all_and(seen: impl IntoIterator<Item = Provider>) -> Vec<Provider> {
        let added: std::collections::BTreeSet<Provider> = seen.into_iter().filter(|p| matches!(p, Provider::Added(_))).collect();
        Self::ALL.iter().copied().chain(added).collect()
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Google => "Google (Antigravity)",
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenCode => "OpenCode",
            Provider::OpenRouter => "OpenRouter",
            Provider::Mistral => "Mistral",
            Provider::Groq => "Groq",
            Provider::GoogleApi => "Google AI Studio",
            Provider::Vercel => "Vercel AI Gateway",
            Provider::Added(p) => p.name(),
        }
    }

    pub fn display_name(self) -> &'static str {
        self.label()
    }

    pub fn short(self) -> &'static str {
        match self {
            Provider::Google => "GOOGLE",
            Provider::Anthropic => "ANTHROPIC",
            Provider::OpenCode => "OPENCODE",
            Provider::OpenRouter => "OPENROUTER",
            Provider::Mistral => "MISTRAL",
            Provider::Groq => "GROQ",
            Provider::GoogleApi => "GEMINI API",
            Provider::Vercel => "VERCEL",
            Provider::Added(p) => p.tag(),
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Provider::Google => "AGY",
            Provider::Anthropic => "CLAUDE",
            Provider::OpenCode => "OC",
            Provider::OpenRouter => "OR",
            Provider::Mistral => "MISTRAL",
            Provider::Groq => "GROQ",
            Provider::GoogleApi => "AI STUDIO",
            Provider::Vercel => "VERCEL",
            Provider::Added(p) => p.tag(),
        }
    }

    pub fn cli_name(self) -> &'static str {
        match self {
            Provider::Google => "agy",
            Provider::Anthropic => "claude",
            Provider::OpenCode => "opencode",
            Provider::OpenRouter => "openrouter",
            Provider::Mistral => "mistral",
            Provider::Groq => "groq",
            Provider::GoogleApi => "google-api",
            Provider::Vercel => "vercel",
            Provider::Added(p) => p.db_text(),
        }
    }

    pub fn cli_label(self) -> &'static str {
        match self {
            Provider::Google => "Google (agy)",
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenCode => "OpenCode (CLI)",
            Provider::OpenRouter => "OpenRouter (API)",
            Provider::Mistral => "Mistral (API)",
            Provider::Groq => "Groq (API)",
            Provider::GoogleApi => "Google AI Studio (API)",
            Provider::Vercel => "Vercel AI Gateway (API)",
            Provider::Added(p) => p.name(),
        }
    }

    /// The provider's text in hearth.db (lowercase, as the v1 tables already store it).
    pub fn db_text(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Anthropic => "anthropic",
            Provider::OpenCode => "opencode",
            Provider::OpenRouter => "openrouter",
            Provider::Mistral => "mistral",
            Provider::Groq => "groq",
            Provider::GoogleApi => "google_api",
            Provider::Vercel => "vercel",
            Provider::Added(p) => p.db_text(),
        }
    }

    /// The inverse of [`Provider::db_text`]; `None` for anything else.
    pub fn from_db_text(s: &str) -> Option<Provider> {
        Self::ALL.iter().copied().find(|p| p.db_text() == s).or_else(|| PlatformId::from_db_text(s).map(Provider::Added))
    }

    /// Case-insensitive parser accepting db_text, cli_name, and common aliases.
    pub fn parse_cli(s: &str) -> Option<Provider> {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" | "agy" | "antigravity" => Some(Provider::Google),
            "anthropic" | "claude" => Some(Provider::Anthropic),
            "opencode" | "oc" => Some(Provider::OpenCode),
            "openrouter" | "or" => Some(Provider::OpenRouter),
            "mistral" => Some(Provider::Mistral),
            "groq" => Some(Provider::Groq),
            "google-api" | "google_api" | "gemini-api" | "aistudio" => Some(Provider::GoogleApi),
            "vercel" | "ai-gateway" => Some(Provider::Vercel),
            other => PlatformId::parse(other).map(Provider::Added),
        }
    }

    pub fn is_subscription(self) -> bool {
        matches!(self, Provider::Google | Provider::Anthropic)
    }

    pub fn is_api_key(self) -> bool {
        !self.is_subscription()
    }

    /// Whether this provider runs locally against a project folder (CLI coding agents).
    /// Pure remote chat APIs need no project folder on disk.
    pub fn uses_folder(self) -> bool {
        matches!(self, Provider::Google | Provider::Anthropic | Provider::OpenCode)
    }

    pub fn other(self) -> Provider {
        match self {
            Provider::Google => Provider::Anthropic,
            Provider::Anthropic => Provider::Google,
            _ => Provider::Anthropic,
        }
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum SessionStatus {
    Answering,
    ToolUse(String),
    Waiting,
    Idle,
    Error(String),
}

impl SessionStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            SessionStatus::Answering | SessionStatus::ToolUse(_) | SessionStatus::Waiting
        )
    }

    pub fn badge(&self) -> String {
        match self {
            SessionStatus::Answering => "ANSWERING".to_string(),
            SessionStatus::ToolUse(t) => format!("TOOL:{t}"),
            SessionStatus::Waiting => "WAITING".to_string(),
            SessionStatus::Idle => "IDLE".to_string(),
            SessionStatus::Error(_) => "ERROR".to_string(),
        }
    }

    pub fn human_label(&self) -> String {
        match self {
            SessionStatus::Answering => "Responding".to_string(),
            SessionStatus::ToolUse(t) => {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    return "Working".to_string();
                }
                match trimmed.to_ascii_lowercase().as_str() {
                    "run_command" | "bash" | "shell" | "terminal" => "Running command".to_string(),
                    "read_file" | "read" | "view_file" | "cat" => "Reading files".to_string(),
                    "edit_file" | "edit" | "write_file" | "write" | "replace_file_content"
                    | "multi_replace_file_content" => "Editing code".to_string(),
                    "grep_search" | "grep" | "glob" | "find_by_name" | "list_dir" => {
                        "Searching codebase".to_string()
                    }
                    "image-generator" | "generate_image" => "Generating image".to_string(),
                    "search_web" | "websearch" | "webfetch" => "Searching web".to_string(),
                    "invoke_subagent" | "agent" | "task" => "Running subagent".to_string(),
                    _ => format!("Running {}", trimmed.replace('_', " ")),
                }
            }
            SessionStatus::Waiting => "Needs input".to_string(),
            SessionStatus::Error(_) => "Error".to_string(),
            SessionStatus::Idle => String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub thinking: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
}

impl TokenUsage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.thinking + self.cache_read + self.cache_creation
    }

    pub fn effective_total(&self) -> u64 {
        self.total()
    }

    pub fn add(&mut self, other: TokenUsage) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.thinking = self.thinking.saturating_add(other.thinking);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_creation = self.cache_creation.saturating_add(other.cache_creation);
    }
}

pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_duration(secs: f64) -> String {
    if secs < 0.0 {
        return "0s".to_string();
    }
    let total = secs.round() as u64;
    if total < 60 {
        if secs < 10.0 && secs > 0.0 {
            format!("{secs:.1}s")
        } else {
            format!("{total}s")
        }
    } else if total < 3600 {
        format!("{}m {:02}s", total / 60, total % 60)
    } else {
        format!("{}h {:02}m", total / 3600, (total % 3600) / 60)
    }
}

pub fn format_ago(ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(t) = ts else {
        return "-".to_string();
    };
    let secs = (now - t).num_seconds().max(0) as u64;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

pub fn format_until(ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(t) = ts else {
        return "-".to_string();
    };
    let secs = (t - now).num_seconds();
    if secs <= 0 {
        return "now".to_string();
    }
    let u = secs as u64;
    if u < 3600 {
        format!("{}m", u / 60)
    } else if u < 86400 {
        format!("{}h {}m", u / 3600, (u % 3600) / 60)
    } else {
        format!("{}d {}h", u / 86400, (u % 86400) / 3600)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagePreview {
    pub role: String,
    pub text: String,
    pub timestamp: Option<DateTime<Utc>>,
    pub tool_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuestionPrompt {
    pub question: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub is_multi_select: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionLifecycle {
    Live,
    Fresh,
    Warm,
    Stale,
    Archived,
}

impl SessionLifecycle {
    pub fn label(self) -> &'static str {
        match self {
            SessionLifecycle::Live => "LIVE",
            SessionLifecycle::Fresh => "ACTIVE",
            SessionLifecycle::Warm => "RECENT",
            SessionLifecycle::Stale => "STALE",
            SessionLifecycle::Archived => "ARCHIVED",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedQueuedMessage {
    pub id: i64,
    pub provider: Provider,
    pub session_id: Option<String>,
    pub repo: String,
    pub cwd: Option<PathBuf>,
    pub prompt: String,
    pub attachments: Vec<PathBuf>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub provider: Provider,
    pub model: String,
    pub title: String,
    pub repo: String,
    pub cwd: Option<PathBuf>,
    pub branch: Option<String>,
    pub status: SessionStatus,
    pub last_role: String,
    pub last_message: String,
    pub recent_messages: Vec<MessagePreview>,
    pub started_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub last_turn_secs: Option<f64>,
    pub active_secs: f64,
    pub turn_count: usize,
    pub tokens: TokenUsage,
    pub images: Vec<PathBuf>,
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub is_subagent: bool,
    #[serde(default)]
    pub pending_questions: Vec<QuestionPrompt>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub custom_title: Option<String>,
    /// What the agent's own live registry says of the process running this session (Claude Code's
    /// `~/.claude/sessions`); `None` when no live process is known. Kept fresh by `hearth serve`.
    #[serde(default)]
    pub live: Option<LiveState>,
    /// Its plan and what it is doing now.
    #[serde(default)]
    pub work: crate::work::Work,
}

/// Whether a session's live process is in a turn or waiting for its next prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveStatus {
    Busy,
    Idle,
}

/// A session's running process, as its agent's live registry reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveState {
    pub status: LiveStatus,
    /// When the status last changed.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// The name the agent's own app shows for the session, if it has one.
    #[serde(default)]
    pub name: Option<String>,
    /// Its turn waits for the person: leave to use a tool, or an answer. Then it is `Busy`, which is all that an older
    /// Hearth reads of it.
    #[serde(default)]
    pub asks: bool,
}

/// For an assistant that starts in a project's folder: Windows' own shell looks for a program in the folder it is in before
/// it looks where programs are installed, so a project with a `node.cmd` would run that in place of node.
pub fn ignore_programs_in_folder(cmd: &mut std::process::Command) {
    cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
}

/// Prevents Windows GUI apps from flashing a console window when spawning background CLI tools.
pub fn hide_console_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// How long a session may lie idle before lists treat it as archived, unless the person set something else. Its files
/// are never touched.
pub const ARCHIVE_AFTER_DAYS: i64 = 7;

thread_local! {
    static ARCHIVE_AFTER: std::cell::Cell<i64> = const { std::cell::Cell::new(ARCHIVE_AFTER_DAYS) };
}

/// The days in force on this thread: a window sets its own as the settings say.
pub fn archive_after_days() -> i64 {
    ARCHIVE_AFTER.get()
}

pub fn set_archive_after_days(days: u32) {
    ARCHIVE_AFTER.set(i64::from(days.clamp(1, 365)));
}

impl SessionRecord {
    pub fn short_id(&self) -> &str {
        // Eight characters, not bytes: an id with non-ASCII text must not slice inside one.
        match self.id.char_indices().nth(8) {
            Some((end, _)) => &self.id[..end],
            None => &self.id,
        }
    }

    pub fn display_title(&self) -> String {
        if let Some(t) = self.custom_title.as_deref() {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        clean_session_title(&self.title)
    }

    /// Classifies a session's lifecycle state across all providers:
    /// - Explicitly archived (`archived == true`) -> `Archived`
    /// - Currently active -> `Live`
    /// - Idle < 24h -> `Fresh`, < 3d -> `Warm`, < [`archive_after_days`] -> `Stale`, then `Archived`
    ///
    /// A session that still waits for an answer is never archived by its age.
    pub fn lifecycle(&self, now: DateTime<Utc>) -> SessionLifecycle {
        if self.archived {
            return SessionLifecycle::Archived;
        }
        if self.status.is_active() {
            return SessionLifecycle::Live;
        }
        let Some(upd) = self.updated_at else {
            return SessionLifecycle::Stale;
        };
        let age_hours = (now - upd).num_hours().max(0);
        if age_hours < 24 {
            SessionLifecycle::Fresh
        } else if age_hours < 24 * 3 {
            SessionLifecycle::Warm
        } else if age_hours < 24 * archive_after_days() || !self.pending_questions.is_empty() {
            SessionLifecycle::Stale
        } else {
            SessionLifecycle::Archived
        }
    }

    /// A finished run of a single turn: a review, a test, a job one agent gave another. Nobody comes back to these, so
    /// lists fold them. Not one that was pinned, renamed or noted, that asks something, or that ended within the hour.
    pub fn is_one_off(&self, now: DateTime<Utc>) -> bool {
        !self.is_subagent
            && self.turn_count <= 1
            && !self.status.is_active()
            && !self.pinned
            && self.custom_title.is_none()
            && self.notes.is_empty()
            && self.pending_questions.is_empty()
            && self.updated_at.is_none_or(|t| (now - t).num_minutes() >= 60)
    }

    pub fn is_stale(&self, now: DateTime<Utc>) -> bool {
        self.lifecycle(now) == SessionLifecycle::Stale
    }

    pub fn is_archived_or_old(&self, now: DateTime<Utc>) -> bool {
        self.lifecycle(now) == SessionLifecycle::Archived
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaBucket {
    pub provider: Provider,
    pub group: String,
    pub id: String,
    pub name: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_time: Option<DateTime<Utc>>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claim {
    pub id: String,
    pub repo: String,
    pub area: String,
    pub provider: Provider,
    pub session_id: Option<String>,
    pub purpose: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimOverlap {
    pub repo: String,
    pub claim_a: String,
    pub area_a: String,
    pub provider_a: Provider,
    pub claim_b: String,
    pub area_b: String,
    pub provider_b: Provider,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildLock {
    pub holder: String,
    pub provider: Option<Provider>,
    pub repo: String,
    pub command: String,
    pub pid: u32,
    pub acquired_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerRun {
    pub run_id: String,
    pub timestamp: DateTime<Utc>,
    pub provider: Provider,
    pub session_id: String,
    pub repo: String,
    pub tag: Option<String>,
    pub model: String,
    pub prompt: String,
    pub response_preview: String,
    pub status: String,
    pub duration_secs: f64,
    pub tokens: TokenUsage,
    pub images: Vec<PathBuf>,
    pub handoff_from: Option<String>,
    /// A boxed agy run's mode, worktree and the check after it (`agy_box`); absent on every other run, and on
    /// records written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boxed: Option<crate::agy_box::BoxedRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalleryImage {
    pub path: PathBuf,
    pub name: String,
    pub repo: String,
    pub provider: Provider,
    pub session_id: String,
    pub prompt: String,
    pub modified_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoGroup {
    pub name: String,
    pub path: Option<PathBuf>,
    pub google_sessions: Vec<SessionRecord>,
    pub anthropic_sessions: Vec<SessionRecord>,
    #[serde(default)]
    pub other_sessions: Vec<SessionRecord>,
    pub claims: Vec<Claim>,
    pub google_tokens: TokenUsage,
    pub anthropic_tokens: TokenUsage,
    #[serde(default)]
    pub other_tokens: TokenUsage,
    pub active_google: usize,
    pub active_anthropic: usize,
    #[serde(default)]
    pub active_other: usize,
}

impl RepoGroup {
    pub fn all_sessions(&self) -> Vec<&SessionRecord> {
        self.google_sessions
            .iter()
            .chain(self.anthropic_sessions.iter())
            .chain(self.other_sessions.iter())
            .collect()
    }

    pub fn active_count(&self) -> usize {
        self.active_google + self.active_anthropic + self.active_other
    }

    pub fn total_sessions(&self) -> usize {
        self.google_sessions.len() + self.anthropic_sessions.len() + self.other_sessions.len()
    }

    pub fn total_tokens(&self) -> u64 {
        self.google_tokens.total() + self.anthropic_tokens.total() + self.other_tokens.total()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub generated_at: DateTime<Utc>,
    pub repos: Vec<RepoGroup>,
    pub all_sessions: Vec<SessionRecord>,
    pub quota: Vec<QuotaBucket>,
    pub claims: Vec<Claim>,
    pub overlaps: Vec<ClaimOverlap>,
    pub build_lock: Option<BuildLock>,
    pub ledger_runs: Vec<LedgerRun>,
    pub gallery: Vec<GalleryImage>,
}

/// A session's last turn and active time, as every view shows them (the desktop's Inspector and Board). The transcript gives them, but when Hearth ran the last
/// turn itself its run ledger has the wall-clock time the user waited (the CLI starting, signing in and writing
/// out included), which the transcript cannot see: that wins when it is longer. A stopped turn may leave nothing at all in
/// the transcript, so the active time is never less than Hearth's own runs took.
pub fn session_times(sel: &SessionRecord, ledger_runs: &[LedgerRun]) -> (Option<f64>, f64) {
    let transcript_turn = sel.last_turn_secs;
    let latest_run = ledger_runs
        .iter()
        .filter(|r| r.session_id == sel.id && r.duration_secs > 0.0)
        .max_by_key(|r| r.timestamp);
    // The run covers the last turn when it ended no earlier than the transcript's last step (a little slack for
    // clocks and the CLI's last write).
    let covers_last_turn = |r: &&LedgerRun| {
        sel.updated_at.is_none_or(|u| r.timestamp >= u - chrono::Duration::seconds(5))
    };
    let in_hearth: f64 = ledger_runs.iter().filter(|r| r.session_id == sel.id).map(|r| r.duration_secs.max(0.0)).sum();
    let (turn, active) = match latest_run.filter(covers_last_turn) {
        Some(run) if run.duration_secs > transcript_turn.unwrap_or(0.0) => {
            let extra = run.duration_secs - transcript_turn.unwrap_or(0.0);
            (Some(run.duration_secs), sel.active_secs + extra)
        }
        _ => (transcript_turn, sel.active_secs),
    };
    (turn, active.max(in_hearth))
}

impl WorkspaceSnapshot {
    /// A run of `id` ended at `at`. One that was stopped leaves no end in its transcript, which then reads as a turn that goes
    /// on. `false` once something newer was written there: another app has the session, and the transcript is right.
    pub fn settle(&mut self, id: &str, at: DateTime<Utc>) -> bool {
        let Some(s) = self.all_sessions.iter_mut().find(|s| s.id == id) else { return true };
        // The program's last lines may land a moment after its end was seen.
        if s.updated_at.is_some_and(|u| u > at + chrono::Duration::seconds(3)) {
            return false;
        }
        if !matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_)) {
            return true;
        }
        let over = |s: &mut SessionRecord| {
            s.status = SessionStatus::Idle;
            s.live = None;
            s.work.settle();
        };
        over(s);
        for repo in &mut self.repos {
            for (group, active) in [
                (&mut repo.google_sessions, &mut repo.active_google),
                (&mut repo.anthropic_sessions, &mut repo.active_anthropic),
                (&mut repo.other_sessions, &mut repo.active_other),
            ] {
                for s in group.iter_mut().filter(|s| s.id == id && s.status.is_active()) {
                    over(s);
                    *active = active.saturating_sub(1);
                }
            }
        }
        true
    }

    pub fn active_count(&self, provider: Provider) -> usize {
        self.all_sessions
            .iter()
            .filter(|s| s.provider == provider && s.status.is_active())
            .count()
    }

    pub fn total_count(&self, provider: Provider) -> usize {
        self.all_sessions
            .iter()
            .filter(|s| s.provider == provider)
            .count()
    }

    pub fn total_tokens(&self, provider: Provider) -> TokenUsage {
        let mut acc = TokenUsage::default();
        for s in self.all_sessions.iter().filter(|s| s.provider == provider) {
            acc.add(s.tokens);
        }
        acc
    }

    pub fn find_session(&self, id_or_prefix: &str) -> Option<&SessionRecord> {
        self.all_sessions
            .iter()
            .find(|s| s.id == id_or_prefix || s.id.starts_with(id_or_prefix))
    }
}

pub fn safe_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub fn truncate_clean(s: &str, max_chars: usize) -> String {
    let single_line: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::new();
    for (i, ch) in single_line.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub fn clean_session_title(raw: &str) -> String {
    let is_xml_tag = |inner: &str| {
        !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '/'))
    };
    let mut s = raw.trim();
    // A background task's report, which some saved sessions still have as their name.
    if s.starts_with("<task-notification>") {
        s = "";
    }
    while let Some(rest) = s.strip_prefix('<') {
        if let Some(end) = rest.find('>') {
            if is_xml_tag(&rest[..end]) {
                s = rest[end + 1..].trim();
                continue;
            }
        }
        break;
    }
    while let Some(head) = s.strip_suffix('>') {
        if let Some(start) = head.rfind('<') {
            if head[start + 1..].starts_with('/') && is_xml_tag(&head[start + 1..]) {
                s = head[..start].trim();
                continue;
            }
        }
        break;
    }
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut body = collapsed.as_str();
    const PREFIXES: &[&str] = &["/plan ", "/goal ", "/boost ", "/grill-me ", "/teamwork "];
    loop {
        let lower = body.to_ascii_lowercase();
        if let Some(p) = PREFIXES.iter().find(|p| lower.starts_with(*p)) {
            body = body[p.len()..].trim_start();
        } else {
            break;
        }
    }
    if body.is_empty() {
        "Untitled session".to_string()
    } else {
        truncate_clean(body, 96)
    }
}

fn title_case(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn normalize_model_name(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "unknown".to_string();
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("nano-banana") || lower.contains("image-generator") {
        return "Nano Banana".to_string();
    }
    if let Some(at) = lower.find("gemini-") {
        // "gemini-4-neon-high" is "Gemini 4 Neon (High)": what follows the tier or a build number is left out.
        let mut name = Vec::new();
        for w in lower[at..].split('-') {
            if name.len() > 1 && crate::model_catalog::Effort::is_level(w) {
                return format!("{} ({})", name.join(" "), title_case(w));
            }
            if w.len() > 2 && w.chars().all(|c| c.is_ascii_digit()) {
                break;
            }
            name.push(title_case(w));
        }
        return name.join(" ");
    }
    if let Some(rest) = lower.strip_prefix("claude-") {
        let parts: Vec<&str> = rest.split('-').collect();
        if let Some(&family) = parts.first() {
            let fam = title_case(family);
            let ver: Vec<&str> = parts[1..]
                .iter()
                .copied()
                .take_while(|p| p.chars().all(|c| c.is_ascii_digit()) && p.len() <= 2)
                .collect();
            if !ver.is_empty() {
                return format!("Claude {fam} {}", ver.join("."));
            }
            return format!("Claude {fam}");
        }
    }
    t.to_string()
}

/// Extract valid-looking image file paths (`.png`, `.jpg`, `.jpeg`, `.webp`) referenced in text or tool args.
pub fn extract_png_paths(text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Look for Windows drive paths like `C:\...` or `D:/...`, explicitly skipping
        // URI schemes such as `file:///D:/...` where `e:/` would otherwise look like `E:`.
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let not_uri_scheme = !(i + 3 < bytes.len() && bytes[i + 2] == b'/' && bytes[i + 3] == b'/');
        let is_drive = prev_ok
            && not_uri_scheme
            && i + 2 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/');
        if is_drive {
            let start = i;
            let mut j = i;
            while j < bytes.len() {
                let c = bytes[j];
                if matches!(c, b'"' | b'\'' | b'\n' | b'\r' | b'<' | b'>' | b'|' | b')' | b']' | b'`' | b',' | b';') {
                    break;
                }
                j += 1;
            }
            let candidate = text[start..j].trim().replace("\\\\", "\\");
            let low = candidate.to_ascii_lowercase();
            let hit = [".png", ".jpg", ".jpeg", ".webp"]
                .iter()
                .filter_map(|ext| low.find(ext).map(|pos| pos + ext.len()))
                .min();
            if let Some(end) = hit {
                let slice = &candidate[..end];
                // Skip code format-string templates or globs like `shot_{i:02}.png` or `*.png`.
                if !slice.contains(['{', '}', '*', '?']) {
                    let pb = PathBuf::from(slice);
                    if !found.contains(&pb) {
                        found.push(pb);
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    found
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
