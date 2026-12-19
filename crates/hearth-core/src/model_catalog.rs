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
}
