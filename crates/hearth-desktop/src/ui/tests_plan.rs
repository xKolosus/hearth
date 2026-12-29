//! The plan card at the end of the feed and the live strip above the composer.

use super::tests_fixtures::*;
use super::*;
use hearth_core::model::{LiveState, LiveStatus};
use hearth_core::work::{PlanStep, StepState, Work};
use hyperpane::skia::render_offscreen;

fn work(states: &[StepState], doing: Option<&str>) -> Work {
    let mut w = Work::default();
    w.plan = states.iter().enumerate().map(|(i, &state)| PlanStep { text: format!("Step number {}", i + 1), state }).collect();
    w.doing = doing.map(str::to_string);
    w.since = Some(Utc::now() - chrono::Duration::seconds(63));
    w
}

fn show(status: SessionStatus, live: Option<LiveStatus>, w: Work) -> (Ui, Ids, RelayUiState) {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_plan.png"));
    let mut s = make_session("busy", Provider::Anthropic, "hearth", "Claude Opus", "A busy one", "hello", status, 5);
    s.live = live.map(|status| LiveState { status, since: None, name: None, asks: false });
    s.work = w;
    snap.all_sessions = vec![s];
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.selected_session_id = Some("busy".into());
    redraw(&mut ui, &mut ids, &mut state);
    (ui, ids, state)
}

fn redraw(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState) {
    state.selected_sig = 0;
    state.refresh_inspector(ui, ids);
    render_offscreen(ui, 1420, 860, 1.0);
}

fn texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
    let t = ui.nodes[id].text();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    for &k in &ui.nodes[id].children {
        texts(ui, k, out);
    }
}

fn plan_texts(ui: &Ui) -> Option<Vec<String>> {
    let card = (0..ui.nodes.len()).find(|&id| ui.nodes[id].visible && ui.name(id) == Some("Plan"))?;
    let mut out = Vec::new();
    texts(ui, card, &mut out);
    Some(out)
}

use StepState::{Active, Done, Pending};

#[test]
fn a_session_at_work_in_another_app_shows_its_steps_and_what_it_does() {
    let (ui, ids, _) = show(SessionStatus::Idle, Some(LiveStatus::Busy), work(&[Done, Active, Pending], Some("Run every test")));
    assert_eq!(plan_texts(&ui).unwrap(), ["Plan", "Step 2 of 3", "Step number 1", "Step number 2", "Step number 3"]);
    assert!(ui.nodes[ids.live_run_strip].visible);
    assert_eq!(ui.nodes[ids.live_run_label].text(), "Run every test");
    assert_eq!(ui.nodes[ids.live_run_time].text(), "1m 03s");
    assert_eq!(ui.nodes[ids.live_run_preview].text(), "Step 2 of 3 · Step number 2");
    assert!(!ui.nodes[ids.btn_stop_run].visible, "Hearth cannot stop a run that is not its own");
}

#[test]
fn between_two_steps_it_says_thinking_and_an_idle_session_says_nothing() {
    let (ui, ids, _) = show(SessionStatus::Answering, None, work(&[], None));
    assert_eq!(ui.nodes[ids.live_run_label].text(), "Thinking");
    assert!(!ui.nodes[ids.insp_status_badge].visible, "the strip says it, the header does not");
    assert!(plan_texts(&ui).is_none() && !ui.nodes[ids.live_run_preview].visible);
    let (ui, ids, _) = show(SessionStatus::Idle, Some(LiveStatus::Idle), work(&[Done, Done], Some("stale")));
    assert!(!ui.nodes[ids.live_run_strip].visible);
    assert!(plan_texts(&ui).is_none(), "a finished plan goes with its turn");
}

#[test]
fn a_quiet_sessions_unfinished_plan_is_one_line_until_opened() {
    let (mut ui, mut ids, mut state) = show(SessionStatus::Idle, None, work(&[Done, Pending, Pending], None));
    assert_eq!(plan_texts(&ui).unwrap(), ["Plan", "1 of 3 done"]);
    assert!(ids.btn_toggle_plan.is_some());
    state.toggle_plan(&mut ui, &mut ids);
    render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!(plan_texts(&ui).unwrap().len(), 5);
    state.toggle_plan(&mut ui, &mut ids);
    assert_eq!(plan_texts(&ui).unwrap().len(), 2);
}

/// To look at it: set HEARTH_JOB_PICTURES to a folder.
#[test]
fn opening_a_plan_at_the_end_of_a_conversation_brings_its_steps_into_view() {
    for (count, name) in [(4, "plan-opened"), (60, "plan-long")] {
        let states: Vec<StepState> = (0..count).map(|i| if i == 0 { Active } else { Pending }).collect();
        let (mut ui, mut ids, mut state) = show(SessionStatus::Idle, Some(LiveStatus::Busy), work(&states, None));
        let list = ids.insp_messages_list;
        state.toggle_plan(&mut ui, &mut ids);
        // A short window: the conversation is longer than it.
        ui.size = (1420.0, 640.0);
        set_list_scroll(&mut ui, list, 1e9);
        render_offscreen(&mut ui, 1420, 640, 1.0);
        state.toggle_plan(&mut ui, &mut ids);
        let (_, picture) = render_offscreen(&mut ui, 1420, 640, 1.0);
        if let Some(dir) = std::env::var_os("HEARTH_JOB_PICTURES") {
            let file = std::path::Path::new(&dir).join(format!("{name}.png"));
            crate::platform_os::write_png(&file, picture.width(), picture.height(), picture.data()).unwrap();
        }
        let header = ids.btn_toggle_plan.unwrap();
        let all = ui.nodes[list].rect;
        let view = Rect::new(all.x, all.y + 18.0, all.w, all.h - 36.0);
        let card = ui.nodes[ui.nodes[header].parent.unwrap()].rect;
        assert!(card.y >= view.y - 1.0 && ui.nodes[header].rect.bottom() < view.bottom(), "{count}: the header is seen");
        if count == 4 {
            assert!(card.bottom() <= view.bottom() + 1.0, "every step is seen: {} of {}", card.bottom(), view.bottom());
        } else {
            assert!((card.y - view.y).abs() <= 1.0 && card.bottom() > view.bottom(), "from its top, the rest by scrolling");
            let at = get_list_scroll(&ui, list);
            set_list_scroll(&mut ui, list, 1e9);
            ui.layout();
            assert!(get_list_scroll(&ui, list) > at, "there is more below");
        }
    }
}

#[test]
fn a_session_that_waits_for_an_answer_is_not_working() {
    let (ui, ids, _) = show(SessionStatus::Waiting, Some(LiveStatus::Busy), work(&[Active], Some("Asking you a question")));
    assert!(!ui.nodes[ids.live_run_strip].visible);
}
