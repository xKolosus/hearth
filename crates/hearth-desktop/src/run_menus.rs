//! What the run picker's two lists offer, as plain data: each row's display name, its value, an optional
//! description and section. Kept apart from the widgets so these rules are tested without a window.
//!
//! Rules: rows show display names ("Claude Opus 5.5", "Gemini 4 Neon (High)"), never raw ids; each model appears
//! once (Claude Code's family aliases give way to the full id when one of that family is known); the value sent
//! with `--model` stays the id; a current value that is not listed is added, selected.

use crate::pickers::PickItem;
use hearth_core::{builtin_models, normalize_model_name, Effort, ModelOption, Provider};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// The value passed to the CLI; `None` passes no flag.
    pub value: Option<String>,
    pub label: String,
    pub detail: Option<String>,
    pub section: Option<&'static str>,
}

impl MenuItem {
    fn new(value: Option<String>, label: impl Into<String>) -> MenuItem {
        MenuItem { value, label: label.into(), detail: None, section: None }
    }
}

/// A list's rows and which one is selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    items: Vec<MenuItem>,
    selected: usize,
}

impl Menu {
    /// `items`, with `current` selected; a current value that is not among them is added (first, or first of its
    /// family), labelled by `unlisted_label`, so the picker always shows what the session really runs with.
    fn with_current(mut items: Vec<MenuItem>, current: Option<&str>, unlisted_label: impl FnOnce(Option<&str>) -> String) -> Menu {
        let found = items.iter().position(|item| item.value.as_deref() == current);
        let selected = match found {
            Some(i) => i,
            None => {
                let mut item = MenuItem::new(current.map(str::to_string), unlisted_label(current));
                item.section = items.first().and_then(|i| i.section).map(|_| section_of(&item.label));
                // At the head of its own family, so a section is never split in two.
                let at = item.section.and_then(|s| items.iter().position(|i| i.section == Some(s))).unwrap_or(0);
                items.insert(at, item);
                at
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

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// The value of row `i`, if there is such a row.
    pub fn value_at(&self, i: usize) -> Option<&Option<String>> {
        self.items.get(i).map(|item| &item.value)
    }

    #[cfg(test)]
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// The rows for the picker widget.
    pub fn pick_items(&self) -> Vec<PickItem> {
        self.items
            .iter()
            .map(|i| PickItem { label: i.label.clone(), detail: i.detail.clone(), section: i.section.map(str::to_string) })
            .collect()
    }
}

/// What "no flag" is called: the CLI picks the model or effort itself.
fn cli_default_label(provider: Provider) -> String {
    format!("{} default", cli_name(provider))
}

fn cli_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "Antigravity",
        Provider::Anthropic => "Claude Code",
        Provider::OpenCode => "OpenCode",
        Provider::OpenRouter => "OpenRouter",
        Provider::Mistral => "Mistral",
        Provider::Groq => "Groq",
        Provider::GoogleApi => "AI Studio",
    }
}

/// A model id's display name: "claude-opus-5-5" is "Claude Opus 5.5".
pub fn model_display_name(id: &str) -> String {
    match id.trim() {
        "" => String::new(),
        "default" => "Account default".to_string(),
        other => normalize_model_name(other),
    }
}

/// Which section a model's display name belongs in.
fn section_of(label: &str) -> &'static str {
    let l = label.to_ascii_lowercase();
    if l.starts_with("gemini") || l.contains("nano banana") {
        "Gemini"
    } else if l.starts_with("claude") {
        "Claude"
    } else if l.starts_with("gpt") || l.starts_with("o3") || l.starts_with("o4") {
        "OpenAI"
    } else {
        "Other"
    }
}

/// Claude Code's family aliases, each standing for the latest model of its family.
const CLAUDE_FAMILIES: &[(&str, &str)] = &[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("fable", "Fable")];

