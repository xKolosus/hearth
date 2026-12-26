//! Settings' "Who Does What": for each kind of work, the models that may do it, in order. An agent that hands work on
//! asks Hearth, and the first model with room left on its plan gets it.

use super::settings::sentence_case;
use super::settings_icons::draw_step;
use super::settings_table::KEEP_FREE;
#[allow(unused_imports)]
use super::*;
use crate::model_lists::ModelLists;
use crate::pickers::Owners;
use crate::run_menus::{effort_label, model_efforts, model_menu};
use hearth_core::route::{config::seed_roles, RoleEntry, RoleList, Route, RouteConfig};
use hearth_core::{by_effort, name_to_follow, newest_model, split_effort, with_effort, Effort, ModelOption};

/// A kind of work's card.
pub struct RoleCard {
    pub role: String,
    pub list: Id,
    pub add: Id,
    pub back: Id,
}

/// One model on a card.
pub struct RoleRow {
    pub role: String,
    pub place: usize,
    pub model: Option<Id>,
    pub effort: Option<Id>,
    pub keep: Option<Id>,
    pub up: Id,
    pub down: Id,
    pub remove: Id,
}

#[derive(Default)]
pub struct RoleIds {
    pub cards: Vec<RoleCard>,
    pub rows: Vec<RoleRow>,
}

/// What a click on a card asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleAct {
    Up,
    Down,
    Remove,
}

/// The rows on screen, and the other provider whose models are being looked at.
#[derive(Default)]
pub struct RolesState {
    shown: Vec<(String, Vec<EntryView>)>,
    looked: Option<Menu>,
}

/// A provider's models to choose from: each row and what choosing it means.
#[derive(Clone, Debug, PartialEq)]
struct Menu {
    provider: Provider,
    items: Vec<PickItem>,
    values: Vec<String>,
    selected: usize,
}

/// An entry as its row shows it.
#[derive(Clone, Debug, PartialEq)]
struct EntryView {
    entry: RoleEntry,
    /// `None` for a route without a provider of Hearth's: shown as it is written.
    menu: Option<Menu>,
    offered: Vec<Provider>,
    /// Each effort's words and what is written down for it; empty when it has none to choose.
    efforts: Vec<(String, Option<String>)>,
    effort: usize,
    /// What may be kept free, `None` for "as every plan"; empty when nobody says how much is left.
    keeps: Vec<Option<u32>>,
    usual_keep: u32,
    note: Option<String>,
}

/// A kind of work in the person's words: its name, and what it is.
pub fn role_words(role: &str) -> (String, &'static str) {
    let (name, help) = match role {
        "lead" => ("Leading the Work", "Plans it, shares it out and checks it"),
        "deep" => ("Hard Thinking", "Risky plans, security and reviews"),
        "implementer-hard" => ("Difficult Code", "Changes that need care"),
        "implementer-easy" => ("Everyday Code", "Smaller changes that are clear"),
        "docs" => ("Writing", "Guides, notes and other texts"),
        "chores" => ("Small Chores", "Renames, lists and other quick things"),
        other => return (sentence_case(&other.replace(['-', '_'], " ")), "Added in the settings file"),
    };
    (name.to_string(), help)
}

/// The usual kinds of work, and the ones added in the file.
pub(super) fn role_names(routes: &RouteConfig) -> Vec<String> {
    let mut names: Vec<String> = seed_roles().into_iter().map(|l| l.role).collect();
    for role in routes.role_names(None) {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&role)) {
            names.push(role);
        }
    }
    names
}

fn entries(routes: &RouteConfig, role: &str) -> Vec<RoleEntry> {
    routes.entries_for(role, None).unwrap_or_default().to_vec()
}

/// What `role` has until somebody changes it.
pub fn usual_entries(role: &str) -> Vec<RoleEntry> {
    seed_roles().into_iter().find(|l| l.role.eq_ignore_ascii_case(role)).map(|l| l.entries).unwrap_or_default()
}

