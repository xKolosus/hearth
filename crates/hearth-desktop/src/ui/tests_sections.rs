//! The list's parts: what needs the person, what works, and the projects; the key to the next one; the pages of Builds.

use super::sections::{ends_asking, Section};
use super::tests_fixtures::*;
use super::tests_jobs::job;
use super::*;
use hearth_core::anvil::SlotState;

fn quiet(id: &str, mins: i64) -> SessionRecord {
    let mut s = make_session(id, Provider::Anthropic, "tide", "Claude Opus", id, "hello", SessionStatus::Idle, 0);
    s.updated_at = Some(Utc::now() - chrono::Duration::minutes(mins));
    s
}

fn with(sessions: Vec<SessionRecord>) -> (Ui, Ids, RelayUiState) {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_sections.png"));
    snap.all_sessions = sessions;
    let (mut ui, ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.anvil_status = None;
    state.selected_session_id = None;
    (ui, ids, state)
}

/// The queue with one waiting job of `holder`.
fn queue(holder: &str) -> hearth_core::serve::StatusView {
    let mut status = super::tests_jobs::start().2.anvil_status.unwrap();
    (status.slots, status.unread) = (vec![job(1, holder, SlotState::Queued, Some(1))], Vec::new());
    status
}

fn set(state: &mut RelayUiState, id: &str, status: SessionStatus) {
    state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap().status = status;
}

fn at(state: &RelayUiState, id: &str) -> Option<Section> {
    state.sections.get(id).copied()
}

fn rows(ids: &Ids) -> Vec<&str> {
    ids.thread_rows.iter().map(|r| r.2.as_str()).collect()
}

#[test]
fn each_session_stands_in_one_part_and_what_needs_the_person_comes_first() {
    let (mut ui, mut ids, mut state) = with(["asks", "failed", "answer", "works", "quiet"].iter().enumerate().map(|(i, id)| quiet(id, 5 + i as i64)).collect());
    set(&mut state, "asks", SessionStatus::Waiting);
    set(&mut state, "works", SessionStatus::Answering);
    state.failed_unseen.insert("failed".into());
    state.finished_unseen.insert("answer".into(), false);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(rows(&ids), ["asks", "failed", "answer", "works", "quiet"], "each once");
    let parts = ["asks", "failed", "answer", "works", "quiet"].map(|id| at(&state, id));
    use Section::{NeedsYou, Working};
    assert_eq!(parts, [Some(NeedsYou), Some(NeedsYou), Some(NeedsYou), Some(Working), None]);

    // Opened, it goes back to its project.
    state.select_session(&mut ui, &mut ids, "answer".into());
    state.keep_drafts(&mut ui, &mut ids);
    assert_eq!(at(&state, "answer"), None);
    assert_eq!(rows(&ids).iter().filter(|id| **id == "answer").count(), 1);
}

#[test]
fn what_waits_for_a_job_or_for_its_agents_works() {
    let mut helper = quiet("helper", 1);
    (helper.is_subagent, helper.parent_session_id, helper.status) = (true, Some("lead".into()), SessionStatus::Answering);
    let (mut ui, mut ids, mut state) = with(vec![quiet("builds", 5), quiet("lead", 6), helper]);
    state.finished_unseen.extend([("builds".to_string(), false), ("lead".to_string(), false)]);
    state.anvil_status = Some(queue("builds"));
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!([at(&state, "builds"), at(&state, "lead"), at(&state, "helper")], [Some(Section::Working); 3]);

    // The job is done and the agent too: the answers wait for the person.
    state.anvil_status = None;
    set(&mut state, "helper", SessionStatus::Idle);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!([at(&state, "builds"), at(&state, "lead")], [Some(Section::NeedsYou); 2]);
}

#[test]
fn an_answer_nobody_opens_for_two_days_goes_back_to_its_project() {
    let (mut ui, mut ids, mut state) = with(vec![quiet("new", 60), quiet("old", 3 * 24 * 60)]);
    state.finished_unseen.extend([("new".to_string(), true), ("old".to_string(), true)]);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!([at(&state, "new"), at(&state, "old")], [Some(Section::NeedsYou), None]);
}

#[test]
fn a_line_stays_in_its_part_while_the_pointer_is_on_the_list() {
    let (mut ui, mut ids, mut state) = with(vec![quiet("a", 5), quiet("b", 6)]);
    set(&mut state, "b", SessionStatus::Answering);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(at(&state, "b"), Some(Section::Working));
    ui.hovered = Some(ids.sidebar_threads_list);
    state.hold_list(&mut ui, &mut ids);
    set(&mut state, "b", SessionStatus::Waiting);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(at(&state, "b"), Some(Section::Working), "it says that it asks, where it stands");
    assert_eq!(state.next_asking().as_deref(), Some("b"), "and the key finds it");
    ui.hovered = None;
    state.hold_list(&mut ui, &mut ids);
    assert_eq!(at(&state, "b"), Some(Section::NeedsYou));
}

#[test]
fn the_key_goes_round_what_waits_the_longest_wait_first() {
    let (mut ui, mut ids, mut state) = with(vec![quiet("late", 5), quiet("early", 50), quiet("asks", 1), quiet("other", 2)]);
    set(&mut state, "asks", SessionStatus::Waiting);
    state.finished_unseen.extend([("late".to_string(), false), ("early".to_string(), true)]);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.extend(state.jump_to_most_urgent(&mut ui, &mut ids));
        state.keep_drafts(&mut ui, &mut ids);
    }
    assert_eq!(seen[..2], ["asks", "early"]);
    assert_eq!(seen[2], "late", "what was opened no longer waits");
}

