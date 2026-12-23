//! What a picker offers beside the composer: one model, the effort levels each CLI's `--effort` flag takes, and how the
//! CLIs print their model lists. The lists themselves come from the providers (see [`crate::model_lists`]).

use crate::model::{normalize_model_name, Provider};
use serde::{Deserialize, Serialize};

/// One model a picker offers: the id passed to `--model`, and what the picker shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    /// The exact model an alias stands for today ("opus" is `claude-opus-…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// The effort levels this model takes, when its provider says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    /// A model its provider keeps for those who still want it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub older: bool,
}

impl ModelOption {
    pub fn new(id: &str, label: &str) -> ModelOption {
        ModelOption { id: id.to_string(), label: label.to_string(), resolved: None, efforts: None, older: false }
    }
}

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
    const ALL: [Effort; 6] = [Effort::None, Effort::Low, Effort::Medium, Effort::High, Effort::XHigh, Effort::Max];

    /// Whether `word` names a level.
    pub fn is_level(word: &str) -> bool {
        Self::ALL.iter().any(|e| e.cli_text() == word)
    }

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
            | Provider::GoogleApi
            | Provider::Vercel
            | Provider::Added(_) => &[],
        }
    }
}

/// The model and the effort level an agy id names: "claude-opus-5-5-high" is "claude-opus-5-5" at "high".
pub fn split_effort(id: &str) -> Option<(&str, &str)> {
    id.rsplit_once('-').filter(|(model, level)| !model.is_empty() && Effort::is_level(level))
}

/// agy lists a model once for each effort level: each model once, with its levels, lowest first. Its id is then the
/// part they share; [`with_effort`] gives the one to run.
pub fn by_effort(models: &[ModelOption]) -> Vec<ModelOption> {
    let mut out: Vec<ModelOption> = Vec::new();
    for m in models {
        let Some((id, level)) = split_effort(&m.id) else {
            out.push(m.clone());
            continue;
        };
        if let Some(levels) = out.iter_mut().find(|o| o.id == id).and_then(|o| o.efforts.as_mut()) {
            levels.push(level.to_string());
            continue;
        }
        // "Claude Opus 5.5 (High)", less the level.
        let named = m.label.strip_suffix(')').and_then(|l| l.rsplit_once(" (")).filter(|(_, l)| l.eq_ignore_ascii_case(level));
        let label = named.map_or_else(|| normalize_model_name(id), |(name, _)| name.to_string());
        out.push(ModelOption { efforts: Some(vec![level.to_string()]), ..ModelOption::new(id, &label) });
    }
    for levels in out.iter_mut().filter_map(|o| o.efforts.as_mut()) {
        levels.sort_by_key(|l| place_of(l));
    }
    out
}

/// The listed id that runs `model` at `level`, or at the nearest level it has.
pub fn with_effort(models: &[ModelOption], model: &str, level: Option<&str>) -> Option<String> {
    let wanted = place_of(level.unwrap_or("high"));
    let levels = models.iter().filter_map(|m| split_effort(&m.id).filter(|(id, _)| *id == model).map(|(_, l)| (m, l)));
    levels.min_by_key(|(_, l)| place_of(l).abs_diff(wanted)).map(|(m, _)| m.id.clone())
}

fn place_of(level: &str) -> usize {
    Effort::ALL.iter().position(|e| e.cli_text() == level).unwrap_or(0)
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

/// Reads what `opencode models` prints: `<provider>/<model>` on each line.
pub fn parse_opencode_models(stdout: &str) -> Vec<ModelOption> {
    let mut models: Vec<ModelOption> = Vec::new();
    for id in stdout.lines().map(str::trim) {
        let Some((from, model)) = id.split_once('/') else { continue };
        if id.contains(char::is_whitespace) || model.is_empty() || models.iter().any(|m| m.id == id) {
            continue;
        }
        let name = normalize_model_name(model);
        models.push(ModelOption::new(id, &if from == "opencode" { name } else { format!("{name} ({from})") }));
    }
    models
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
    fn agys_models_are_one_each_with_their_levels() {
        let listed = parse_agy_models("g-9-neon-high\tG Neon (High)\ng-9-neon-xhigh\tG Neon (XHigh)\ng-9-neon-low\tG Neon (Low)\ng-lead\tLead (Neon)\n");
        let models = by_effort(&listed);
        assert_eq!(models.iter().map(|m| (m.id.as_str(), m.label.as_str())).collect::<Vec<_>>(), [("g-9-neon", "G Neon"), ("g-lead", "Lead (Neon)")]);
        assert_eq!(models[0].efforts.as_ref().unwrap(), &["low", "high", "xhigh"]);
        assert_eq!(models[1].efforts, None, "it says nothing about levels");
        let id = |level| with_effort(&listed, "g-9-neon", level);
        assert_eq!(id(Some("low")).as_deref(), Some("g-9-neon-low"));
        assert_eq!(id(None).as_deref(), Some("g-9-neon-high"));
        assert_eq!(id(Some("max")).as_deref(), Some("g-9-neon-xhigh"), "the nearest it has");
        assert_eq!(with_effort(&listed, "g-8", None), None);
    }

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
    fn reads_opencodes_models_each_with_its_provider() {
        let out = "opencode/big-pickle\nopencode/claude-opus-5-5\r\n\nsome notice here\nlocal/claude-opus-5-5\n";
        let got: Vec<(String, String)> = parse_opencode_models(out).into_iter().map(|m| (m.id, m.label)).collect();
        let want = [
            ("opencode/big-pickle", "big-pickle"),
            ("opencode/claude-opus-5-5", "Claude Opus 5.5"),
            ("local/claude-opus-5-5", "Claude Opus 5.5 (local)"),
        ];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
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