pub fn set_entries(routes: &mut RouteConfig, role: &str, entries: Vec<RoleEntry>) {
    match routes.roles.iter_mut().find(|l| l.role.eq_ignore_ascii_case(role)) {
        Some(list) => list.entries = entries,
        None => routes.roles.push(RoleList { role: role.to_string(), entries }),
    }
}

/// Antigravity has an id for each level of a model, so an entry's level is part of its model's name.
fn level_in_id(provider: Provider) -> bool {
    provider == Provider::Google
}

/// `provider`'s models, with the one `entry` stands for chosen.
fn menu_of(provider: Provider, listed: &[ModelOption], entry: Option<&RoleEntry>) -> Menu {
    let mut current = entry.map(|e| e.model.clone());
    let once = if level_in_id(provider) { by_effort(listed) } else { listed.to_vec() };
    if let (true, Some(e)) = (level_in_id(provider), entry) {
        if let Some(id) = newest_model(listed, &e.model, e.effort.as_deref()) {
            current = Some(split_effort(&id).map_or(id.as_str(), |(model, _)| model).to_string());
        }
    }
    let menu = model_menu(provider, &once, current.as_deref(), None);
    let (mut items, mut values, mut selected) = (Vec::new(), Vec::new(), 0);
    for (i, mut item) in menu.pick_items().into_iter().enumerate() {
        // "Whatever the program uses" says nothing about who does the work.
        let Some(value) = menu.value_at(i).cloned().flatten().filter(|v| v != "default") else { continue };
        if i == menu.selected() && current.is_some() {
            selected = items.len();
        }
        if level_in_id(provider) && !listed.is_empty() {
            let id = with_effort(listed, &value, None).unwrap_or_else(|| value.clone());
            item.detail = (name_to_follow(listed, &id) != id).then(|| "Always the newest".to_string());
        }
        items.push(item);
        values.push(value);
    }
    Menu { provider, items, values, selected }
}

/// The entry with `value` of `provider`'s list as its model.
fn with_model(old: &RoleEntry, provider: Provider, listed: &[ModelOption], value: &str) -> RoleEntry {
    let same = Route::parse(&old.route) == Some(Route::of(provider));
    let mut new = RoleEntry { model: value.to_string(), route: Route::of(provider).name().to_string(), effort: None, floor_percent: old.floor_percent.filter(|_| same) };
    if level_in_id(provider) {
        let level = level_of(old, listed).filter(|_| same);
        if let Some(id) = with_effort(listed, value, level.as_deref()) {
            new.model = name_to_follow(listed, &id);
        } else if listed.iter().any(|m| m.id == value) {
            new.model = name_to_follow(listed, value);
        }
    } else if same {
        let takes = levels_of(provider, listed, value);
        new.effort = old.effort.clone().filter(|e| takes.contains(e));
    }
    new
}

/// The level an Antigravity entry runs at.
fn level_of(entry: &RoleEntry, listed: &[ModelOption]) -> Option<String> {
    let id = newest_model(listed, &entry.model, entry.effort.as_deref())?;
    split_effort(&id).map(|(_, level)| level.to_string())
}

/// The levels `model` of `provider` takes, lowest first.
fn levels_of(provider: Provider, listed: &[ModelOption], model: &str) -> Vec<String> {
    let of_model = model_efforts(listed, Some(model)).map(<[String]>::to_vec);
    of_model.unwrap_or_else(|| Effort::accepted_by(provider).iter().map(|e| e.cli_text().to_string()).collect())
}

