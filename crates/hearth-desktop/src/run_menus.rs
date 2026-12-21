//! What the run picker's two lists offer, as plain data: each row's display name, its value, an optional
//! description and section. Kept apart from the widgets so these rules are tested without a window.
//!
//! Rules: rows show display names ("Claude Opus 5.5", "Gemini 4 Neon (High)"), never raw ids; each model appears
//! once (Claude Code's family aliases give way to the full id when one of that family is known); the value sent
//! with `--model` stays the id; a current value that is not listed is added, selected.

use crate::pickers::PickItem;
use hearth_core::{builtin_models, is_model_id, normalize_model_name, Effort, ModelOption, Provider};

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

    #[cfg(test)]
    pub fn labels(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.label.as_str()).collect()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    #[cfg(test)]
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
        "default" => "Default".to_string(),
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
    // Claude Code's own default (the account's model) is one row; the CLI resolves it.
    let mut default_row = MenuItem::new(Some("default".to_string()), "Default");
    default_row.detail = Some("Your account's model".to_string());
    let mut items = vec![default_row];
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

/// The model a session's follow-ups are shown and sent with, when the session's own model is known exactly: the
/// raw id its transcript names (`raw`, see `hearth_core::transcript_model_id`), else a display name (`shown`, the
/// `SessionRecord::model`) that is exactly a row of the provider's list. Anything else (a placeholder such as
/// "Claude", "Claude Code" or "Antigravity", a name that lost its tier, an unknown name) is `None`: the caller
/// shows and sends the Settings default. Ids are never made up from names.
pub fn session_model_id(provider: Provider, agy_models: &[ModelOption], raw: Option<&str>, shown: &str) -> Option<String> {
    if let Some(id) = raw.map(str::trim).filter(|id| is_model_id(id)) {
        return Some(id.to_string());
    }
    let shown = shown.trim();
    if is_placeholder(provider, shown) {
        return None;
    }
    let listed = |o: &&ModelOption| o.label == shown || o.id == shown;
    match provider {
        Provider::Google => agy_models.iter().find(listed).map(|o| o.id.clone()),
        other => builtin_models(other).iter().find(listed).map(|o| o.id.clone()),
    }
}

/// A model name that says nothing about which model ran: no flag may be built from it.
fn is_placeholder(provider: Provider, shown: &str) -> bool {
    let s = shown.to_ascii_lowercase();
    s.is_empty()
        || s == cli_name(provider).to_ascii_lowercase()
        || ["unknown", "claude", "claude code", "antigravity", "nano banana", "gemini"].contains(&s.as_str())
        || s.contains(" + ")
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
        assert_eq!(menu.labels(), ["Default", "Claude Opus 5.5", "Claude Sonnet", "Claude Haiku", "Claude Fable"]);
        assert_eq!(menu.selected(), 1);
        assert_eq!(menu.value_at(0), Some(&Some("default".to_string())), "Default is one row, sent as `default`");
        assert_eq!(menu.value_at(1), Some(&Some("claude-opus-5-5".to_string())));
        assert_eq!(menu.value_at(2), Some(&Some("sonnet".to_string())), "the id sent is still the alias");
        assert!(menu.labels().iter().all(|l| !l.contains('-')), "no raw ids: {:?}", menu.labels());
        has_no_duplicates(&menu);
    }

    #[test]
    fn claude_aliases_keep_their_rows_when_no_full_id_is_known() {
        let menu = model_menu(Provider::Anthropic, &agy(), Some("sonnet"), None);
        assert_eq!(menu.labels(), ["Default", "Claude Opus", "Claude Sonnet", "Claude Haiku", "Claude Fable"]);
        assert_eq!(menu.selected(), 2);
        assert_eq!(menu.items()[2].detail.as_deref(), Some("Latest Sonnet"));
        let menu = model_menu(Provider::Anthropic, &agy(), Some("default"), Some("default"));
        assert_eq!(menu.selected(), 0, "the account default is its own single row");
        has_no_duplicates(&menu);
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
    fn a_session_model_is_used_only_when_it_is_known_exactly() {
        // The transcript's raw id wins and keeps its tier.
        assert_eq!(
            session_model_id(Provider::Google, &agy(), Some("gemini-4-neon-medium"), "Gemini 4 Neon").as_deref(),
            Some("gemini-4-neon-medium")
        );
        assert_eq!(
            session_model_id(Provider::Google, &agy(), Some("claude-opus-5-5-medium"), "Claude Opus 5.5").as_deref(),
            Some("claude-opus-5-5-medium"),
            "the agy session running Claude sends agy's Claude id"
        );
        // Without one, only an exact row of the list counts.
        assert_eq!(session_model_id(Provider::Google, &agy(), None, "Gemini 4 Neon (High)").as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(session_model_id(Provider::Google, &agy(), None, "Gemini 4 Neon"), None, "a name without its tier");
        assert_eq!(session_model_id(Provider::Google, &agy(), None, "Claude Opus 5.5"), None, "no prefix guessing");
        assert_eq!(session_model_id(Provider::Anthropic, &[], None, "Claude Opus 5.5"), None, "never a slug");
        assert_eq!(session_model_id(Provider::Anthropic, &[], None, "Opus").as_deref(), Some("opus"));
    }

    #[test]
    fn a_placeholder_model_is_never_sent() {
        for shown in ["Claude", "Claude Code", "", "unknown", "Unknown", "Antigravity", "Nano Banana", "Gemini 4 Neon + Nano Banana"] {
            for provider in [Provider::Anthropic, Provider::Google] {
                assert_eq!(session_model_id(provider, &agy(), None, shown), None, "{provider:?} {shown:?}");
            }
        }
        // A placeholder written where the raw id goes is no id either.
        assert_eq!(session_model_id(Provider::Anthropic, &[], Some("Claude"), "Claude"), None);
        assert_eq!(session_model_id(Provider::Anthropic, &[], Some("<synthetic>"), "Claude"), None);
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
