//! The run picker beside the composer: a model picker, an effort picker and what it may do without asking, for the session
//! the composer sends to. It draws into a slot ui.rs leaves for it and rebuilds its widgets only when the target
//! (or what it offers) changes; the lists themselves are Hearth pickers (`pickers.rs`), built when opened.

use crate::pickers::{Owners, PickItem, Pickers};
use crate::run_choices::PickerTarget;
use crate::run_menus::{effort_menu, has_effort, model_efforts, model_menu, Menu};
use crate::theme::{Palette, CONTROL_H_SM};
use hearth_core::{by_effort, split_effort, with_effort, ModelOption, Provider, RunChoice, RunMode};
use std::borrow::Cow;
use hyperpane::widgets::{Id, Len, Ui};

/// The model trigger grows to fit names like "Claude Sonnet 5.5", within these bounds.
const MODEL_MIN_W: f32 = 112.0;
const MODEL_MAX_W: f32 = 200.0;
const EFFORT_MIN_W: f32 = 76.0;
const EFFORT_MAX_W: f32 = 120.0;
const MODE_MIN_W: f32 = 70.0;
const MODE_MAX_W: f32 = 110.0;

struct Widgets {
    model: Id,
    /// None for providers whose CLI takes no effort.
    effort: Option<Id>,
    mode: Id,
}

/// What the picker shows now.
struct Shown {
    target: PickerTarget,
    choice: RunChoice,
    models: Menu,
    efforts: Menu,
    /// The chosen model's own effort levels, when its provider names them.
    levels: Option<Vec<String>>,
    /// What agy listed, one id for each level of a model; empty for the other providers.
    ids: Vec<ModelOption>,
    widgets: Widgets,
    /// Whose models the list offers beside this provider's.
    offered: Vec<Provider>,
    /// The provider whose models the open list shows in place of the target's.
    looked_at: Option<LookedAt>,
    /// Set by [`RunPicker::forget`]: the next sync rebuilds even for the same target.
    stale: bool,
}

/// Another provider's models, looked at before one is picked.
struct LookedAt {
    provider: Provider,
    models: Menu,
    ids: Vec<ModelOption>,
    choice: RunChoice,
}

pub struct RunPicker {
    slot: Id,
    palette: Palette,
    shown: Option<Shown>,
    /// The model and effort pickers' widths now and the widths their longest labels want (100% units).
    model_w: (f32, f32),
    effort_w: (f32, f32),
    /// The provider's sessions never ask, by its setting. Read when it is shown.
    pub never_asks: bool,
}

/// What the composer's "Sending to …" label keeps beside the pickers before the model picker gives way.
pub const LABEL_KEEP_W: f32 = 100.0;
/// The narrowest the model and effort pickers get to leave the label room (their labels ellipsize).
const MODEL_FLOOR_W: f32 = 84.0;
const EFFORT_FLOOR_W: f32 = 60.0;

/// The models as the picker lists them: agy's once each, whatever their levels.
fn listed_once(provider: Provider, listed: &[ModelOption]) -> Cow<'_, [ModelOption]> {
    if provider == Provider::Google { by_effort(listed).into() } else { listed.into() }
}

/// Puts `model` in `choice`. agy runs a model at a level by an id of its own: the level chosen stays, or the nearest.
fn choose_model(choice: &mut RunChoice, model: Option<String>, ids: &[ModelOption]) {
    let id = model.as_deref().and_then(|m| with_effort(ids, m, choice.effort.as_deref()));
    choice.model = model;
    if let Some(id) = id {
        choice.effort = split_effort(&id).map(|(_, level)| level.to_string());
        choice.model = Some(id);
    }
}

/// The row `id` belongs to: an agy id's model, without its level.
fn row_of<'a>(models: &[ModelOption], id: Option<&'a str>) -> Option<&'a str> {
    let model = id.and_then(split_effort).map(|(model, _)| model).filter(|m| models.iter().any(|o| o.id == *m));
    model.or(id)
}

impl RunPicker {
    pub fn new(slot: Id, palette: Palette) -> RunPicker {
        RunPicker { slot, palette, shown: None, model_w: (0.0, 0.0), effort_w: (0.0, 0.0), never_asks: false }
    }