fn view_of(entry: &RoleEntry, routes: &RouteConfig, offered: &[Provider], lists: &ModelLists) -> EntryView {
    let route = Route::parse(&entry.route);
    let provider = route.and_then(Route::provider);
    let mut view = EntryView { entry: entry.clone(), menu: None, offered: offered.to_vec(), efforts: Vec::new(), effort: 0, keeps: Vec::new(), usual_keep: 0, note: None };
    let Some(provider) = provider else {
        view.note = Some("Hearth cannot use this one yet, so it is passed over".to_string());
        return view;
    };
    let listed = lists.models(provider);
    let menu = menu_of(provider, listed, Some(entry));
    let name = provider_display_name(provider);
    let known = listed.is_empty()
        || if level_in_id(provider) { newest_model(listed, &entry.model, entry.effort.as_deref()).is_some() } else { listed.iter().any(|m| m.id == entry.model || m.resolved.as_deref() == Some(&entry.model)) };
    if !offered.contains(&provider) {
        view.offered.insert(0, provider);
        view.note = Some(format!("{name} is not set up or turned off, so it is passed over"));
    } else if !known {
        view.note = Some(format!("{name} does not list this model now. Choose another one."));
    } else if route.is_some_and(Route::is_third_party) {
        view.note = Some("Only for projects you have not marked as private".to_string());
    }
    if level_in_id(provider) {
        let model = menu.values.get(menu.selected).cloned().unwrap_or_default();
        let levels: Vec<String> = by_effort(listed).into_iter().find(|m| m.id == model).and_then(|m| m.efforts).unwrap_or_default();
        let now = level_of(entry, listed);
        view.effort = levels.iter().position(|l| Some(l) == now.as_ref()).unwrap_or(0);
        view.efforts = levels.into_iter().map(|l| (effort_label(&l), Some(l))).collect();
    } else {
        let mut levels = levels_of(provider, listed, &entry.model);
        if !levels.is_empty() {
            // One written by hand stays to be seen.
            levels.extend(entry.effort.clone().filter(|e| !levels.contains(e)));
            view.effort = entry.effort.as_ref().and_then(|e| levels.iter().position(|l| l == e)).map_or(0, |i| i + 1);
            view.efforts = std::iter::once(("Usual".to_string(), None)).chain(levels.into_iter().map(|l| (effort_label(&l), Some(l)))).collect();
        }
    }
    if provider.is_subscription() {
        let mut steps = KEEP_FREE.to_vec();
        steps.extend(entry.floor_percent.filter(|n| !KEEP_FREE.contains(n)));
        steps.sort_unstable();
        view.keeps = std::iter::once(None).chain(steps.into_iter().map(Some)).collect();
        view.usual_keep = u32::try_from(routes.floor_percent(Route::of(provider))).unwrap_or(0);
    }
    view.menu = Some(menu);
    view
}

fn keep_words(n: u32) -> String {
    if n == 0 { "Use it all".to_string() } else { format!("Keep {n}%") }
}

/// How much `provider` has left (0 to 1) by the windows that count (`counting_quota`), where it says so
/// itself: an estimate is no reason to choose another.
pub fn left_of(quota: &[hearth_core::QuotaBucket], provider: Provider) -> Option<f64> {
    Some(hearth_core::summarize_provider_quota(quota, provider)).filter(|s| !s.is_estimate).and_then(|s| s.remaining_fraction)
}

impl RelayUiState {
    /// Shows each kind of work's models as the config has them. A list that is open is left alone until it closes.
    pub fn show_roles(&mut self, ui: &mut Ui, ids: &mut Ids, lists: &ModelLists) {
        if self.view != ViewMode::Settings || self.pickers.open_overlay().is_some() {
            return;
        }
        let offered = self.offered_providers();
        let routes = &self.config.routes;
        let view = |role: &String| (role.clone(), entries(routes, role).iter().map(|e| view_of(e, routes, &offered, lists)).collect());
        let now: Vec<(String, Vec<EntryView>)> = ids.set.roles.cards.iter().map(|c| &c.role).map(view).collect();
        if now == self.settings.roles.shown {
            return;
        }
        for row in std::mem::take(&mut ids.set.roles.rows) {
            for picker in [row.model, row.effort, row.keep].into_iter().flatten() {
                self.pickers.forget(ui, picker);
            }
        }
        for (n, (role, views)) in now.iter().enumerate() {
            let card = &ids.set.roles.cards[n];
            ui.clear(card.list);
            ui.set_visible(card.back, entries(&self.config.routes, role) != usual_entries(role) && !usual_entries(role).is_empty());
            if views.is_empty() {
                let said = Label::new("No model does this work until you add one.", fonts().sans, TEXT_SECONDARY, self.palette.muted);
                ui.text(card.list, said, Style::new().pad(16.0, 0.0, 16.0, 12.0));
            }
            let list = card.list;
            for (place, view) in views.iter().enumerate() {
                let row = self.role_row(ui, list, role, place, views.len(), view);
                ids.set.roles.rows.push(row);
            }
        }
        self.settings.roles.shown = now;
        ui.damage_all();
    }

