//! The run picker beside the composer: a model drop-down, an effort drop-down and a plan-mode switch, for the
//! session the composer sends to. It draws into a slot ui.rs leaves for it and rebuilds its widgets when the
//! target changes, since a Hyperpane `Choice` keeps the options it was made with.

use crate::run_choices::PickerTarget;
use crate::run_menus::{effort_menu, model_menu, Menu};
use crate::theme::{btn, fonts, Palette};
use hearth_core::{ModelOption, RunChoice, RunMode};
use hyperpane::widgets::{Choice, Id, Len, Style, Ui, UiEvent};

const ROW_H: f32 = 20.0;
const MODEL_W: f32 = 156.0;
const EFFORT_W: f32 = 76.0;

struct Widgets {
    model: Id,
    effort: Id,
    plan: Id,
}

/// What the picker shows now.
struct Shown {
    target: PickerTarget,
    choice: RunChoice,
    models: Menu,
    efforts: Menu,
    widgets: Widgets,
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

    /// Whether the picker already shows `target`.
    pub fn shows(&self, target: &PickerTarget) -> bool {
        self.shown.as_ref().is_some_and(|s| s.target == *target)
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
        self.shown = None;
    }

    /// Shows `choice` for `target`, rebuilding the widgets.
    pub fn show(&mut self, ui: &mut Ui, target: PickerTarget, choice: RunChoice, agy_models: &[ModelOption]) {
        ui.clear(self.slot);
        let provider = target.provider();
        let models = model_menu(provider, agy_models, choice.model.as_deref());
        let efforts = effort_menu(provider, choice.effort.as_deref());
        let model = self.add_choice(ui, &models, MODEL_W, "Model for this session");
        let effort = self.add_choice(ui, &efforts, EFFORT_W, "Reasoning effort for this session");
        let p = &self.palette;
        let plan = ui.button(
            self.slot,
            btn("Plan", fonts().tab_med, 10.5, p.muted, p.surface_hover),
            Style::new().h(Len::Px(ROW_H)).pad(8.0, 0.0, 8.0, 0.0).radius(2.0).fill(p.bg).border(1.0, p.line),
        );
        ui.set_name(plan, "Plan mode for this session");
        paint_plan(ui, plan, choice.mode, p);
        self.shown = Some(Shown { target, choice, models, efforts, widgets: Widgets { model, effort, plan } });
    }

    /// Takes in an event if it is the picker's, and returns the choice as it now stands; `None` for any other event.
    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent) -> Option<RunChoice> {
        let shown = self.shown.as_mut()?;
        match ev {
            UiEvent::Changed(id) if id == shown.widgets.model => {
                if let Some(value) = shown.models.value_at(ui.choice_selected(id)) {
                    shown.choice.model = value.clone();
                }
            }
            UiEvent::Changed(id) if id == shown.widgets.effort => {
                if let Some(value) = shown.efforts.value_at(ui.choice_selected(id)) {
                    shown.choice.effort = value.clone();
                }
            }
            UiEvent::Clicked(id) if id == shown.widgets.plan => {
                shown.choice.mode = shown.choice.mode.toggled();
                paint_plan(ui, id, shown.choice.mode, &self.palette);
            }
            _ => return None,
        }
        Some(shown.choice.clone())
    }

    fn add_choice(&self, ui: &mut Ui, menu: &Menu, width: f32, name: &str) -> Id {
        let p = &self.palette;
        let labels = menu.labels();
        let id = ui.choice(
            self.slot,
            Choice::new(&labels, menu.selected(), fonts().tab, 10.5, p.body),
            Style::new()
                .w(Len::Px(width))
                .h(Len::Px(ROW_H))
                .pad(7.0, 0.0, 7.0, 0.0)
                .radius(2.0)
                .fill(p.bg)
                .border(1.0, p.line),
        );
        ui.set_name(id, name);
        id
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
            ui.set_fill(plan, Some(p.bg));
            ui.set_border(plan, Some((1.0, p.line)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hearth_core::Provider;

    fn picker() -> (Ui, RunPicker) {
        let mut ui = Ui::new(theme_for(&DARK));
        let slot = ui.row(ui.root, Style::new());
        (ui, RunPicker::new(slot, DARK))
    }

    fn claude_session() -> PickerTarget {
        PickerTarget::Session { provider: Provider::Anthropic, session_id: "s-1".into() }
    }

    #[test]
    fn picking_a_model_effort_or_plan_changes_the_choice() {
        let (mut ui, mut picker) = picker();
        let start = RunChoice { model: Some("opus".into()), effort: Some("high".into()), mode: RunMode::Default };
        picker.show(&mut ui, claude_session(), start, &[]);
        let (model, effort, plan) = {
            let w = &picker.shown.as_ref().unwrap().widgets;
            (w.model, w.effort, w.plan)
        };
        assert_eq!(ui.nodes[model].text(), "Opus");

        ui.set_choice_selected(model, 2);
        assert_eq!(picker.handle(&mut ui, UiEvent::Changed(model)).unwrap().model.as_deref(), Some("sonnet"));
        ui.set_choice_selected(effort, 4);
        assert_eq!(picker.handle(&mut ui, UiEvent::Changed(effort)).unwrap().effort.as_deref(), Some("max"));
        assert_eq!(picker.handle(&mut ui, UiEvent::Clicked(plan)).unwrap().mode, RunMode::Plan);
        assert_eq!(ui.nodes[plan].text(), "Plan: On");
        assert_eq!(picker.current().unwrap().1.mode, RunMode::Plan);
    }

    #[test]
    fn other_events_are_not_the_pickers() {
        let (mut ui, mut picker) = picker();
        assert!(picker.handle(&mut ui, UiEvent::Clicked(0)).is_none(), "nothing shown yet");
        picker.show(&mut ui, claude_session(), RunChoice::default(), &[]);
        let root = ui.root;
        assert!(picker.handle(&mut ui, UiEvent::Clicked(root)).is_none());
    }

    #[test]
    fn showing_another_target_rebuilds_in_place() {
        let (mut ui, mut picker) = picker();
        picker.show(&mut ui, claude_session(), RunChoice::default(), &[]);
        assert!(picker.shows(&claude_session()));
        let agy = PickerTarget::NewSession(Provider::Google);
        assert!(!picker.shows(&agy));
        let models = [ModelOption::new("gemini-4-neon-high", "Gemini 4 Neon (High)")];
        let choice = RunChoice { model: Some("gemini-4-neon-high".into()), ..RunChoice::default() };
        picker.show(&mut ui, agy.clone(), choice, &models);
        assert!(picker.shows(&agy));
        assert_eq!(ui.nodes[picker.slot].children.len(), 3, "model, effort and plan, once");
        picker.forget();
        assert!(!picker.shows(&agy));
    }
}