#[test]
fn a_question_at_the_end_is_told_from_an_answer() {
    for asks in ["Done.\n\nShall I commit it?", "**Do you want both?**\n", "Which one (a or b?)"] {
        assert!(ends_asking(asks), "{asks}");
    }
    for says in ["", "Done.", "Why did it fail? The path was wrong.", "Shall I?\n\nI went on."] {
        assert!(!ends_asking(says), "{says}");
    }
}

#[test]
fn builds_holds_the_jobs_and_the_claims() {
    let (mut ui, mut ids, mut state) = build(sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_builds.png")));
    ui.size = (1020.0, 640.0);
    for (view, jobs) in [(ViewMode::Anvil, true), (ViewMode::Claims, false)] {
        state.switch_view(&mut ui, &mut ids, view);
        ui.layout();
        assert_eq!([ui.nodes[ids.anvil.view].visible, ui.nodes[ids.view_claims].visible], [jobs, !jobs]);
        for page in [ids.builds.jobs, ids.builds.claims] {
            let r = ui.nodes[page].rect;
            assert_eq!(ui.interactive_at(r.x + r.w / 2.0, r.y + r.h / 2.0), Some(page), "{view:?}");
        }
    }
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.layout();
    let r = ui.nodes[ids.builds.jobs].rect;
    assert_ne!(ui.interactive_at(r.x + r.w / 2.0, r.y + r.h / 2.0), Some(ids.builds.jobs));
}

#[test]
fn a_working_session_counts_from_when_its_turn_began_and_its_seconds_move_with_the_clock() {
    let ago = |secs| Some(Utc::now() - chrono::Duration::seconds(secs));
    // Another app's session that Hearth finds at work: it says since when, though Hearth did not see it begin.
    let mut long = quiet("long", 0);
    (long.updated_at, long.work.turn_began, long.status) = (ago(1), ago(249), SessionStatus::Answering);
    let (mut ui, mut ids, mut state) = with(vec![long, quiet("again", 6), quiet("fresh", 0)]);
    let said = |ui: &mut Ui, ids: &Ids| {
        ui.layout();
        super::tests_jobs::texts(ui, ids.sidebar_threads_list)
    };
    state.order_sessions();
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    let first = said(&mut ui, &ids);
    assert!(first.contains("4m 09s") || first.contains("4m 10s"), "{first}");
    assert!(first.contains("now"), "under a minute it says now, not seconds: {first}");

    // Built again half a second after a tick, it says what the clock said.
    let tick = Utc::now() + chrono::Duration::seconds(30);
    super::clocks::tick(&mut ui, tick);
    assert_eq!(super::clocks::shown(tick + chrono::Duration::milliseconds(900)), tick);
    assert_eq!(super::clocks::shown(tick + chrono::Duration::seconds(9)), tick + chrono::Duration::seconds(9), "a clock that stands is not followed");

    // At work again with nothing noted yet: not the time since the turn before.
    let again = state.snapshot.all_sessions.iter_mut().find(|s| s.id == "again").unwrap();
    (again.work.turn_began, again.status) = (ago(3000), SessionStatus::Answering);
    state.order_sessions();
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    let then = said(&mut ui, &ids);
    assert!(!then.contains("50m") && (then.contains("0s") || then.contains("1s")), "{then}");
}
