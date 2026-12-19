//! How a run may act: the CLI's default mode, or plan mode (look and propose, change nothing). Each CLI spells
//! plan mode with its own flag, so the runner asks here instead of hard-coding them.

use crate::model::Provider;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RunMode {
    /// Whatever the CLI does by default: no mode flag.
    #[default]
    Default,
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
            (
                RunMode::Plan,
                Provider::OpenCode
                | Provider::OpenRouter
                | Provider::Mistral
                | Provider::Groq
                | Provider::GoogleApi,
            ) => &[],
        }
    }

    /// Whether a run in this mode may also skip permission prompts. Plan mode never does: skipping them would let
    /// the run change what it was only meant to plan.
    pub fn allows_skip_permissions(self) -> bool {
        matches!(self, RunMode::Default)
    }

    pub fn toggled(self) -> RunMode {
        match self {
            RunMode::Default => RunMode::Plan,
            RunMode::Plan => RunMode::Default,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RunMode::Default => "Default",
            RunMode::Plan => "Plan",
        }
    }

    /// The mode's text in hearth.db.
    pub fn db_text(self) -> &'static str {
        match self {
            RunMode::Default => "default",
            RunMode::Plan => "plan",
        }
    }

    /// The inverse of [`RunMode::db_text`]; `None` for anything else.
    pub fn from_db_text(s: &str) -> Option<RunMode> {
        [RunMode::Default, RunMode::Plan].into_iter().find(|m| m.db_text() == s.trim())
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
    fn the_default_mode_adds_no_flag() {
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
        for mode in [RunMode::Default, RunMode::Plan] {
            assert_eq!(RunMode::from_db_text(mode.db_text()), Some(mode));
        }
        assert_eq!(RunMode::from_db_text("bypassPermissions"), None);
        assert_eq!(RunMode::Default.toggled(), RunMode::Plan);
        assert_eq!(RunMode::Plan.toggled(), RunMode::Default);
    }
}
