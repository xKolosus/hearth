//! What the run picker's two drop-downs offer, as plain data: each row's text and the value it stands for. Kept
//! apart from the widgets so these rules are tested without a window.

use hearth_core::{builtin_models, Effort, ModelOption, Provider};

/// What the picker shows for "no flag": the CLI picks the model or effort itself.
const CLI_DEFAULT_LABEL: &str = "CLI default";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// The value passed to the CLI; `None` passes no flag.
    pub value: Option<String>,
    pub label: String,
}

/// A drop-down's rows and which one is selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    items: Vec<MenuItem>,
    selected: usize,
}

impl Menu {
    /// `options`, with the current value first when it is not among them (a model typed in settings, or the CLI's
    /// own default when `None`), so the picker always shows what the session really runs with.
    pub fn new(options: Vec<ModelOption>, current: Option<&str>) -> Menu {
        let mut items: Vec<MenuItem> = options
            .into_iter()
            .map(|o| MenuItem { value: Some(o.id), label: o.label })
            .collect();
        let found = items.iter().position(|item| item.value.as_deref() == current);
        let selected = match found {
            Some(i) => i,
            None => {
                let label = current.unwrap_or(CLI_DEFAULT_LABEL).to_string();
                items.insert(0, MenuItem { value: current.map(str::to_string), label });
                0
            }
        };
        Menu { items, selected }
    }

    pub fn labels(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.label.as_str()).collect()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The value of row `i`, if there is such a row.
    pub fn value_at(&self, i: usize) -> Option<&Option<String>> {
        self.items.get(i).map(|item| &item.value)
    }
}

/// The model drop-down for `provider`. agy's rows are `agy_models` (its own list, or the built-in one); Claude
/// Code's are its aliases.
pub fn model_menu(provider: Provider, agy_models: &[ModelOption], current: Option<&str>) -> Menu {
    let options = match provider {
        Provider::Google => agy_models.to_vec(),
        Provider::Anthropic => builtin_models(Provider::Anthropic),
    };
    Menu::new(options, current)
}

/// The effort drop-down for `provider`: the levels its CLI accepts.
pub fn effort_menu(provider: Provider, current: Option<&str>) -> Menu {
    let options = Effort::accepted_by(provider)
        .iter()
        .map(|e| ModelOption::new(e.cli_text(), e.cli_text()))
        .collect();
    Menu::new(options, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agy() -> Vec<ModelOption> {
        vec![
            ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)"),
            ModelOption::new("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
        ]
    }

    #[test]
    fn a_listed_model_is_selected_where_it_is() {
        let menu = model_menu(Provider::Google, &agy(), Some("claude-opus-5-5-medium"));
        assert_eq!(menu.labels(), ["Gemini 4 Neon (High)", "Claude Opus 5.5 (Medium)"]);
        assert_eq!(menu.selected(), 1);
        assert_eq!(menu.value_at(1), Some(&Some("claude-opus-5-5-medium".to_string())));
        assert_eq!(menu.value_at(9), None);
    }

    #[test]
    fn a_model_not_in_the_list_is_offered_first() {
        // The settings default is a full id, not one of Claude Code's aliases.
        let menu = model_menu(Provider::Anthropic, &agy(), Some("claude-opus-5-5"));
        assert_eq!(menu.labels(), ["claude-opus-5-5", "Default", "Opus", "Sonnet", "Haiku", "Fable"]);
        assert_eq!(menu.selected(), 0);
        assert_eq!(menu.value_at(2), Some(&Some("opus".to_string())));
    }

    #[test]
    fn no_model_shows_as_the_cli_default_and_passes_no_flag() {
        let menu = model_menu(Provider::Google, &agy(), None);
        assert_eq!(menu.labels()[0], CLI_DEFAULT_LABEL);
        assert_eq!(menu.value_at(0), Some(&None));
        assert_eq!(menu.selected(), 0);
    }

    #[test]
    fn claude_offers_its_aliases_whatever_agy_lists() {
        let menu = model_menu(Provider::Anthropic, &agy(), Some("sonnet"));
        assert_eq!(menu.labels(), ["Default", "Opus", "Sonnet", "Haiku", "Fable"]);
        assert_eq!(menu.selected(), 2);
    }

    #[test]
    fn effort_rows_are_the_providers_levels() {
        let claude = effort_menu(Provider::Anthropic, Some("high"));
        assert_eq!(claude.labels(), ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(claude.selected(), 2);
        let agy = effort_menu(Provider::Google, Some("none"));
        assert_eq!(agy.labels()[0], "none");
        assert_eq!(agy.selected(), 0);
    }
}
