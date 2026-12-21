//! Which models and effort levels each CLI accepts, for the pickers beside the composer. Claude Code takes a few
//! family aliases; agy lists its own with `agy models`, which asks its server and so is slow: callers run it once in
//! the background and offer a short built-in list until it answers, or if it fails.

use crate::model::{hide_console_window, Provider};
use std::process::Command;

/// One model a picker offers: the id passed to `--model`, and what the picker shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

impl ModelOption {
    pub fn new(id: &str, label: &str) -> ModelOption {
        ModelOption { id: id.to_string(), label: label.to_string() }
    }
}

/// Claude Code's `--model` aliases, each meaning the latest model of its family ("default" is the account's
/// recommended model).
const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
    ("fable", "Fable"),
];

/// What the picker offers for agy before `agy models` answers, or when it cannot be run.
const AGY_FALLBACK_MODELS: &[(&str, &str)] = &[
    ("gemini-4-neon-high", "Gemini 4 Neon (High)"),
    ("gemini-4-neon-medium", "Gemini 4 Neon (Medium)"),
    ("gemini-4-carbon-high", "Gemini 4 Carbon (High)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
    ("claude-sonnet-5-5-medium", "Claude Sonnet 5.5 (Medium)"),
];

/// A reasoning effort level, as the CLIs spell it for `--effort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effort {
    None,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Effort {
    pub fn cli_text(self) -> &'static str {
        match self {
            Effort::None => "none",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }

    /// The levels `provider`'s CLI accepts, lowest first (Claude Code has no "none"; agy does;
    /// API/OpenCode providers do not accept an `--effort` flag).
    pub fn accepted_by(provider: Provider) -> &'static [Effort] {
        match provider {
            Provider::Anthropic => &[Effort::Low, Effort::Medium, Effort::High, Effort::XHigh, Effort::Max],
            Provider::Google => &[Effort::None, Effort::Low, Effort::Medium, Effort::High, Effort::XHigh, Effort::Max],
            Provider::OpenCode
            | Provider::OpenRouter
            | Provider::Mistral
            | Provider::Groq
            | Provider::GoogleApi => &[],
        }
    }
}

/// The models a provider's picker offers when nothing better is known.
pub fn builtin_models(provider: Provider) -> Vec<ModelOption> {
    let table = match provider {
        Provider::Anthropic => CLAUDE_MODELS,
        Provider::Google => AGY_FALLBACK_MODELS,
        other => crate::openai_compat::preset_for(other)
            .map(|p| p.models)
            .unwrap_or(&[]),
    };
    table.iter().map(|(id, label)| ModelOption::new(id, label)).collect()
}

/// Reads what `agy models` prints on stdout: one model per line, its id, a tab, then its name. Anything that is
/// not a model id (a status line, a blank) is skipped, and so are repeats.
pub fn parse_agy_models(stdout: &str) -> Vec<ModelOption> {
    let mut models: Vec<ModelOption> = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        let (id, label) = match line.split_once('\t') {
            Some((id, label)) => (id.trim(), label.trim()),
            None => (line, ""),
        };
        if !looks_like_model_id(id) || models.iter().any(|m| m.id == id) {
            continue;
        }
        models.push(ModelOption::new(id, if label.is_empty() { id } else { label }));
    }
    models
}

/// One word of letters, digits, '-', '_' or '.', with at least one '-' as every agy id has, so a line such as
/// "Fetching available models..." is never taken for a model.
fn looks_like_model_id(s: &str) -> bool {
    s.contains('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Runs `agy models` and reads its list. Slow (agy asks its server): call it off the UI thread.
pub fn fetch_agy_models() -> Result<Vec<ModelOption>, String> {
    let bin = crate::config::resolve_binary("agy")
        .unwrap_or_else(|| if cfg!(windows) { "agy.exe".into() } else { "agy".into() });
    let mut cmd = Command::new(bin);
    cmd.arg("models");
    hide_console_window(&mut cmd);
    let output = cmd.output().map_err(|e| format!("failed to run agy models: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("agy models exited {}: {}", output.status, stderr.trim()));
    }
    let models = parse_agy_models(&String::from_utf8_lossy(&output.stdout));
    if models.is_empty() {
        return Err("agy models listed no models".into());
    }
    Ok(models)
}

/// How much of a transcript's end [`transcript_model_id`] reads: enough for the last few turns of any provider.
const MODEL_TAIL_BYTES: u64 = 256 * 1024;

/// The raw model id the transcript at `path` last names, exactly as the agent wrote it (agy steps' `model`, Claude
/// Code's `message.model`): the id a follow-up may be sent with. Reads only the file's end; `None` when the tail
/// names no model (or only a placeholder such as Claude Code's `<synthetic>`).
pub fn transcript_model_id(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(MODEL_TAIL_BYTES))).ok()?;
    let mut buf = Vec::new();
    file.take(MODEL_TAIL_BYTES).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    // The first line may be cut by the tail: it then fails to parse and is skipped.
    text.lines().rev().filter(|line| line.contains("\"model\"")).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        let m = v.get("model").or_else(|| v.get("message").and_then(|m| m.get("model")))?.as_str()?.trim();
        is_model_id(m).then(|| m.to_string())
    })
}