    fn role_row(&mut self, ui: &mut Ui, list: Id, role: &str, place: usize, of: usize, view: &EntryView) -> RoleRow {
        let (p, f) = (self.palette, fonts());
        let wide = || Style::new().w(Len::Fill(1.0));
        let (title, _) = role_words(role);
        let name = |what: &str| format!("{title}, {}: {what}", place + 1);
        let cell = ui.column(list, wide().pad(16.0, 0.0, 10.0, if place + 1 == of { 12.0 } else { 8.0 }).gap(3.0));
        let row = ui.row(cell, wide().gap(8.0).cross(Align::Center));
        ui.text(row, Label::new(&format!("{}", place + 1), f.tab, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(12.0)));
        let logo = view.menu.as_ref().map(|m| m.provider);
        let mark = Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            if let Some(provider) = logo {
                draw_provider_logo(c, r, provider);
            }
        });
        ui.custom(row, mark, Style::new().size(16.0, 16.0));
        let counting = self.counting_quota();
        let model = view.menu.as_ref().map(|menu| {
            let id = self.pickers.add(ui, row, menu.items.clone(), menu.selected, Len::Fill(1.0), &name("model"));
            let current = view.offered.iter().position(|o| *o == menu.provider).unwrap_or(0);
            self.pickers.set_owners(id, Owners { left: view.offered.iter().map(|o| left_of(&counting, *o)).collect(), providers: view.offered.clone(), current });
            id
        });
        if model.is_none() {
            let written = format!("{} ({})", view.entry.model, view.entry.route);
            ui.text(row, Label::new(&written, f.sans, TEXT_UI, p.body).ellipsis(Ellipsis::End), wide());
        }
        // Their places stay in line when one of them is not there.
        let mut beside = |ui: &mut Ui, w: f32, items: Vec<PickItem>, at: usize, what: &str| {
            if items.is_empty() {
                ui.column(row, Style::new().w(Len::Px(w)).h(Len::Px(1.0)));
                return None;
            }
            Some(self.pickers.add(ui, row, items, at, Len::Px(w), &name(what)))
        };
        let efforts = view.efforts.iter().map(|(words, _)| PickItem::new(words)).collect();
        let effort = beside(ui, 104.0, efforts, view.effort, "effort");
        let keeps = view.keeps.iter().map(|k| match k {
            None => PickItem::new("Usual limit").detail(format!("{}, as in Usage Limits", keep_words(view.usual_keep))),
            Some(n) => PickItem::new(keep_words(*n)),
        });
        let at = view.keeps.iter().position(|k| *k == view.entry.floor_percent).unwrap_or(0);
        let keep = beside(ui, 112.0, keeps.collect(), at, "how much of the plan stays free");
        let button = |ui: &mut Ui, what: &str, draw: Box<dyn Fn(&mut dyn Canvas, Rect)>| {
            let id = ui.row(row, Style::new().size(24.0, 24.0).main(Align::Center).cross(Align::Center).radius(RADII.badge).clickable());
            ui.custom(id, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw(c, r)), Style::new().size(14.0, 14.0));
            ui.set_name(id, &name(what));
            id
        };
        // The first cannot go up nor the last down: those are drawn faint.
        let ink = |can: bool| if can { p.body } else { p.line };
        let (up_ink, down_ink) = (ink(place > 0), ink(place + 1 < of));
        let up = button(ui, "earlier", Box::new(move |c, r| draw_step(c, r, true, up_ink)));
        let down = button(ui, "later", Box::new(move |c, r| draw_step(c, r, false, down_ink)));
        let remove = ui.button(row, btn("\u{d7}", f.sans, TEXT_UI, p.muted, p.surface_hover), Style::new().size(24.0, 24.0).radius(RADII.badge));
        ui.set_name(remove, &name("take it off the list"));
        if let Some(note) = &view.note {
            let quiet = note.starts_with("Only");
            ui.text(cell, Label::new(note, f.sans, TEXT_SECONDARY, if quiet { p.muted } else { p.amber }).ellipsis(Ellipsis::End), wide().pad(44.0, 0.0, 0.0, 0.0));
        }
        RoleRow { role: role.to_string(), place, model, effort, keep, up, down, remove }
    }

    fn role_view(&self, row: &RoleRow) -> Option<&EntryView> {
        self.settings.roles.shown.iter().find(|(role, _)| *role == row.role)?.1.get(row.place)
    }

    /// Shows the models of the `owner`th provider in the open list of `trigger`; gives that provider when the list is
    /// one of these.
    pub fn look_at_role_provider(&mut self, ui: &mut Ui, ids: &Ids, trigger: Id, owner: usize, lists: &ModelLists) -> Option<Provider> {
        let row = ids.set.roles.rows.iter().find(|r| r.model == Some(trigger))?;
        let view = self.role_view(row)?;
        let provider = *view.offered.get(owner)?;
        let menu = match &view.menu {
            Some(menu) if menu.provider == provider => menu.clone(),
            _ => menu_of(provider, lists.models(provider), None),
        };
        self.pickers.show_items(ui, owner, menu.items.clone(), menu.selected);
        self.settings.roles.looked = Some(menu);
        Some(provider)
    }

    /// The list of a kind of work after a choice in one of its rows: `item` of another provider's models, else what
    /// the picker holds now.
    pub fn role_picked(&mut self, ids: &Ids, trigger: Id, item: Option<usize>, lists: &ModelLists) -> Option<(String, Vec<RoleEntry>)> {
        let looked = self.settings.roles.looked.take();
        let row = ids.set.roles.rows.iter().find(|r| [r.model, r.effort, r.keep].contains(&Some(trigger)))?;
        let view = self.role_view(row)?;
        let menu = view.menu.as_ref()?;
        let at = self.pickers.selected(trigger);
        let listed = lists.models(menu.provider);
        let mut entry = view.entry.clone();
        if row.model == Some(trigger) {
            let (menu, at) = match item {
                Some(item) => (looked.as_ref()?, item),
                None => (menu, at),
            };
            entry = with_model(&entry, menu.provider, lists.models(menu.provider), menu.values.get(at)?);
        } else if row.keep == Some(trigger) {
            entry.floor_percent = *view.keeps.get(at)?;
        } else {
            let (_, level) = view.efforts.get(at)?;
            if level_in_id(menu.provider) {
                let id = with_effort(listed, menu.values.get(menu.selected)?, level.as_deref())?;
                entry = RoleEntry { model: name_to_follow(listed, &id), effort: None, ..entry };
            } else {
                entry.effort.clone_from(level);
            }
        }
        let mut all = entries(&self.config.routes, &row.role);
        *all.get_mut(row.place)? = entry;
        Some((row.role.clone(), all))
    }

    /// The list of a kind of work after a press on `id`, and where that row's model is then.
    pub fn role_pressed(&self, ids: &Ids, id: Id) -> Option<(String, Vec<RoleEntry>, Option<(usize, RoleAct)>)> {
        if let Some(card) = ids.set.roles.cards.iter().find(|c| c.back == id) {
            return Some((card.role.clone(), usual_entries(&card.role), None));
        }
        let (row, act) = ids.set.roles.rows.iter().find_map(|r| {
            let act = [(r.up, RoleAct::Up), (r.down, RoleAct::Down), (r.remove, RoleAct::Remove)].into_iter().find(|(b, _)| *b == id)?.1;
            Some((r, act))
        })?;
        let mut all = entries(&self.config.routes, &row.role);
        let (at, last) = (row.place, all.len().checked_sub(1)?);
        let to = match act {
            RoleAct::Up => at.saturating_sub(1),
            RoleAct::Down => (at + 1).min(last),
            RoleAct::Remove => at,
        };
        if act == RoleAct::Remove {
            all.remove(at.min(last));
        } else {
            all.swap(at.min(last), to);
        }
        Some((row.role.clone(), all, Some((to, act))))
    }

    /// The list of the kind of work whose "Add" is `id`, with one more model: the first that is not on it yet.
    pub fn role_added(&self, ids: &Ids, id: Id, lists: &ModelLists) -> Option<(String, Vec<RoleEntry>)> {
        let role = ids.set.roles.cards.iter().find(|c| c.add == id)?.role.clone();
        let mut all = entries(&self.config.routes, &role);
        let blank = RoleEntry { model: String::new(), route: String::new(), effort: None, floor_percent: None };
        let mut free = self.offered_providers().into_iter().flat_map(|provider| {
            let listed = lists.models(provider);
            let blank = blank.clone();
            menu_of(provider, listed, None).values.into_iter().map(move |v| with_model(&blank, provider, listed, &v))
        });
        let new = free.find(|e| !all.iter().any(|a| is_same(a, e, lists)))?;
        all.push(new);
        Some((role, all))
    }
}