    /// Whether the picker already shows the composer's target (no allocation: it runs after every frame).
    pub fn shows_composer(&self, selected: Option<&hearth_core::SessionRecord>, provider: hearth_core::Provider) -> bool {
        self.shown.as_ref().is_some_and(|s| !s.stale && s.target.is_for_composer(selected, provider))
    }

    /// Whether the picker already shows `target`.
    #[cfg(test)]
    pub fn shows(&self, target: &PickerTarget) -> bool {
        self.shown.as_ref().is_some_and(|s| !s.stale && s.target == *target)
    }

    pub fn target(&self) -> Option<&PickerTarget> {
        self.shown.as_ref().map(|s| &s.target)
    }

    /// The target and the choice on screen, for the send that is about to happen.
    pub fn current(&self) -> Option<(&PickerTarget, &RunChoice)> {
        self.shown.as_ref().map(|s| (&s.target, &s.choice))
    }

    /// Makes the next sync rebuild the picker (the defaults or the provider's model list changed).
    pub fn forget(&mut self) {
        if let Some(s) = self.shown.as_mut() {
            s.stale = true;
        }
    }

    /// Whether the model now chosen takes other effort levels than the ones shown.
    pub fn has_other_levels(&self, listed: &[ModelOption]) -> bool {
        self.shown.as_ref().is_some_and(|s| {
            let models = listed_once(s.target.provider(), listed);
            model_efforts(&models, row_of(&models, s.choice.model.as_deref())) != s.levels.as_deref()
        })
    }

