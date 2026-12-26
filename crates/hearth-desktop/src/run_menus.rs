//! What the run picker's two lists offer, as plain data: each row's display name, its value, an optional
//! description and section. Kept apart from the widgets so these rules are tested without a window.
//!
//! Rules: rows show display names ("Claude Opus 5.5", "Gemini 4 Neon"), never raw ids; each model appears
//! once (agy's, which it lists once for each effort level, as `hearth_core::by_effort` gives them; a Claude Code alias gives way to the full id it stands for when a session runs that id); the value sent
//! with `--model` stays the id; a current value that is not listed is added, selected. The models are the providers'
//! own lists: none is named here.

use crate::pickers::PickItem;
use hearth_core::{is_model_id, normalize_model_name, Effort, ModelOption, Provider};
use std::collections::HashSet;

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

fn cli_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "Antigravity",
        Provider::Anthropic => "Claude Code",
        Provider::OpenCode => "OpenCode",
        Provider::OpenRouter => "OpenRouter",
        Provider::Mistral => "Mistral",
        Provider::Groq => "Groq",
        Provider::GoogleApi => "AI Studio",
        Provider::Vercel => "Vercel",
        Provider::Added(p) => p.name(),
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

/// What the chosen model `id` is called before its run has said so: "sonnet" is "Claude Sonnet 5.6" by its provider's list.
pub fn listed_name(provider: Provider, models: &[ModelOption], id: &str) -> String {
    let listed = models.iter().find(|m| m.id == id);
    match listed.map(|m| (m.resolved.as_deref(), m.label.as_str())) {
        Some((Some(full), _)) => model_display_name(full),
        Some((None, label)) if provider == Provider::Anthropic => claude_name(label),
        _ if provider == Provider::Anthropic => claude_name(id),
        _ => model_display_name(id),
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

/// How a Claude model is called in full: "opus" and "Opus 5.5" are Claude's.
fn claude_name(name: &str) -> String {
    let name = model_display_name(name);
    let mut c = name.chars();
    let name = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    if name.starts_with("Claude") || name == "Default" { name } else { format!("Claude {name}") }
}

/// The model list for `provider`: `models` is what it last listed. `current` is selected (added when unlisted);
/// `default` (the settings default) is marked.
pub fn model_menu(provider: Provider, models: &[ModelOption], current: Option<&str>, default: Option<&str>) -> Menu {
    let mut items = match provider {
        Provider::Anthropic => claude_items(models, current, default),
        Provider::Google => listed_items(models, true),
        _ => listed_items(models, false),
    };
    if let Some(d) = default.filter(|d| !d.trim().is_empty()) {
        // An alias may have given way to its full id.
        let full = models.iter().find(|m| m.id == d).and_then(|m| m.resolved.as_deref()).filter(|_| d != "default");
        let at = items.iter().position(|i| i.value.as_deref() == Some(d)).or_else(|| items.iter().position(|i| full.is_some() && i.value.as_deref() == full));
        if let Some(item) = at.map(|i| &mut items[i]) {
            item.detail = Some("Default for new sessions".to_string());
        }
    }
    let mut menu = Menu::with_current(items, current, |c| match c {
        Some(id) if provider == Provider::Anthropic => claude_name(id),
        Some(id) => model_display_name(id),
        None if provider.is_api_key() => "Choose a model".to_string(),
        None => "Default model".to_string(),
    });
    if current.is_none() && !provider.is_api_key() {
        let at = menu.selected;
        menu.items[at].detail = Some(format!("The one set in {}", cli_name(provider)));
        // Not the same: the account's own is run even if Claude Code is set to another.
        if let Some(account) = menu.items.iter_mut().find(|i| i.value.as_deref() == Some("default")) {
            account.label = "Your account's model".to_string();
            account.detail = account.detail.take().and_then(|d| d.strip_prefix("Your account's model: ").map(str::to_string));
        }
    }
    if models.is_empty() && provider.is_subscription() {
        let at = menu.selected;
        menu.items[at].detail = Some(format!("Asking {} for its models", cli_name(provider)));
    }
    menu
}

/// Claude Code's own list: the account's default, the newest of each family by its alias, then the older ones. An
/// alias whose exact model is the current or default one is that id's row, so no model is listed twice.
fn claude_items(models: &[ModelOption], current: Option<&str>, default: Option<&str>) -> Vec<MenuItem> {
    let known = |id: &str| [current, default].into_iter().flatten().any(|k| k == id);
    let mut default_row = MenuItem::new(Some("default".to_string()), "Default");
    default_row.detail = Some("Your account's model".to_string());
    let mut items = vec![default_row];
    for m in models {
        if m.id == "default" {
            if let Some(full) = &m.resolved {
                items[0].detail = Some(format!("Your account's model: {}", claude_name(full)));
            }
            continue;
        }
        let full = m.resolved.as_deref().filter(|full| known(full));
        let mut item = MenuItem::new(Some(full.unwrap_or(&m.id).to_string()), claude_name(&m.label));
        if m.older {
            item.section = Some("Older");
        } else {
            let family = m.label.split(' ').next().unwrap_or_default();
            item.detail = Some(format!("Newest {family}"));
        }
        if !items.iter().any(|i| i.value == item.value) {
            items.push(item);
        }
    }
    items
}

/// The effort levels the chosen model takes, when its provider says so.
pub fn model_efforts<'a>(models: &'a [ModelOption], chosen: Option<&str>) -> Option<&'a [String]> {
    let id = chosen.unwrap_or("default");
    models.iter().find(|m| m.id == id).or_else(|| models.iter().find(|m| m.resolved.as_deref() == Some(id)))?.efforts.as_deref()
}