/// The family of a full Claude id ("claude-opus-5-5" is "opus").
fn claude_family(id: &str) -> Option<&'static str> {
    let rest = id.trim().to_ascii_lowercase();
    let rest = rest.strip_prefix("claude-")?;
    CLAUDE_FAMILIES.iter().map(|(f, _)| *f).find(|f| rest.starts_with(&format!("{f}-")))
}

/// The model list for `provider`. agy's rows are `agy_models` (its own list, or the built-in one); Claude's are
/// one row per family; other providers offer their built-in lists. `current` is selected (added when unlisted);
/// `default` (the settings default) is marked.
pub fn model_menu(provider: Provider, agy_models: &[ModelOption], current: Option<&str>, default: Option<&str>) -> Menu {
    let mut items = match provider {
        Provider::Anthropic => claude_items(current, default),
        Provider::Google => listed_items(agy_models, true),
        other => listed_items(&builtin_models(other), false),
    };
    if let Some(d) = default.filter(|d| !d.trim().is_empty()) {
        if let Some(item) = items.iter_mut().find(|i| i.value.as_deref() == Some(d)) {
            item.detail = Some("Default for new sessions".to_string());
        }
    }
    Menu::with_current(items, current, |c| match c {
        Some(id) => model_display_name(id),
        None => cli_default_label(provider),
    })
}

/// One row per Claude family: the full id when the current or default model is one of that family (so
/// "Claude Opus 5.5" and "Opus" never both appear), else the family alias.
fn claude_items(current: Option<&str>, default: Option<&str>) -> Vec<MenuItem> {
    let known: Vec<&str> = [current, default].into_iter().flatten().filter(|id| claude_family(id).is_some()).collect();
    let mut items = Vec::new();
    for (alias, name) in CLAUDE_FAMILIES {
        let mut full: Vec<&str> = known.iter().copied().filter(|id| claude_family(id) == Some(alias)).collect();
        full.dedup();
        if full.is_empty() {
            let mut item = MenuItem::new(Some(alias.to_string()), format!("Claude {name}"));
            item.detail = Some(format!("Latest {name}"));
            items.push(item);
        } else {
            items.extend(full.into_iter().map(|id| MenuItem::new(Some(id.to_string()), model_display_name(id))));
        }
    }
    items
}

/// A provider's listed models, once each (by id, then by name), grouped by family when asked.
fn listed_items(options: &[ModelOption], sections: bool) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = Vec::with_capacity(options.len());
    for o in options {
        let label = if o.label.trim().is_empty() || o.label == o.id { model_display_name(&o.id) } else { o.label.clone() };
        if items.iter().any(|i| i.value.as_deref() == Some(o.id.as_str()) || i.label == label) {
            continue;
        }
        let mut item = MenuItem::new(Some(o.id.clone()), label);
        if sections {
            item.section = Some(section_of(&item.label));
        }
        items.push(item);
    }
    if sections {
        // Keep each family together, in the order the families first appear.
        let order: Vec<&'static str> = items.iter().filter_map(|i| i.section).fold(Vec::new(), |mut acc, s| {
            if !acc.contains(&s) {
                acc.push(s);
            }
            acc
        });
        items.sort_by_key(|i| order.iter().position(|s| Some(*s) == i.section));
    }
    items
}