    /// Shows `choice` for `target`, rebuilding the widgets. `defaults` are the provider's settings defaults, which
    /// the lists mark.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pickers: &mut Pickers,
        target: PickerTarget,
        choice: RunChoice,
        defaults: &RunChoice,
        listed: &[ModelOption],
    ) {
        if let Some(old) = self.shown.take() {
            pickers.forget(ui, old.widgets.model);
            if let Some(e) = old.widgets.effort {
                pickers.forget(ui, e);
            }
            pickers.forget(ui, old.widgets.mode);
        }
        ui.clear(self.slot);
        let provider = target.provider();
        let ids = if provider == Provider::Google { listed.to_vec() } else { Vec::new() };
        let listed = listed_once(provider, listed);
        let chosen = row_of(&listed, choice.model.as_deref());
        let models = model_menu(provider, &listed, chosen, row_of(&listed, defaults.model.as_deref()));
        let levels = model_efforts(&listed, chosen);
        let efforts = effort_menu(provider, levels, choice.effort.as_deref(), defaults.effort.as_deref());
        let items = models.pick_items();
        let w = Pickers::fit_width(&items, MODEL_MIN_W, MODEL_MAX_W);
        let model =
            pickers.add_sized(ui, self.slot, items, models.selected(), Len::Px(w), CONTROL_H_SM, "Model for this session");
        self.model_w = (w, w);
        self.effort_w = (0.0, 0.0);
        let effort = (has_effort(provider, levels) || (levels.is_none() && choice.effort.is_some())).then(|| {
            let items = efforts.pick_items();
            let w = Pickers::fit_width(&items, EFFORT_MIN_W, EFFORT_MAX_W);
            self.effort_w = (w, w);
            pickers.add_sized(ui, self.slot, items, efforts.selected(), Len::Px(w), CONTROL_H_SM, "Reasoning effort for this session")
        });
        let modes = modes_of(provider);
        let items = mode_items(&modes, self.never_asks);
        let at = modes.iter().position(|m| *m == choice.mode).unwrap_or(0);
        let w = Pickers::fit_width(&items, MODE_MIN_W, MODE_MAX_W);
        let mode = pickers.add_sized(ui, self.slot, items, at, Len::Px(w), CONTROL_H_SM, "What this session may do without asking");
        paint_mode(ui, mode, choice.mode, self.never_asks, &self.palette);
        self.shown = Some(Shown { target, choice, models, efforts, levels: levels.map(<[String]>::to_vec), ids, widgets: Widgets { model, effort, mode }, offered: Vec::new(), looked_at: None, stale: false });
    }

    /// Lists `providers` beside the models, with what each has `left`: a new session is not bound to one yet.
    pub fn offer(&mut self, pickers: &mut Pickers, mut providers: Vec<Provider>, left: impl Fn(Provider) -> Option<f64>) {
        let Some(shown) = self.shown.as_mut() else { return };
        let current = shown.target.provider();
        if !providers.contains(&current) {
            providers.insert(0, current);
        }
        let at = providers.iter().position(|p| *p == current).unwrap_or(0);
        pickers.set_owners(shown.widgets.model, Owners { left: providers.iter().map(|p| left(*p)).collect(), providers: providers.clone(), current: at });
        shown.offered = providers;
    }

    /// The offered provider at `i`.
    pub fn offered(&self, i: usize) -> Option<Provider> {
        self.shown.as_ref()?.offered.get(i).copied()
    }

    pub fn trigger(&self) -> Option<Id> {
        self.shown.as_ref().map(|s| s.widgets.model)
    }

    /// The rows for `provider`'s models, looked at and not picked yet, and the one its new sessions run.
    pub fn look_at(&mut self, provider: Provider, choice: RunChoice, defaults: &RunChoice, listed: &[ModelOption]) -> (Vec<PickItem>, usize) {
        let ids = if provider == Provider::Google { listed.to_vec() } else { Vec::new() };
        let listed = listed_once(provider, listed);
        let models = model_menu(provider, &listed, row_of(&listed, choice.model.as_deref()), row_of(&listed, defaults.model.as_deref()));
        let rows = (models.pick_items(), models.selected());
        if let Some(shown) = self.shown.as_mut() {
            shown.looked_at = Some(LookedAt { provider, models, ids, choice });
        }
        rows
    }

    /// Row `i` of the provider looked at was picked: that provider, and what its session runs.
    pub fn picked_there(&mut self, i: usize) -> Option<(Provider, RunChoice)> {
        let mut there = self.shown.as_mut()?.looked_at.take()?;
        choose_model(&mut there.choice, there.models.value_at(i)?.clone(), &there.ids);
        Some((there.provider, there.choice))
    }

    /// After a layout: narrows the model picker (down to a floor) so the row it sits in keeps
    /// [`LABEL_KEEP_W`] for the "Sending to …" label and nothing runs past the composer's edge, and widens it back
    /// as room returns. True when it changed a width (the caller lays out again).
    pub fn fit_row(&mut self, ui: &mut Ui) -> bool {
        let Some(shown) = self.shown.as_ref() else { return false };
        let Some(row) = ui.nodes[self.slot].parent else { return false };
        // Widgets built since the last layout have empty rects: fitting by them would shrink nothing right.
        if ui.nodes[self.slot].children.iter().any(|&c| ui.nodes[c].rect.w <= 0.0) {
            return false;
        }
        let z = crate::theme::zoom();
        let rs = &ui.nodes[row].style;
        let inner = ui.nodes[row].rect.w - rs.pad[0] - rs.pad[2];
        if inner <= 1.0 {
            return false;
        }
        let siblings = &ui.nodes[row].children;
        let gaps = rs.gap * siblings.len().saturating_sub(1) as f32;
        // Everything in the row but the label (the one child that fills) and the slot, in screen px.
        let fixed: f32 = siblings
            .iter()
            .filter(|&&c| c != self.slot && ui.nodes[c].visible && !matches!(ui.nodes[c].style.w, Len::Fill(_)))
            .map(|&c| ui.nodes[c].rect.w)
            .sum();
        let (model, effort) = (shown.widgets.model, shown.widgets.effort);
        let effort_now = effort.map_or(0.0, |e| ui.nodes[e].rect.w);
        // The mode picker and the slot's own gaps.
        let slot_rest = ui.nodes[self.slot].rect.w - ui.nodes[model].rect.w - effort_now;
        // What the model and effort pickers may share, in 100% units. The model gives way first, then the effort.
        let budget = ((inner - gaps - fixed - slot_rest) / z - LABEL_KEEP_W).floor();
        let model_w = (budget - self.effort_w.1).clamp(MODEL_FLOOR_W, self.model_w.1);
        let effort_w = if effort.is_some() { (budget - model_w).clamp(EFFORT_FLOOR_W, self.effort_w.1) } else { 0.0 };
        if (model_w - self.model_w.0).abs() < 1.0 && (effort_w - self.effort_w.0).abs() < 1.0 {
            return false;
        }
        self.model_w.0 = model_w;
        ui.nodes[model].style.w = Len::Px(model_w);
        if let Some(e) = effort {
            self.effort_w.0 = effort_w;
            ui.nodes[e].style.w = Len::Px(effort_w);
        }
        ui.mark_dirty(row);
        true
    }

    /// The width the model picker's longest label wants (100% units).
    #[cfg(test)]
    pub fn model_fit_w(&self) -> f32 {
        self.model_w.1
    }


    /// A picker changed: returns the choice as it now stands if it was one of its own.
    pub fn picked(&mut self, pickers: &Pickers, trigger: Id) -> Option<RunChoice> {
        let shown = self.shown.as_mut()?;
        if trigger == shown.widgets.model {
            let value = shown.models.value_at(pickers.selected(trigger))?;
            choose_model(&mut shown.choice, value.clone(), &shown.ids);
        } else if Some(trigger) == shown.widgets.effort {
            let value = shown.efforts.value_at(pickers.selected(trigger))?;
            shown.choice.effort = value.clone();
            let model = shown.choice.model.as_deref().and_then(split_effort).map(|(model, _)| model);
            if let Some(id) = model.and_then(|m| with_effort(&shown.ids, m, value.as_deref())) {
                shown.choice.model = Some(id);
            }
        } else if trigger == shown.widgets.mode {
            shown.choice.mode = *modes_of(shown.target.provider()).get(pickers.selected(trigger))?;
        } else {
            return None;
        }
        Some(shown.choice.clone())
    }

    /// After [`RunPicker::picked`]: the mode's trigger stands out while the session does not ask.
    pub fn paint(&self, ui: &mut Ui) {
        if let Some(s) = &self.shown {
            paint_mode(ui, s.widgets.mode, s.choice.mode, self.never_asks, &self.palette);
        }
    }

    #[cfg(test)]
    fn triggers(&self) -> (Id, Option<Id>, Id) {
        let w = &self.shown.as_ref().unwrap().widgets;
        (w.model, w.effort, w.mode)
    }
}