/// Whether both stand for one model now: "Gemini Neon" and "Gemini Neon (High)" can.
fn is_same(a: &RoleEntry, b: &RoleEntry, lists: &ModelLists) -> bool {
    let now = |e: &RoleEntry| Route::parse(&e.route).and_then(Route::provider).and_then(|p| newest_model(lists.models(p), &e.model, e.effort.as_deref()));
    a.route == b.route && (a.model == b.model || now(a).is_some_and(|id| now(b) == Some(id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agy() -> Vec<ModelOption> {
        let option = ModelOption::new;
        vec![option("claude-opus-5-5-high", "Claude Opus 5.5 (High)"), option("claude-opus-5-6-low", "Claude Opus 5.6 (Low)"), option("claude-opus-5-6-high", "Claude Opus 5.6 (High)"), option("gemini-helium-high", "Gemini Helium (High)")]
    }

    #[test]
    fn a_new_choice_follows_the_newest_and_keeps_the_level() {
        let old = RoleEntry { floor_percent: Some(30), ..RoleEntry::new("Claude Opus (Low)", Route::Agy, None) };
        let menu = menu_of(Provider::Google, &agy(), Some(&old));
        assert_eq!(menu.values[menu.selected], "claude-opus-5-6");
        let helium = with_model(&old, Provider::Google, &agy(), "gemini-helium");
        assert_eq!((helium.model.as_str(), helium.floor_percent), ("Gemini Helium (High)", Some(30)), "the nearest level it has");
        assert_eq!(with_model(&old, Provider::Google, &agy(), "claude-opus-5-6").model, "Claude Opus (Low)");
        assert_eq!(with_model(&old, Provider::Google, &agy(), "claude-opus-5-5").model, "claude-opus-5-5-high", "an older one is that one for good");
        let opus = with_model(&old, Provider::Anthropic, &[ModelOption::new("opus", "Opus 9")], "opus");
        assert_eq!(opus, RoleEntry::new("opus", Route::ClaudePlan, None), "the other plan's limit is not taken along");
    }

    #[test]
    fn every_usual_kind_of_work_has_words_of_its_own() {
        for list in seed_roles() {
            assert_ne!(role_words(&list.role).1, "Added in the settings file", "{}", list.role);
        }
        assert_eq!(role_words("release-notes").0, "Release notes");
    }

    #[test]
    fn a_kind_of_work_added_in_the_file_has_a_card_too() {
        let mut routes = RouteConfig::default();
        routes.roles.retain(|l| l.role != "docs");
        set_entries(&mut routes, "release-notes", vec![RoleEntry::new("haiku", Route::ClaudePlan, None)]);
        let names = role_names(&routes);
        assert!(names.contains(&"docs".to_string()) && names.last().unwrap() == "release-notes");
        assert!(entries(&routes, "docs").is_empty());
    }
}