/// The model id a session really ran with, from the display name its transcript gives (`SessionRecord::model`),
/// matched against what the provider offers. `None` when the transcript names no model.
pub fn session_model_id(provider: Provider, agy_models: &[ModelOption], shown: &str) -> Option<String> {
    let shown = shown.split(" + ").next().unwrap_or("").trim();
    let placeholder = shown.is_empty()
        || shown.eq_ignore_ascii_case("unknown")
        || shown.eq_ignore_ascii_case("antigravity")
        || shown.eq_ignore_ascii_case("nano banana")
        || shown.eq_ignore_ascii_case(cli_name(provider));
    if placeholder {
        return None;
    }
    let options = match provider {
        Provider::Google => agy_models.to_vec(),
        other => builtin_models(other),
    };
    let found = options.iter().find(|o| o.id == shown).or_else(|| {
        options.iter().find(|o| {
            o.label == shown || normalize_model_name(&o.id) == shown || o.label.strip_prefix(shown).is_some_and(|r| r.starts_with(" ("))
        })
    });
    if let Some(o) = found {
        return Some(o.id.clone());
    }
    // A raw id passes as it is; a display name becomes the id it was made from ("Claude Opus 5.5" is
    // "claude-opus-5-5").
    if !shown.contains(' ') {
        return Some(shown.to_string());
    }
    let slug: String = shown
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    (!slug.is_empty()).then_some(slug)
}

