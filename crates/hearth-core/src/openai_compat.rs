//! Unified OpenAI-compatible SSE adapter and Hearth-native JSONL session store for API providers
//! (`OpenRouter`, `Mistral`, `Groq`, `GoogleApi`, `Vercel` AI Gateway, and `OpenCode` Zen fallback).

use crate::config::HearthConfig;
use crate::history::HistoryMessage;
use crate::ledger::Ledger;
use crate::mailbox::DeliveryRoute;
use crate::model::{
    clean_session_title, extract_png_paths, truncate_clean, LedgerRun, MessagePreview, Provider,
    SessionRecord, SessionStatus, TokenUsage,
};
use crate::paths::HearthPaths;
use crate::repo::{resolve_repo_name, KnownRepo};
use crate::run_control::{RunControl, RunOutcome};
use crate::run_mode::RunMode;
use crate::runner::{validate_session_id, RunEvent, RunRequest, RunResult};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// An answer never ends by itself with some; the first is all that is read of one, the second its words.
const MOST_ANSWER: u64 = 256 << 20;
const MOST_TEXT: usize = 4_000_000;

const OPENROUTER_HEADERS: &[(&str, &str)] = &[
    ("HTTP-Referer", "https://hearth.local"),
    ("X-Title", "Hearth"),
];

#[derive(Debug, Clone, Copy)]
pub struct ApiProviderPreset {
    pub provider: Provider,
    pub base_url: &'static str,
    pub extra_headers: &'static [(&'static str, &'static str)],
}

impl ApiProviderPreset {
    /// Where the provider lists its models: beside its chat address.
    pub fn models_url(&self) -> String {
        format!("{}/models", self.base_url.trim_end_matches("/chat/completions"))
    }
}

/// OpenCode's addresses, each with what its own program puts before the names of the models there: the Go plan, then
/// pay as you go.
pub(crate) const OPENCODE_GO: (&str, &str) = ("opencode-go/", "https://opencode.ai/inference/go/v1");
pub(crate) const OPENCODE_ZEN: (&str, &str) = ("opencode/", "https://opencode.ai/zen/v1");

/// Where a message for `model` goes, and what the model is called there.
pub(crate) fn route<'a>(preset: &ApiProviderPreset, model: &'a str) -> (String, &'a str) {
    if preset.provider == Provider::OpenCode {
        for (before, base) in [OPENCODE_GO, OPENCODE_ZEN] {
            if let Some(name) = model.strip_prefix(before) {
                return (format!("{base}/chat/completions"), name);
            }
        }
    }
    (preset.base_url.to_string(), model)
}

