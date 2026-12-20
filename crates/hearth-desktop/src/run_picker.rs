//! The run picker beside the composer: a model picker, an effort picker and a plan-mode switch, for the session
//! the composer sends to. It draws into a slot ui.rs leaves for it and rebuilds its widgets only when the target
//! (or what it offers) changes; the lists themselves are Hearth pickers (`pickers.rs`), built when opened.

use crate::pickers::Pickers;
use crate::run_choices::PickerTarget;
use crate::run_menus::{effort_menu, has_effort, model_menu, Menu};
use crate::theme::{btn, fonts, Palette, CONTROL_H_SM, RADII, TEXT_SECONDARY};
use hearth_core::{ModelOption, RunChoice, RunMode};
use hyperpane::widgets::{Id, Len, Style, Ui, UiEvent};

/// The model trigger grows to fit names like "Claude Sonnet 5.5 (Medium)", within these bounds.
const MODEL_MIN_W: f32 = 112.0;
const MODEL_MAX_W: f32 = 200.0;
const EFFORT_MIN_W: f32 = 76.0;
const EFFORT_MAX_W: f32 = 120.0;

struct Widgets {
    model: Id,
    /// None for providers whose CLI takes no effort.
    effort: Option<Id>,
    plan: Id,
}

/// What the picker shows now.
struct Shown {
    target: PickerTarget,
    choice: RunChoice,
    models: Menu,
    efforts: Menu,
    widgets: Widgets,
    /// Set by [`RunPicker::forget`]: the next sync rebuilds even for the same target.
    stale: bool,
}

pub struct RunPicker {
    slot: Id,
    palette: Palette,
    shown: Option<Shown>,
}

impl RunPicker {
    pub fn new(slot: Id, palette: Palette) -> RunPicker {
        RunPicker { slot, palette, shown: None }
    }

    /// Whether the picker already shows the composer's target (no allocation: it runs after every frame).
    pub fn shows_composer(&self, selected: Option<&hearth_core::SessionRecord>, provider: hearth_core::Provider) -> bool {
        self.shown.as_ref().is_some_and(|s| !s.stale && s.target.is_for_composer(selected, provider))
    }

    /// Whether the picker already shows `target`.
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

    /// Makes the next sync rebuild the picker (the defaults or agy's model list changed).
    pub fn forget(&mut self) {
        if let Some(s) = self.shown.as_mut() {
            s.stale = true;
        }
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
        agy_models: &[ModelOption],
    ) {
        if let Some(old) = self.shown.take() {
            pickers.forget(ui, old.widgets.model);
            if let Some(e) = old.widgets.effort {
                pickers.forget(ui, e);
            }
        }
        ui.clear(self.slot);
        let provider = target.provider();
        let models = model_menu(provider, agy_models, choice.model.as_deref(), defaults.model.as_deref());
        let efforts = effort_menu(provider, choice.effort.as_deref(), defaults.effort.as_deref());
        let items = models.pick_items();
        let w = Pickers::fit_width(&items, MODEL_MIN_W, MODEL_MAX_W);
        let model =
            pickers.add_sized(ui, self.slot, items, models.selected(), Len::Px(w), CONTROL_H_SM, "Model for this session");
        let effort = (has_effort(provider) || choice.effort.is_some()).then(|| {
            let items = efforts.pick_items();
            let w = Pickers::fit_width(&items, EFFORT_MIN_W, EFFORT_MAX_W);
            pickers.add_sized(ui, self.slot, items, efforts.selected(), Len::Px(w), CONTROL_H_SM, "Reasoning effort for this session")
        });
        let p = &self.palette;
        let plan = ui.button(
            self.slot,
            btn("Plan", fonts().sans_med, TEXT_SECONDARY, p.muted, p.surface_hover),
            Style::new()
                .h(Len::Px(CONTROL_H_SM))
                .pad(10.0, 0.0, 10.0, 0.0)
                .radius(RADII.control)
                .fill(p.surface)
                .border(1.0, p.line),
        );
        ui.set_name(plan, "Plan mode for this session");
        paint_plan(ui, plan, choice.mode, p);
        self.shown = Some(Shown { target, choice, models, efforts, widgets: Widgets { model, effort, plan }, stale: false });
    }

    /// A picker changed: returns the choice as it now stands if it was the model or effort picker.
    pub fn picked(&mut self, pickers: &Pickers, trigger: Id) -> Option<RunChoice> {
        let shown = self.shown.as_mut()?;
        if trigger == shown.widgets.model {
            let value = shown.models.value_at(pickers.selected(trigger))?;
            shown.choice.model = value.clone();
        } else if Some(trigger) == shown.widgets.effort {
            let value = shown.efforts.value_at(pickers.selected(trigger))?;
            shown.choice.effort = value.clone();
        } else {
            return None;
        }
        Some(shown.choice.clone())
    }