/// Whether `s` looks like a model id a CLI accepts: one token, not a placeholder.
pub fn is_model_id(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && !s.starts_with('<')
        && !s.chars().any(char::is_whitespace)
        && !["unknown", "claude", "antigravity", "gemini"].contains(&s.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_agy_models_tab_separated_output() {
        let out = "gemini-4-neon-high\tGemini 4 Neon (High)\n\
                   gemini-pro-orchestrator\tOrchestrator (Carbon)\r\n\
                   claude-opus-5-5-medium\tClaude Opus 5.5 (Medium)\n";
        assert_eq!(parse_agy_models(out), vec![
            ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)"),
            ModelOption::new("gemini-pro-orchestrator", "Orchestrator (Carbon)"),
            ModelOption::new("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
        ]);
    }

    #[test]
    fn skips_status_lines_blanks_and_repeats() {
        let out = "Fetching available models...\n\n\
                   gemini-4-neon-high\tGemini 4 Neon (High)\n\
                   ID\tNAME\n\
                   gemini-4-neon-high\tGemini 4 Neon (High)\n\
                   gemini-4-carbon-low\n";
        assert_eq!(parse_agy_models(out), vec![
            ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)"),
            ModelOption::new("gemini-4-carbon-low", "gemini-4-carbon-low"),
        ]);
    }

    #[test]
    fn nothing_usable_reads_as_no_models() {
        assert!(parse_agy_models("").is_empty());
        assert!(parse_agy_models("error: not signed in\n").is_empty());
    }

    #[test]
    fn each_provider_has_a_builtin_list() {
        let claude: Vec<String> = builtin_models(Provider::Anthropic).into_iter().map(|m| m.id).collect();
        assert_eq!(claude, ["default", "opus", "sonnet", "haiku", "fable"]);
        assert!(!builtin_models(Provider::Google).is_empty());
        assert!(builtin_models(Provider::Google).iter().all(|m| looks_like_model_id(&m.id)));
    }

    #[test]
    fn effort_levels_are_what_each_cli_accepts() {
        let texts = |p| Effort::accepted_by(p).iter().map(|e| e.cli_text()).collect::<Vec<_>>();
        assert_eq!(texts(Provider::Anthropic), ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(texts(Provider::Google), ["none", "low", "medium", "high", "xhigh", "max"]);
    }

    #[test]
    fn a_transcripts_last_named_model_id_is_read_raw_from_its_tail() {
        let dir = std::env::temp_dir().join(format!("hearth-model-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agy = dir.join("agy.jsonl");
        std::fs::write(
            &agy,
            concat!(
                "{\"type\":\"USER_INPUT\",\"content\":\"hi\"}\n",
                "{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-high\"}\n",
                "{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-medium\"}\n",
                "{\"type\":\"GENERIC\",\"content\":\"no model\"}\n",
            ),
        )
        .unwrap();
        assert_eq!(transcript_model_id(&agy).as_deref(), Some("gemini-4-neon-medium"), "the tier is kept");
        let claude = dir.join("claude.jsonl");
        std::fs::write(
            &claude,
            concat!(
                "{\"type\":\"assistant\",\"message\":{\"model\":\"claude-opus-4-6\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"model\":\"<synthetic>\"}}\n",
            ),
        )
        .unwrap();
        assert_eq!(transcript_model_id(&claude).as_deref(), Some("claude-opus-4-6"), "placeholders are skipped");
        let none = dir.join("none.jsonl");
        std::fs::write(&none, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(transcript_model_id(&none), None);
        assert_eq!(transcript_model_id(&dir.join("missing.jsonl")), None);
        assert!(!is_model_id("Claude") && !is_model_id("Claude Code") && !is_model_id("") && !is_model_id("unknown"));
        assert!(is_model_id("claude-opus-5-5-high"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