/// The modes a session of `provider` may be given. Auto only where the CLI has it.
fn modes_of(provider: Provider) -> Vec<RunMode> {
    let has_auto = !RunMode::Auto.cli_args(provider).is_empty();
    [RunMode::Default, RunMode::Auto, RunMode::Plan].into_iter().filter(|m| has_auto || *m != RunMode::Auto).collect()
}

fn mode_items(modes: &[RunMode], never_asks: bool) -> Vec<PickItem> {
    let item = |mode: &RunMode| match mode {
        RunMode::Default if never_asks => PickItem::new("Never asks").detail("Set in Settings, for all its sessions"),
        RunMode::Default => PickItem::new("Ask me").detail("Before it changes files or runs commands"),
        RunMode::Auto => PickItem::new("Auto").detail("Its own safety check decides, from now on"),
        RunMode::Plan => PickItem::new("Plan first").detail("Changes nothing until you agree to its plan"),
    };
    modes.iter().map(item).collect()
}

fn paint_mode(ui: &mut Ui, trigger: Id, mode: RunMode, never_asks: bool, p: &Palette) {
    let (fill, line) = match mode {
        RunMode::Default if never_asks => (p.amber_bg, p.amber.alpha(140)),
        RunMode::Default => (p.surface, p.line),
        RunMode::Auto | RunMode::Plan => (p.ember_soft, p.accent.alpha(140)),
    };
    ui.set_fill(trigger, Some(fill));
    ui.set_border(trigger, Some((1.0, line)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::PickerOutcome;
    use crate::theme::{theme_for, DARK};
    use hyperpane::widgets::{Style, UiEvent};
    use hearth_core::Provider;

    fn picker() -> (Ui, Pickers, RunPicker) {
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let slot = ui.row(ui.root, Style::new());
        (ui, Pickers::new(DARK), RunPicker::new(slot, DARK))
    }

    fn claude_session() -> PickerTarget {
        PickerTarget::Session { provider: Provider::Anthropic, session_id: "s-1".into() }
    }

    fn pick(ui: &mut Ui, pickers: &mut Pickers, trigger: Id, row: usize) -> PickerOutcome {
        pickers.handle(ui, &UiEvent::Clicked(trigger));
        let r = pickers.open_rows()[row];
        pickers.handle(ui, &UiEvent::Clicked(r))
    }

    #[test]
    fn picking_a_model_effort_or_mode_changes_the_choice() {
        let (mut ui, mut pickers, mut picker) = picker();
        let start = RunChoice { model: Some("opus".into()), effort: Some("high".into()), mode: RunMode::Default };
        let listed = [ModelOption::new("opus", "Opus 9"), ModelOption::new("sonnet", "Sonnet 9")];
        picker.show(&mut ui, &mut pickers, claude_session(), start, &RunChoice::default(), &listed);
        ui.layout();
        let (model, effort, mode) = picker.triggers();
        let effort = effort.expect("Claude takes an effort");
        assert_eq!(pickers.selected_label(model), Some("Claude Opus 9"));

        assert_eq!(pick(&mut ui, &mut pickers, model, 2), PickerOutcome::Changed(model), "row 0 is Default, 1 Opus");
        assert_eq!(picker.picked(&pickers, model).unwrap().model.as_deref(), Some("sonnet"));
        assert_eq!(pick(&mut ui, &mut pickers, effort, 4), PickerOutcome::Changed(effort));
        assert_eq!(picker.picked(&pickers, effort).unwrap().effort.as_deref(), Some("max"));
        assert_eq!(pickers.selected_label(effort), Some("Max"));
        // Plan is one pick away: on the way there it is never Auto, which would allow what waits.
        assert_eq!(pickers.selected_label(mode), Some("Ask me"));
        assert_eq!(pick(&mut ui, &mut pickers, mode, 2), PickerOutcome::Changed(mode));
        assert_eq!(picker.picked(&pickers, mode).unwrap().mode, RunMode::Plan);
        assert_eq!(pickers.selected_label(mode), Some("Plan first"));
        assert_eq!(picker.current().unwrap().1.mode, RunMode::Plan);
    }

    #[test]
    fn a_picker_built_since_the_last_layout_is_never_fitted_by_its_empty_rects() {
        // A narrow composer row (label, then the slot), so a fit would shrink the model picker.
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (1020.0, 640.0);
        let row = ui.row(ui.root, Style::new().w(Len::Px(300.0)).gap(6.0));
        ui.text(row, hyperpane::widgets::Label::new("Sending to", crate::theme::fonts().sans, 13.0, DARK.ink), Style::new().w(Len::Fill(1.0)));
        let slot = ui.row(row, Style::new().gap(6.0));
        let (mut pickers, mut picker) = (Pickers::new(DARK), RunPicker::new(slot, DARK));
        ui.layout();
        picker.show(&mut ui, &mut pickers, claude_session(), RunChoice::default(), &RunChoice::default(), &[]);
        let (model, _, _) = picker.triggers();
        let fit = picker.model_fit_w();
        assert!(!picker.fit_row(&mut ui), "fresh widgets, no layout yet: no fit");
        assert_eq!(ui.nodes[model].style.w, Len::Px(fit));
        ui.layout();
        assert!(picker.fit_row(&mut ui), "laid out: the row is too narrow, so it fits");
        assert!(matches!(ui.nodes[model].style.w, Len::Px(w) if w < fit));
    }

    #[test]
    fn a_session_that_never_asks_says_so_and_auto_is_offered_only_where_it_exists() {
        let labels = |p, never| mode_items(&modes_of(p), never).into_iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels(Provider::Anthropic, false), ["Ask me", "Auto", "Plan first"]);
        assert_eq!(labels(Provider::Google, true), ["Never asks", "Auto", "Plan first"]);
        assert_eq!(labels(Provider::Groq, false), ["Ask me", "Plan first"]);
    }

    #[test]
    fn showing_another_target_rebuilds_in_place() {
        let (mut ui, mut pickers, mut picker) = picker();
        picker.show(&mut ui, &mut pickers, claude_session(), RunChoice::default(), &RunChoice::default(), &[]);
        let (old_model, _, _) = picker.triggers();
        assert!(picker.shows(&claude_session()));
        let agy = PickerTarget::NewSession(Provider::Google);
        assert!(!picker.shows(&agy));
        let models = [ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)")];
        let choice = RunChoice { model: Some("gemini-4-neon-high".into()), ..RunChoice::default() };
        picker.show(&mut ui, &mut pickers, agy.clone(), choice, &RunChoice::default(), &models);
        assert!(picker.shows(&agy));
        assert_eq!(ui.nodes[picker.slot].children.len(), 3, "model, effort and mode, once");
        assert!(!pickers.is_trigger(old_model), "the old triggers were let go");
        picker.forget();
        assert!(!picker.shows(&agy));
    }

    #[test]
    fn an_agy_session_running_claude_shows_claude_opus_selected() {
        let (mut ui, mut pickers, mut picker) = picker();
        let target = PickerTarget::Session { provider: Provider::Google, session_id: "agy-1".into() };
        let agy = [ModelOption::new("gemini-4-neon-high", "Gemini Neon (High)"), ModelOption::new("claude-opus-5-5-high", "Claude Opus 5.5 (High)")];
        // What run_choices gives for an agy session whose transcript says "Claude Opus 5.5".
        // The transcript names agy's raw id; its display name alone ("Claude Opus 5.5") would not be enough.
        let id = crate::run_menus::session_model_id(Provider::Google, &agy, Some("claude-opus-5-5-high"), "Claude Opus 5.5");
        let choice = RunChoice { model: id, effort: Some("high".into()), mode: RunMode::Default };
        let defaults = RunChoice { model: Some("gemini-4-neon-high".into()), effort: Some("high".into()), mode: RunMode::Default };
        picker.show(&mut ui, &mut pickers, target, choice, &defaults, &agy);
        let (model, _, _) = picker.triggers();
        let label = pickers.selected_label(model).unwrap();
        assert!(label.starts_with("Claude Opus 5.5"), "{label}");
        assert_eq!(picker.current().unwrap().1.model.as_deref(), Some("claude-opus-5-5-high"));
        let labels: Vec<&str> = pickers.items(model).iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels.iter().filter(|l| l.starts_with("Claude Opus")).count(), 1, "{labels:?}");
    }

    #[test]
    fn agys_models_are_listed_once_and_the_effort_picks_the_level() {
        let (mut ui, mut pickers, mut picker) = picker();
        let listed = [("g-9-neon-high", "G Neon (High)"), ("g-9-neon-low", "G Neon (Low)"), ("claude-9-high", "Claude 9 (High)"), ("claude-9-medium", "Claude 9 (Medium)")]
            .map(|(id, name)| ModelOption::new(id, name));
        let start = RunChoice { model: Some("g-9-neon-low".into()), effort: Some("low".into()), mode: RunMode::Default };
        picker.show(&mut ui, &mut pickers, PickerTarget::NewSession(Provider::Google), start, &RunChoice::default(), &listed);
        ui.layout();
        let (model, effort, _) = picker.triggers();
        let effort = effort.unwrap();
        assert_eq!(pickers.items(model).iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["G Neon", "Claude 9"]);
        assert_eq!((pickers.selected_label(model), pickers.selected_label(effort)), (Some("G Neon"), Some("Low")));
        pick(&mut ui, &mut pickers, effort, 1);
        let choice = picker.picked(&pickers, effort).unwrap();
        assert_eq!((choice.model.as_deref(), choice.effort.as_deref()), (Some("g-9-neon-high"), Some("high")));
        assert!(!picker.has_other_levels(&listed));
        pick(&mut ui, &mut pickers, model, 1);
        let choice = picker.picked(&pickers, model).unwrap();
        assert_eq!((choice.model.as_deref(), choice.effort.as_deref()), (Some("claude-9-high"), Some("high")));
        assert!(picker.has_other_levels(&listed), "medium and high: its own levels are shown next");
    }

    #[test]
    fn providers_without_effort_get_no_effort_picker() {
        let (mut ui, mut pickers, mut picker) = picker();
        let target = PickerTarget::NewSession(Provider::OpenCode);
        picker.show(&mut ui, &mut pickers, target, RunChoice::default(), &RunChoice::default(), &[]);
        assert!(picker.triggers().1.is_none());
        assert_eq!(ui.nodes[picker.slot].children.len(), 2);
    }
}