pub fn preset_for(provider: Provider) -> Option<ApiProviderPreset> {
    match provider {
        Provider::OpenRouter => Some(ApiProviderPreset {
            provider,
            base_url: "https://openrouter.ai/api/v1/chat/completions",
            extra_headers: OPENROUTER_HEADERS,
        }),
        Provider::Mistral => Some(ApiProviderPreset {
            provider,
            base_url: "https://api.mistral.ai/v1/chat/completions",
            extra_headers: &[],
        }),
        Provider::Groq => Some(ApiProviderPreset {
            provider,
            base_url: "https://api.groq.com/openai/v1/chat/completions",
            extra_headers: &[],
        }),
        Provider::GoogleApi => Some(ApiProviderPreset {
            provider,
            base_url: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            extra_headers: &[],
        }),
        Provider::Vercel => Some(ApiProviderPreset {
            provider,
            base_url: "https://ai-gateway.vercel.sh/v1/chat/completions",
            extra_headers: &[],
        }),
        Provider::Added(p) => Some(ApiProviderPreset { provider, base_url: p.chat_url()?, extra_headers: &[] }),
        Provider::OpenCode => Some(ApiProviderPreset {
            provider,
            base_url: "https://opencode.ai/zen/v1/chat/completions",
            extra_headers: &[],
        }),
        Provider::Google | Provider::Anthropic => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NativeJsonlLine {
    role: String,
    content: String,
    timestamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<TokenUsage>,
}

/// Returns `<state_dir>/sessions/<provider.db_text()>/<session_id>.jsonl`.
pub fn native_session_path(state_dir: &Path, provider: Provider, session_id: &str) -> PathBuf {
    state_dir
        .join("sessions")
        .join(provider.db_text())
        .join(format!("{session_id}.jsonl"))
}

/// Finds an existing Hearth-native session file under any API provider folder when continuing a conversation on a
/// different API provider, falling back to [`native_session_path`] for a brand-new session.
pub fn find_native_session_path(state_dir: &Path, provider: Provider, session_id: &str) -> PathBuf {
    let direct = native_session_path(state_dir, provider, session_id);
    if direct.is_file() {
        return direct;
    }
    let target = format!("{session_id}.jsonl");
    if let Ok(entries) = fs::read_dir(state_dir.join("sessions")) {
        for entry in entries.flatten() {
            let candidate = entry.path().join(&target);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    direct
}

/// Generates a filesystem-safe unique Hearth-native session id for a provider.
pub fn new_native_session_id(provider: Provider) -> String {
    let millis = Utc::now().timestamp_millis();
    format!("{}-{millis}", provider.db_text().replace('_', "-"))
}

/// Appends one user + assistant turn to the Hearth-native JSONL session log.
#[allow(clippy::too_many_arguments)]
pub fn append_native_turn(
    state_dir: &Path,
    provider: Provider,
    session_id: &str,
    repo: &str,
    cwd: Option<&Path>,
    model: &str,
    prompt: &str,
    assistant_text: &str,
    tokens: TokenUsage,
    timestamp: DateTime<Utc>,
) -> Result<PathBuf, String> {
    let cwd_str = cwd.map(|p| p.to_string_lossy().to_string());
    let ts_str = timestamp.to_rfc3339();
    let user_line = NativeJsonlLine {
        role: "user".to_string(),
        content: prompt.to_string(),
        timestamp: ts_str.clone(),
        model: None,
        provider: Some(provider.db_text().to_string()),
        repo: Some(repo.to_string()),
        cwd: cwd_str.clone(),
        tokens: None,
    };
    let assistant_line = NativeJsonlLine {
        role: "assistant".to_string(),
        content: assistant_text.to_string(),
        timestamp: ts_str,
        model: (!model.is_empty()).then(|| model.to_string()),
        provider: Some(provider.db_text().to_string()),
        repo: Some(repo.to_string()),
        cwd: cwd_str,
        tokens: Some(tokens),
    };
    append_lines(state_dir, provider, session_id, &[user_line, assistant_line])
}

fn append_lines(state_dir: &Path, provider: Provider, session_id: &str, lines: &[NativeJsonlLine]) -> Result<PathBuf, String> {
    validate_session_id(session_id)?;
    let path = find_native_session_path(state_dir, provider, session_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let mut text = String::new();
    for line in lines {
        text.push_str(&serde_json::to_string(line).map_err(|e| e.to_string())?);
        text.push('\n');
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// The role of a line that says why a message got no answer, or only a part of one. It is shown, never sent.
pub const ROLE_ERROR: &str = "error";

/// Adds what the person wrote. What had no answer yet goes with it: some providers refuse two of these in a row.
fn push_user(messages: &mut Vec<Value>, text: &str) {
    if let Some(last) = messages.last_mut().filter(|m| m["role"] == "user") {
        let before = last["content"].as_str().unwrap_or_default();
        if before.trim() != text.trim() {
            last["content"] = json!(format!("{before}\n\n{text}"));
        }
        return;
    }
    messages.push(json!({ "role": "user", "content": text }));
}

/// Scans `<state_dir>/sessions/<provider>/*.jsonl` for all non-subscription providers.
pub fn scan_hearth_native_sessions(
    state_dir: &Path,
    known_repos: &[KnownRepo],
    now: DateTime<Utc>,
) -> Vec<SessionRecord> {
    let sessions_root = state_dir.join("sessions");
    if !sessions_root.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // The added platforms by their folders, so one removed since keeps its sessions.
    let folders = fs::read_dir(&sessions_root).into_iter().flatten().flatten();
    let kept = folders.filter_map(|e| Provider::from_db_text(e.file_name().to_str()?));
    for provider in Provider::all_and(kept) {
        if !provider.is_api_key() {
            continue;
        }
        let dir = sessions_root.join(provider.db_text());
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") || !path.is_file() {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(rec) = parse_hearth_native_jsonl(provider, stem, &path, known_repos, now) {
                out.push(rec);
            }
        }
    }
    out
}

/// Parses a single Hearth-native JSONL file into a [`SessionRecord`].
pub fn parse_hearth_native_jsonl(
    provider: Provider,
    id: &str,
    path: &Path,
    known_repos: &[KnownRepo],
    _now: DateTime<Utc>,
) -> Option<SessionRecord> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut active_provider = provider;
    let mut title = String::new();
    let mut model = String::new();
    let mut repo_hint: Option<String> = None;
    let mut cwd: Option<PathBuf> = None;
    let mut started_at: Option<DateTime<Utc>> = None;
    let mut updated_at: Option<DateTime<Utc>> = None;
    let mut last_role = String::new();
    let mut last_message = String::new();
    let mut recent_messages: Vec<MessagePreview> = Vec::new();
    let mut turn_count = 0usize;
    let mut tokens = TokenUsage::default();
    let mut images: Vec<PathBuf> = Vec::new();
    let mut saw_any = false;
    let mut failed: Option<String> = None;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<NativeJsonlLine>(trimmed) else {
            continue;
        };
        saw_any = true;
        let ts = DateTime::parse_from_rfc3339(&entry.timestamp)
            .ok()
            .map(|d| d.with_timezone(&Utc));
        if started_at.is_none() {
            started_at = ts;
        }
        if ts.is_some() {
            updated_at = ts;
        }
        if repo_hint.is_none() {
            if let Some(r) = entry.repo.as_deref().filter(|s| !s.trim().is_empty()) {
                repo_hint = Some(r.to_string());
            }
        }
        if cwd.is_none() {
            if let Some(c) = entry.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
                cwd = Some(PathBuf::from(c));
            }
        }
        if let Some(m) = entry.model.as_deref().filter(|s| !s.trim().is_empty()) {
            model = m.to_string();
        }
        if let Some(p) = entry.provider.as_deref().and_then(Provider::from_db_text) {
            active_provider = p;
        }
        if let Some(tok) = entry.tokens {
            tokens.add(tok);
        }
        if entry.role == "user" {
            turn_count += 1;
            if title.is_empty() && !entry.content.trim().is_empty() {
                title = clean_session_title(&entry.content);
            }
        }
        for img in extract_png_paths(&entry.content) {
            if !images.contains(&img) {
                images.push(img);
            }
        }
        last_role = entry.role.clone();
        last_message = truncate_clean(&entry.content, 240);
        failed = (entry.role == ROLE_ERROR).then(|| last_message.clone());
        recent_messages.push(MessagePreview {
            role: entry.role,
            text: truncate_clean(&entry.content, 300),
            timestamp: ts,
            tool_name: None,
        });
        if recent_messages.len() > 8 {
            recent_messages.remove(0);
        }
    }

    if !saw_any {
        return None;
    }
    let repo = repo_hint
        .filter(|r| r != "global")
        .unwrap_or_else(|| resolve_repo_name(cwd.as_deref(), Some(&title), known_repos));
    if model.is_empty() {
        model = provider.cli_name().to_string();
    }
    if title.is_empty() {
        title = "Untitled session".to_string();
    }

    Some(SessionRecord {
        id: id.to_string(),
        provider: active_provider,
        model,
        title,
        repo,
        cwd,
        branch: None,
        status: failed.map_or(SessionStatus::Idle, SessionStatus::Error),
        last_role,
        last_message,
        recent_messages,
        started_at,
        updated_at,
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count,
        tokens,
        images,
        source_path: Some(path.to_path_buf()),
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    })
}

/// Parses a single Hearth-native JSONL object for paged history viewing.
pub fn parse_native_history_value(
    v: &Value,
    byte_start: u64,
    byte_end: u64,
) -> Option<HistoryMessage> {
    let role = v.get("role").and_then(|x| x.as_str())?.to_string();
    let text = v.get("content").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if text.trim().is_empty() {
        return None;
    }
    let timestamp = v
        .get("timestamp")
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let model = v
        .get("model")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let provider = v
        .get("provider")
        .and_then(|x| x.as_str())
        .and_then(Provider::from_db_text);
    Some(HistoryMessage {
        byte_start,
        byte_end,
        role,
        text,
        timestamp,
        tool_name: None,
        model,
        provider,
    })
}

/// Reads all messages from a Hearth-native JSONL session file for resume context or history display.
pub fn read_native_history(path: &Path) -> Vec<HistoryMessage> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut reader = BufReader::new(file);
    let mut out = Vec::new();
    let mut offset = 0u64;
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            break;
        };
        if n == 0 {
            break;
        }
        let start = offset;
        offset += n as u64;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(msg) = parse_native_history_value(&v, start, offset) {
                out.push(msg);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseDelta {
    pub content: Option<String>,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub done: bool,
    /// Why the provider stops here, in its words.
    pub error: Option<String>,
}

/// Parses one Server-Sent Events line from an OpenAI-compatible chat completions stream.
pub fn parse_sse_line(line: &str) -> Option<SseDelta> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix("data:")?.trim();
    if payload.is_empty() {
        return None;
    }
    if payload == "[DONE]" {
        return Some(SseDelta {
            done: true,
            ..SseDelta::default()
        });
    }
    let v: Value = serde_json::from_str(payload).ok()?;
    if v.get("error").is_some_and(|e| !e.is_null()) {
        return Some(SseDelta { error: Some(payload.to_string()), ..SseDelta::default() });
    }
    let model = v
        .get("model")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let content = v
        .pointer("/choices/0/delta/content")
        .or_else(|| v.pointer("/choices/0/message/content"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let usage = v.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let output_tokens = usage
        .and_then(|u| u.get("completion_tokens").or_else(|| u.get("output_tokens")))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);

    if content.is_none() && model.is_none() && input_tokens == 0 && output_tokens == 0 {
        return None;
    }
    Some(SseDelta {
        content,
        model,
        input_tokens,
        output_tokens,
        ..SseDelta::default()
    })
}

/// Default output token cap sent to OpenRouter so it does not pre-reserve a model's entire 128k+ context window
/// against a small credit balance and reject short prompts with HTTP 402.
const OPENROUTER_DEFAULT_MAX_TOKENS: u64 = 8_192;
const OPENROUTER_MIN_AFFORD_TOKENS: u64 = 256;

/// Extracts `<N>` from OpenRouter's 402 body ("...can only afford <N>...").
pub(crate) fn affordable_tokens(err_body: &str) -> Option<u64> {
    let lower = err_body.to_ascii_lowercase();
    let rest = lower.split_once("can only afford ")?.1;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

/// Computes a safe retry `max_tokens` when OpenRouter rejects with HTTP 402 and names how many tokens the account can
/// still afford; returns `None` when the balance cannot even afford a short answer.
pub(crate) fn retry_max_tokens(err_body: &str, attempted: u64) -> Option<u64> {
    let afford = affordable_tokens(err_body)?;
    if afford < OPENROUTER_MIN_AFFORD_TOKENS || afford >= attempted {
        return None;
    }
    Some(afford.saturating_sub(64).max(OPENROUTER_MIN_AFFORD_TOKENS).min(afford))
}

fn looks_like_credit_exhaustion(code: u16, err_body: &str) -> bool {
    if code == 402 {
        return true;
    }
    let lower = err_body.to_ascii_lowercase();
    lower.contains("creditserror") || lower.contains("insufficient balance") || lower.contains("requires more credits")
}

/// The most a prompt carries of other agents' messages; the rest waits for the next one.
const MAX_MAIL_CHARS: usize = 16_000;

/// What waits in `session`'s mailbox, each message whole and in its frame, with the ids of those it holds.
fn waiting_messages(db: &crate::db::HearthDb, session: &str) -> Option<(String, Vec<i64>)> {
    let unread = db.read_inbox(session, false, false, Utc::now()).ok()?;
    let (mut text, mut ids) = (String::new(), Vec::new());
    for m in &unread {
        let framed = crate::mailbox::framed(m);
        if !ids.is_empty() && text.chars().count() + framed.chars().count() > MAX_MAIL_CHARS {
            break;
        }
        text.push_str(&framed);
        ids.push(m.id);
    }
    (!ids.is_empty()).then_some((text, ids))
}

/// Executes a streaming chat-completions request against an OpenAI-compatible provider,
/// persists the turn in Hearth-native JSONL, and appends a [`LedgerRun`].
pub fn execute_openai_compat_run(
    paths: &HearthPaths,
    req: &RunRequest,
    tx: Option<Sender<RunEvent>>,
    control: Option<RunControl>,
) -> Result<RunResult, String> {
    let started = Instant::now();
    let preset = preset_for(req.provider)
        .ok_or_else(|| format!("{} has no OpenAI-compatible address in Hearth's settings", req.provider.label()))?;
    let cfg = HearthConfig::load(paths);
    let keys_dir = cfg.effective_keys_dir();
    let key = crate::platforms::key_to_send(req.provider, keys_dir.as_deref())?;

    let session_id = match req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(sid) => {
            validate_session_id(sid)?;
            sid.to_string()
        }
        None => new_native_session_id(req.provider),
    };
    let model = [req.model.as_deref().unwrap_or_default(), &cfg.provider(req.provider).default_model]
        .into_iter()
        .map(str::trim)
        .find(|m| !m.is_empty())
        .ok_or_else(|| format!("Choose a model for {} first", req.provider.label()))?
        .to_string();

    emit(&tx, RunEvent::Started { provider: req.provider, repo: req.repo.clone() });
    emit(&tx, RunEvent::SessionKnown(session_id.clone()));
    emit(&tx, RunEvent::Model(model.clone()));
    emit(&tx, RunEvent::Status(SessionStatus::Answering));

    let mut messages: Vec<Value> = Vec::new();
    if req.mode == RunMode::Plan {
        messages.push(json!({
            "role": "system",
            "content": "You are in Plan mode. Analyze carefully and propose a clear plan without assuming edits have been applied."
        }));
    }
    let session_path = find_native_session_path(&paths.hearth_state_dir, req.provider, &session_id);
    if session_path.is_file() {
        for msg in read_native_history(&session_path) {
            match msg.role.as_str() {
                "user" => push_user(&mut messages, &msg.text),
                "assistant" | "system" => messages.push(json!({ "role": msg.role, "content": msg.text })),
                _ => {}
            }
        }
    }
    // No hook reaches an API session: what other agents wrote it goes with the prompt, and counts as read once the
    // provider has answered.
    let mailbox = req.session_id.as_ref().and_then(|_| crate::db::HearthDb::open(paths).ok());
    let mail = mailbox.as_ref().and_then(|db| waiting_messages(db, &session_id));
    let prompt = match &mail {
        Some((text, _)) => format!("{text}\n{}", req.prompt),
        None => req.prompt.clone(),
    };
    push_user(&mut messages, &prompt);

    // Kept from here on: whatever becomes of the answer, what was asked is not lost.
    let keep = |role: &str, text: &str, model: Option<&str>, tokens: Option<TokenUsage>| {
        let line = NativeJsonlLine {
            role: role.to_string(),
            content: text.to_string(),
            timestamp: Utc::now().to_rfc3339(),
            model: model.map(str::to_string),
            provider: Some(req.provider.db_text().to_string()),
            repo: Some(req.repo.clone()),
            cwd: req.cwd.as_deref().map(|p| p.to_string_lossy().to_string()),
            tokens,
        };
        let _ = append_lines(&paths.hearth_state_dir, req.provider, &session_id, &[line]);
    };
    keep("user", &req.prompt, Some(&model), None);
    // Some answer with the key they were given: it is neither shown nor written down.
    let without_key = |text: String| match key.as_ref().map(|k| k.expose().trim()) {
        None | Some("") => text,
        Some(key) => text.replace(key, "[your key]"),
    };
    let refused = |why: String| {
        let why = without_key(why);
        keep(ROLE_ERROR, &why, Some(&model), None);
        Err(why)
    };

    let (url, called) = route(&preset, &model);
    let mut body = json!({
        "model": called,
        "messages": messages,
        "stream": true,
    });
    if req.provider != Provider::Mistral {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if req.provider == Provider::OpenRouter {
        body["max_tokens"] = json!(OPENROUTER_DEFAULT_MAX_TOKENS);
    }

    let agent = ureq::Agent::config_builder()
        // A long answer may take its time; a silent line may not.
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(300)))
        .timeout_per_read(Some(Duration::from_secs(180)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let send_once = |payload: &Value| {
        let mut request = agent.post(&url).header("Content-Type", "application/json");
        if let Some(key) = &key {
            request = request.header("Authorization", &format!("Bearer {}", key.expose()));
        }
        for (k, v) in preset.extra_headers {
            request = request.header(*k, *v);
        }
        if req.provider == Provider::OpenCode {
            // Its Go plan answers only an app that says its name and keeps one id for a conversation.
            request = request.header("User-Agent", concat!("hearth/", env!("CARGO_PKG_VERSION"))).header("x-opencode-session", &session_id);
        }
        request.send_json(payload)
    };

    let mut resp = match send_once(&body) {
        Ok(resp) => resp,
        Err(e) => return refused(format!("{} could not be reached: {e}", req.provider.label())),
    };

    let mut status = resp.status();
    if !status.is_success() {
        let mut code = status.as_u16();
        let mut err_body = resp.body_mut().read_to_string().unwrap_or_default();
        if req.provider == Provider::OpenRouter && code == 402 {
            if let Some(capped) = retry_max_tokens(&err_body, OPENROUTER_DEFAULT_MAX_TOKENS) {
                body["max_tokens"] = json!(capped);
                if let Ok(retried) = send_once(&body) {
                    resp = retried;
                    status = resp.status();
                    if !status.is_success() {
                        code = status.as_u16();
                        err_body = resp.body_mut().read_to_string().unwrap_or_default();
                    }
                }
            }
        }
        if !status.is_success() {
            if looks_like_credit_exhaustion(code, &err_body) {
                crate::provider_limits::note_credit_exhausted(paths, req.provider);
            }
            return refused(refusal(req.provider.label(), code, &err_body));
        }
    }
    if let (Some(db), Some((_, ids))) = (&mailbox, &mail) {
        let _ = db.mark_delivered(&session_id, ids, Some(DeliveryRoute::PromptHook), true, Utc::now());
    }
    crate::provider_limits::clear_credit_exhausted(paths, req.provider);
    let limits = resp.headers().iter().filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?)));
    crate::provider_limits::note_headers(paths, req.provider, &model, limits);

    let reader = BufReader::new(resp.into_body().into_reader().take(MOST_ANSWER));
    let mut full_text = String::new();
    let mut reported_model = model;
    let mut tokens = TokenUsage::default();
    let mut stopped = false;
    let mut cut: Option<String> = None;

    for line in reader.lines() {
        if control.as_ref().is_some_and(RunControl::is_stop_requested) {
            stopped = true;
            break;
        }
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                cut = Some(format!("The connection to {} was lost before the end: {e}", req.provider.label()));
                break;
            }
        };
        let Some(delta) = parse_sse_line(&line) else {
            continue;
        };
        if let Some(said) = delta.error {
            cut = Some(without_key(refusal(req.provider.label(), error_code(&said), &said)));
            break;
        }
        if let Some(m) = delta.model {
            if m != reported_model {
                reported_model = m.clone();
                emit(&tx, RunEvent::Model(m));
            }
        }
        if delta.input_tokens > 0 {
            tokens.input = tokens.input.max(delta.input_tokens);
        }
        if delta.output_tokens > 0 {
            tokens.output = tokens.output.max(delta.output_tokens);
        }
        if let Some(chunk) = delta.content {
            if full_text.len() + chunk.len() > MOST_TEXT {
                cut = Some(format!("{} went on and on: Hearth stopped it after {} million characters.", req.provider.label(), MOST_TEXT / 1_000_000));
                break;
            }
            full_text.push_str(&chunk);
            emit(&tx, RunEvent::Delta(chunk));
        }
        if delta.done {
            break;
        }
    }

    let duration_secs = started.elapsed().as_secs_f64();
    if !stopped && cut.is_none() && full_text.trim().is_empty() {
        cut = Some(format!("{} ended its answer without a word.", req.provider.label()));
    }
    let outcome = if stopped {
        RunOutcome::StoppedByUser
    } else if cut.is_some() {
        RunOutcome::Failed { exit_code: None }
    } else {
        RunOutcome::Completed
    };
    let images = extract_png_paths(&full_text);
    let now = Utc::now();

    if !full_text.trim().is_empty() {
        keep("assistant", &full_text, Some(&reported_model), Some(tokens));
    }
    if let Some(why) = &cut {
        keep(ROLE_ERROR, why, None, None);
    }

    let run = LedgerRun {
        run_id: format!("run-{}", now.timestamp_millis()),
        timestamp: now,
        provider: req.provider,
        session_id,
        repo: req.repo.clone(),
        tag: req.tag.clone(),
        model: reported_model,
        prompt: req.prompt.clone(),
        response_preview: truncate_clean(&full_text, 400),
        status: outcome.ledger_status("OK"),
        duration_secs,
        tokens,
        images,
        handoff_from: req.handoff_from.clone(),
        boxed: None,
    };

    let ledger = Ledger::new(paths.clone());
    let _ = ledger.append_run(&run);
    if let Some(why) = cut {
        return Err(why);
    }
    emit(&tx, RunEvent::Finished { run: run.clone(), outcome });
    Ok(RunResult { run, outcome, reply: full_text })
}