fn effort_label(cli: &str) -> String {
    match cli {
        "none" => "None".to_string(),
        "low" => "Low".to_string(),
        "medium" => "Medium".to_string(),
        "high" => "High".to_string(),
        "xhigh" => "Extra high".to_string(),
        "max" => "Max".to_string(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// The effort list for `provider`: the levels its CLI accepts, by name ("Extra high"), sending the CLI's word.
pub fn effort_menu(provider: Provider, current: Option<&str>, default: Option<&str>) -> Menu {
    let mut items: Vec<MenuItem> = Effort::accepted_by(provider)
        .iter()
        .map(|e| MenuItem::new(Some(e.cli_text().to_string()), effort_label(e.cli_text())))
        .collect();
    if let Some(d) = default {
        if let Some(item) = items.iter_mut().find(|i| i.value.as_deref() == Some(d)) {
            item.detail = Some("Default for new sessions".to_string());
        }
    }
    Menu::with_current(items, current, |c| match c {
        Some(v) => effort_label(v),
        None => cli_default_label(provider),
    })
}

/// Whether `provider`'s CLI takes an effort at all (OpenCode and the API providers do not).
pub fn has_effort(provider: Provider) -> bool {
    !Effort::accepted_by(provider).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agy() -> Vec<ModelOption> {
        vec![
            ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)"),
            ModelOption::new("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
            ModelOption::new("gemini-4-carbon-high", "Gemini 4 Carbon (High)"),
        ]
    }

    fn has_no_duplicates(menu: &Menu) {
        let mut labels = menu.labels();
        labels.sort();
        let n = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), n, "a model appears twice: {:?}", menu.labels());
    }

    #[test]
    fn agy_models_are_grouped_by_family_and_selected_where_they_are() {
        let menu = model_menu(Provider::Google, &agy(), Some("claude-opus-5-5-medium"), Some("gemini-4-neon-high"));
        assert_eq!(menu.labels(), ["Gemini 4 Neon (High)", "Gemini 4 Carbon (High)", "Claude Opus 5.5 (Medium)"]);
        assert_eq!(menu.selected(), 2);
        assert_eq!(menu.value_at(2), Some(&Some("claude-opus-5-5-medium".to_string())));
        assert_eq!(menu.items()[0].section, Some("Gemini"));
        assert_eq!(menu.items()[2].section, Some("Claude"));
        assert_eq!(menu.items()[0].detail.as_deref(), Some("Default for new sessions"));
        assert_eq!(menu.value_at(9), None);
        has_no_duplicates(&menu);
    }

    #[test]
    fn claude_shows_display_names_once_per_model() {
        // The settings default is a full id: it takes the Opus row instead of the "opus" alias.
        let menu = model_menu(Provider::Anthropic, &agy(), Some("claude-opus-5-5"), Some("claude-opus-5-5"));
        assert_eq!(menu.labels(), ["Claude Opus 5.5", "Claude Sonnet", "Claude Haiku", "Claude Fable"]);
        assert_eq!(menu.selected(), 0);
        assert_eq!(menu.value_at(0), Some(&Some("claude-opus-5-5".to_string())));
        assert_eq!(menu.value_at(1), Some(&Some("sonnet".to_string())), "the id sent is still the alias");
        assert!(menu.labels().iter().all(|l| !l.contains('-')), "no raw ids: {:?}", menu.labels());
        has_no_duplicates(&menu);
    }

    #[test]
    fn claude_aliases_keep_their_rows_when_no_full_id_is_known() {
        let menu = model_menu(Provider::Anthropic, &agy(), Some("sonnet"), None);
        assert_eq!(menu.labels(), ["Claude Opus", "Claude Sonnet", "Claude Haiku", "Claude Fable"]);
        assert_eq!(menu.selected(), 1);
        assert_eq!(menu.items()[1].detail.as_deref(), Some("Latest Sonnet"));
    }

    #[test]
    fn an_unlisted_model_is_added_first_by_name() {
        let menu = model_menu(Provider::Google, &agy(), Some("gpt-9-mini"), None);
        assert_eq!(menu.labels()[0], "gpt-9-mini");
        assert_eq!(menu.selected(), 0);
        let menu = model_menu(Provider::Google, &agy(), Some("claude-opus-5-5"), None);
        assert_eq!(menu.labels(), ["Gemini 4 Neon (High)", "Gemini 4 Carbon (High)", "Claude Opus 5.5", "Claude Opus 5.5 (Medium)"]);
        assert_eq!(menu.selected(), 2, "at the head of its family");
        assert_eq!(menu.items()[2].section, Some("Claude"));
        has_no_duplicates(&menu);
    }

    #[test]
    fn no_model_shows_as_the_cli_default_and_passes_no_flag() {
        let menu = model_menu(Provider::Google, &agy(), None, None);
        assert_eq!(menu.labels()[0], "Antigravity default");
        assert_eq!(menu.value_at(0), Some(&None));
        assert_eq!(menu.selected(), 0);
    }

    #[test]
    fn repeated_agy_rows_collapse_to_one() {
        let mut models = agy();
        models.push(ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)"));
        models.push(ModelOption::new("gemini-4-neon-high-v2", "Gemini 4 Neon (High)"));
        let menu = model_menu(Provider::Google, &models, Some("gemini-4-neon-high"), None);
        has_no_duplicates(&menu);
        assert_eq!(menu.len(), 3);
    }

    #[test]
    fn a_sessions_model_name_maps_back_to_its_id() {
        // The agy session that ran Claude: its transcript says "Claude Opus 5.5".
        assert_eq!(session_model_id(Provider::Google, &agy(), "Claude Opus 5.5").as_deref(), Some("claude-opus-5-5-medium"));
        assert_eq!(session_model_id(Provider::Google, &agy(), "Gemini 4 Neon (High)").as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(session_model_id(Provider::Google, &[], "Claude Opus 5.5").as_deref(), Some("claude-opus-5-5"));
        assert_eq!(session_model_id(Provider::Anthropic, &[], "Claude Opus 5.5").as_deref(), Some("claude-opus-5-5"));
        assert_eq!(session_model_id(Provider::Google, &agy(), "Antigravity"), None, "a placeholder is no model");
        assert_eq!(session_model_id(Provider::Google, &agy(), ""), None);
    }

    #[test]
    fn effort_rows_are_named_and_send_the_cli_word() {
        let claude = effort_menu(Provider::Anthropic, Some("high"), Some("high"));
        assert_eq!(claude.labels(), ["Low", "Medium", "High", "Extra high", "Max"]);
        assert_eq!(claude.selected(), 2);
        assert_eq!(claude.value_at(3), Some(&Some("xhigh".to_string())));
        assert_eq!(claude.items()[2].detail.as_deref(), Some("Default for new sessions"));
        let agy = effort_menu(Provider::Google, Some("none"), None);
        assert_eq!(agy.labels()[0], "None");
        assert_eq!(agy.selected(), 0);
        assert!(!has_effort(Provider::OpenCode));
    }
}