    /// Takes in an event if it is the plan switch's, and returns the choice as it now stands; `None` for any
    /// other event.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Option<RunChoice> {
        let shown = self.shown.as_mut()?;
        match ev {
            UiEvent::Clicked(id) if id == shown.widgets.plan => {
                shown.choice.mode = shown.choice.mode.toggled();
                paint_plan(ui, id, shown.choice.mode, &self.palette);
            }
            _ => return None,
        }
        Some(shown.choice.clone())
    }

    #[cfg(test)]
    fn triggers(&self) -> (Id, Option<Id>, Id) {
        let w = &self.shown.as_ref().unwrap().widgets;
        (w.model, w.effort, w.plan)
    }
}

/// The plan switch lit while plan mode is on, so it is plain the session only plans.
fn paint_plan(ui: &mut Ui, plan: Id, mode: RunMode, p: &Palette) {
    match mode {
        RunMode::Plan => {
            ui.set_text(plan, "Plan: On");
            ui.set_color(plan, p.ember_bright);
            ui.set_fill(plan, Some(p.ember_soft));
            ui.set_border(plan, Some((1.0, p.accent.alpha(140))));
        }
        RunMode::Default => {
            ui.set_text(plan, "Plan: Off");
            ui.set_color(plan, p.muted);
            ui.set_fill(plan, Some(p.surface));
            ui.set_border(plan, Some((1.0, p.line)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::PickerOutcome;
    use crate::theme::{theme_for, DARK};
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
    fn picking_a_model_effort_or_plan_changes_the_choice() {
        let (mut ui, mut pickers, mut picker) = picker();
        let start = RunChoice { model: Some("opus".into()), effort: Some("high".into()), mode: RunMode::Default };
        picker.show(&mut ui, &mut pickers, claude_session(), start, &RunChoice::default(), &[]);
        ui.layout();
        let (model, effort, plan) = picker.triggers();
        let effort = effort.expect("Claude takes an effort");
        assert_eq!(pickers.selected_label(model), Some("Claude Opus"));

        assert_eq!(pick(&mut ui, &mut pickers, model, 1), PickerOutcome::Changed(model));
        assert_eq!(picker.picked(&pickers, model).unwrap().model.as_deref(), Some("sonnet"));
        assert_eq!(pick(&mut ui, &mut pickers, effort, 4), PickerOutcome::Changed(effort));
        assert_eq!(picker.picked(&pickers, effort).unwrap().effort.as_deref(), Some("max"));
        assert_eq!(pickers.selected_label(effort), Some("Max"));
        assert_eq!(picker.handle(&mut ui, UiEvent::Clicked(plan)).unwrap().mode, RunMode::Plan);
        assert_eq!(ui.nodes[plan].text(), "Plan: On");
        assert_eq!(picker.current().unwrap().1.mode, RunMode::Plan);
        assert!(picker.picked(&pickers, plan).is_none(), "the plan switch is no picker");
    }

    #[test]
    fn other_events_are_not_the_pickers() {
        let (mut ui, mut pickers, mut picker) = picker();
        assert!(picker.handle(&mut ui, UiEvent::Clicked(0)).is_none(), "nothing shown yet");
        picker.show(&mut ui, &mut pickers, claude_session(), RunChoice::default(), &RunChoice::default(), &[]);
        let root = ui.root;
        assert!(picker.handle(&mut ui, UiEvent::Clicked(root)).is_none());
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
        assert_eq!(ui.nodes[picker.slot].children.len(), 3, "model, effort and plan, once");
        assert!(!pickers.is_trigger(old_model), "the old triggers were let go");
        picker.forget();
        assert!(!picker.shows(&agy));
    }

    #[test]
    fn an_agy_session_running_claude_shows_claude_opus_selected() {
        let (mut ui, mut pickers, mut picker) = picker();
        let target = PickerTarget::Session { provider: Provider::Google, session_id: "agy-1".into() };
        let agy = hearth_core::builtin_models(Provider::Google);
        // What run_choices gives for an agy session whose transcript says "Claude Opus 5.5".
        let id = crate::run_menus::session_model_id(Provider::Google, &agy, "Claude Opus 5.5");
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
    fn providers_without_effort_get_no_effort_picker() {
        let (mut ui, mut pickers, mut picker) = picker();
        let target = PickerTarget::NewSession(Provider::OpenCode);
        picker.show(&mut ui, &mut pickers, target, RunChoice::default(), &RunChoice::default(), &[]);
        assert!(picker.triggers().1.is_none());
        assert_eq!(ui.nodes[picker.slot].children.len(), 2);
    }
}