/// Why a provider refused a message: its own words first, then what the person can do.
fn refusal(who: &str, code: u16, body: &str) -> String {
    let said = truncate_clean(&error_text(body), 300);
    let number = if code == 0 { String::new() } else { format!(" (error {code})") };
    let said = if said.trim().is_empty() { format!("{who} answered with an error{number}.") } else { format!("{who} says: {}{number}", said.trim()) };
    let lower = body.to_ascii_lowercase();
    let next = if lower.contains("freeusagelimit") {
        " This is the limit of its free models: wait, or choose one that is not free."
    } else if ["add balance", "add credit", "billing", "top up"].iter().any(|w| said.to_ascii_lowercase().contains(w)) {
        // It said what to do itself.
        ""
    } else if code == 402 || ["credit", "insufficient_quota", "insufficient balance"].iter().any(|w| lower.contains(w)) {
        " Its credit seems used up: add some with the provider, or choose another model."
    } else if code == 429 {
        " It is a limit: wait, or choose another model."
    } else if code == 401 || code == 403 {
        " Look at its key in Settings."
    } else {
        ""
    };
    format!("{said}{next}")
}

/// The number of an error that came in the middle of an answer, 0 for none.
fn error_code(body: &str) -> u16 {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    v["error"]["code"].as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(0)
}

/// What a refusal says, out of its JSON; the answer as it is when it is no such JSON.
fn error_text(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let said = [&v["error"]["message"], &v["error"], &v["message"]].into_iter().find_map(|t| t.as_str());
    said.unwrap_or(body).to_string()
}

fn emit(tx: &Option<Sender<RunEvent>>, ev: RunEvent) {
    if let Some(s) = tx {
        let _ = s.send(ev);
    }
}

#[cfg(test)]
#[path = "openai_compat_tests.rs"]
mod tests;
