//! How a run may act: the CLI's default mode, auto mode (the CLI's own safety check decides what to allow), or plan mode
//! (look and propose, change nothing). Each CLI spells them with its own flag, so the runner asks here.

use crate::model::Provider;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RunMode {
    /// Whatever the CLI does by default: no mode flag.
    /// A Claude turn the desktop app started asks its person (`runner::ask`); any other run has nobody to ask, so what
    /// would need an answer is refused.
    #[default]
    Default,
    /// Claude Code's `--permission-mode auto`, agy's `--mode auto`: allowed or refused by the CLI's check, not asked.
    Auto,
    /// Plan first: Claude Code's `--permission-mode plan`, agy's `--mode plan`.
    Plan,
}

impl RunMode {
    /// The CLI arguments that select this mode for `provider`; none for the default.
    pub fn cli_args(self, provider: Provider) -> &'static [&'static str] {
        match (self, provider) {
            (RunMode::Default, _) => &[],
            (RunMode::Plan, Provider::Anthropic) => &["--permission-mode", "plan"],
            (RunMode::Plan, Provider::Google) => &["--mode", "plan"],
            (RunMode::Auto, Provider::Anthropic) => &["--permission-mode", "auto"],
            (RunMode::Auto, Provider::Google) => &["--mode", "auto"],
            (
                RunMode::Plan | RunMode::Auto,
                Provider::OpenCode
                | Provider::OpenRouter
                | Provider::Mistral
                | Provider::Groq
                | Provider::GoogleApi
                | Provider::Vercel
                | Provider::Added(_),
            ) => &[],
        }
    }

    /// Whether a run in this mode may also skip permission prompts. Plan mode never does: skipping them would let
    /// the run change what it was only meant to plan.
    pub fn allows_skip_permissions(self) -> bool {
        matches!(self, RunMode::Default)
    }

    /// The mode the composer's switch goes to next. Auto is only offered where the CLI has it.
    pub fn next_for(self, provider: Provider) -> RunMode {
        let has_auto = matches!(provider, Provider::Anthropic | Provider::Google);
        match self {
            RunMode::Default if has_auto => RunMode::Auto,
            RunMode::Default | RunMode::Auto => RunMode::Plan,
            RunMode::Plan => RunMode::Default,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RunMode::Default => "Default",
            RunMode::Auto => "Auto",
            RunMode::Plan => "Plan",
        }
    }

    /// The mode's text in hearth.db.
    pub fn db_text(self) -> &'static str {
        match self {
            RunMode::Default => "default",
            RunMode::Auto => "auto",
            RunMode::Plan => "plan",
        }
    }

    /// The inverse of [`RunMode::db_text`]; `None` for anything else.
    pub fn from_db_text(s: &str) -> Option<RunMode> {
        [RunMode::Default, RunMode::Auto, RunMode::Plan].into_iter().find(|m| m.db_text() == s.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_mode_uses_each_providers_own_flag() {
        assert_eq!(RunMode::Plan.cli_args(Provider::Anthropic), &["--permission-mode", "plan"]);
        assert_eq!(RunMode::Plan.cli_args(Provider::Google), &["--mode", "plan"]);
    }

    #[test]
    fn the_default_mode_adds_no_flag_and_auto_is_each_clis_own() {
        assert_eq!(RunMode::Auto.cli_args(Provider::Anthropic), &["--permission-mode", "auto"]);
        assert_eq!(RunMode::Auto.cli_args(Provider::Google), &["--mode", "auto"]);
        assert!(RunMode::Auto.cli_args(Provider::Groq).is_empty() && !RunMode::Auto.allows_skip_permissions());
        assert!(RunMode::Default.cli_args(Provider::Anthropic).is_empty());
        assert!(RunMode::Default.cli_args(Provider::Google).is_empty());
    }

    #[test]
    fn plan_mode_never_skips_permissions() {
        assert!(!RunMode::Plan.allows_skip_permissions());
        assert!(RunMode::Default.allows_skip_permissions());
    }

    #[test]
    fn modes_round_trip_through_their_db_text() {
        for mode in [RunMode::Default, RunMode::Auto, RunMode::Plan] {
            assert_eq!(RunMode::from_db_text(mode.db_text()), Some(mode));
        }
        assert_eq!(RunMode::from_db_text("bypassPermissions"), None);
        let cycle = |p| [RunMode::Default, RunMode::Auto, RunMode::Plan].map(|m| m.next_for(p));
        assert_eq!(cycle(Provider::Anthropic), [RunMode::Auto, RunMode::Plan, RunMode::Default]);
        assert_eq!(RunMode::Default.next_for(Provider::Groq), RunMode::Plan, "no auto mode to offer");
    }
}