/// A provider's listed models, once each (by id, then by name), grouped by family when asked.
fn listed_items(options: &[ModelOption], sections: bool) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = Vec::with_capacity(options.len());
    // Some providers list hundreds.
    let (mut ids, mut labels) = (HashSet::new(), HashSet::new());
    for o in options {
        let label = if o.label.trim().is_empty() || o.label == o.id { model_display_name(&o.id) } else { o.label.clone() };
        if ids.contains(o.id.as_str()) || labels.contains(&label) {
            continue;
        }
        ids.insert(o.id.as_str());
        labels.insert(label.clone());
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
pub fn session_model_id(provider: Provider, models: &[ModelOption], raw: Option<&str>, shown: &str) -> Option<String> {
    if let Some(id) = raw.map(str::trim).filter(|id| is_model_id(id)) {
        return Some(id.to_string());
    }
    let shown = shown.trim();
    if is_placeholder(provider, shown) {
        return None;
    }
    models.iter().find(|o| o.label == shown || o.id == shown).map(|o| o.id.clone())
}

/// A model name that says nothing about which model ran: no flag may be built from it.
fn is_placeholder(provider: Provider, shown: &str) -> bool {
    let s = shown.to_ascii_lowercase();
    s.is_empty()
        || s == cli_name(provider).to_ascii_lowercase()
        || ["unknown", "claude", "claude code", "antigravity", "nano banana", "gemini"].contains(&s.as_str())
        || s.contains(" + ")
}

pub fn effort_label(cli: &str) -> String {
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

/// The effort list for `provider`: the levels the chosen model takes (`levels`) or else its CLI, by name ("Extra
/// high"), sending the CLI's word.
pub fn effort_menu(provider: Provider, levels: Option<&[String]>, current: Option<&str>, default: Option<&str>) -> Menu {
    let words: Vec<String> = match levels {
        Some(levels) => levels.to_vec(),
        None => Effort::accepted_by(provider).iter().map(|e| e.cli_text().to_string()).collect(),
    };
    let mut items: Vec<MenuItem> = words.into_iter().map(|w| (effort_label(&w), w)).map(|(label, w)| MenuItem::new(Some(w), label)).collect();
    if let Some(d) = default {
        if let Some(item) = items.iter_mut().find(|i| i.value.as_deref() == Some(d)) {
            item.detail = Some("Default for new sessions".to_string());
        }
    }
    Menu::with_current(items, current, |c| match c {
        Some(v) => effort_label(v),
        None => "Default effort".to_string(),
    })
}

/// Whether an effort can be chosen: `levels` are the chosen model's own when known, else `provider`'s CLI says (OpenCode
/// and the API providers take none).
pub fn has_effort(provider: Provider, levels: Option<&[String]>) -> bool {
    levels.map_or_else(|| !Effort::accepted_by(provider).is_empty(), |l| !l.is_empty())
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

    /// What Claude Code answers, shortened.
    fn claude() -> Vec<ModelOption> {
        let model = |id: &str, label: &str, full: &str, efforts: &[&str]| ModelOption {
            resolved: Some(full.to_string()),
            efforts: Some(efforts.iter().map(|e| e.to_string()).collect()),
            ..ModelOption::new(id, label)
        };
        let mut old = model("claude-haiku-8", "Haiku 8", "claude-haiku-8", &[]);
        old.older = true;
        vec![
            model("default", "Default (recommended)", "claude-opus-9-1", &["low", "high", "max"]),
            model("opus", "Opus 9.1", "claude-opus-9-1", &["low", "high", "max"]),
            model("sonnet", "Sonnet 9", "claude-sonnet-9", &["low", "high"]),
            old,
        ]
    }

    #[test]
    fn claudes_own_list_is_shown_newest_first_then_the_older_ones() {
        let menu = model_menu(Provider::Anthropic, &claude(), Some("sonnet"), Some("opus"));
        assert_eq!(menu.labels(), ["Default", "Claude Opus 9.1", "Claude Sonnet 9", "Claude Haiku 8"]);
        assert_eq!(menu.selected(), 2);
        let details: Vec<_> = menu.items().iter().map(|i| i.detail.as_deref()).collect();
        assert_eq!(details, [Some("Your account's model: Claude Opus 9.1"), Some("Default for new sessions"), Some("Newest Sonnet"), None]);
        assert_eq!(menu.items()[3].section, Some("Older"));
        assert_eq!(menu.value_at(2), Some(&Some("sonnet".to_string())), "the alias is what is sent");
        has_no_duplicates(&menu);
    }

    #[test]
    fn a_session_on_the_exact_model_takes_its_aliass_row() {
        let menu = model_menu(Provider::Anthropic, &claude(), Some("claude-opus-9-1"), Some("opus"));
        assert_eq!(menu.labels(), ["Default", "Claude Opus 9.1", "Claude Sonnet 9", "Claude Haiku 8"]);
        assert_eq!((menu.selected(), menu.value_at(1)), (1, Some(&Some("claude-opus-9-1".to_string()))));
        assert_eq!(menu.items()[1].detail.as_deref(), Some("Default for new sessions"), "still marked");
        has_no_duplicates(&menu);
    }

    #[test]
    fn before_claude_code_has_listed_any_the_chosen_model_still_shows() {
        let menu = model_menu(Provider::Anthropic, &[], Some("opus"), Some("opus"));
        assert_eq!(menu.labels(), ["Claude Opus", "Default"]);
        assert_eq!(menu.selected(), 0);
        let menu = model_menu(Provider::Anthropic, &[], Some("default"), Some("default"));
        assert_eq!((menu.labels(), menu.selected()), (vec!["Default"], 0));
        let menu = model_menu(Provider::Mistral, &[], None, None);
        assert_eq!(menu.labels(), ["Choose a model"]);
    }

    #[test]
    fn the_efforts_are_the_chosen_models_own() {
        let list = claude();
        let labels = |chosen: Option<&str>| {
            effort_menu(Provider::Anthropic, model_efforts(&list, chosen), Some("low"), None).labels().join(" ")
        };
        assert_eq!(labels(Some("sonnet")), "Low High");
        assert_eq!(labels(Some("claude-opus-9-1")), "Low High Max", "by its exact id too");
        assert_eq!(labels(None), "Low High Max", "no model: the account's");
        assert_eq!(labels(Some("claude-x-1")), "Low Medium High Extra high Max", "unknown: all the CLI takes");
        assert!(!has_effort(Provider::Anthropic, model_efforts(&list, Some("claude-haiku-8"))));
        assert!(has_effort(Provider::Anthropic, None));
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
        assert_eq!(menu.labels()[0], "Default model");
        assert_eq!(menu.value_at(0), Some(&None));
        assert_eq!(menu.selected(), 0);
    }

    #[test]
    fn with_nothing_chosen_the_two_boxes_and_the_two_first_models_read_apart() {
        let menu = model_menu(Provider::Anthropic, &claude(), None, None);
        assert_eq!(menu.labels()[..3], ["Default model", "Your account's model", "Claude Opus 9.1"]);
        let details: Vec<_> = menu.items()[..2].iter().map(|i| i.detail.as_deref()).collect();
        assert_eq!(details, [Some("The one set in Claude Code"), Some("Claude Opus 9.1")]);
        assert_eq!(effort_menu(Provider::Anthropic, None, None, None).labels()[0], "Default effort");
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
        assert_eq!(session_model_id(Provider::Anthropic, &claude(), None, "Opus 9.1").as_deref(), Some("opus"));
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
        let claude = effort_menu(Provider::Anthropic, None, Some("high"), Some("high"));
        assert_eq!(claude.labels(), ["Low", "Medium", "High", "Extra high", "Max"]);
        assert_eq!(claude.selected(), 2);
        assert_eq!(claude.value_at(3), Some(&Some("xhigh".to_string())));
        assert_eq!(claude.items()[2].detail.as_deref(), Some("Default for new sessions"));
        let agy = effort_menu(Provider::Google, None, Some("none"), None);
        assert_eq!(agy.labels()[0], "None");
        assert_eq!(agy.selected(), 0);
        assert!(!has_effort(Provider::OpenCode, None));
    }

    #[test]
    fn a_run_has_its_models_whole_name_from_the_start() {
        let mut sonnet = ModelOption::new("sonnet", "Sonnet 9");
        assert_eq!(listed_name(Provider::Anthropic, &[sonnet.clone()], "sonnet"), "Claude Sonnet 9");
        sonnet.resolved = Some("claude-sonnet-9-1".into());
        assert_eq!(listed_name(Provider::Anthropic, &[sonnet], "sonnet"), "Claude Sonnet 9.1");
        assert_eq!(listed_name(Provider::Anthropic, &[], "sonnet"), "Claude Sonnet");
        assert_eq!(listed_name(Provider::Google, &[], "gemini-9-neon-high"), "Gemini 9 Neon (High)");
    }
}
