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

/// What a person or an agent wrote to `s` last.
fn asked(mut s: SessionRecord, turns: usize, text: &str) -> SessionRecord {
    s.turn_count = turns;
    let mut first = s.recent_messages[0].clone();
    (first.role, first.text) = ("user".into(), text.into());
    s.recent_messages.insert(0, first);
    s
}

const ORDER: &str = "[T3 Code: the agent in T3 thread \"1-2\" sent this message, not the user.]\n\nReview the change.";

fn agent_of(id: &str, by: &str, mins: i64) -> SessionRecord {
    let mut s = quiet(id, mins);
    (s.is_subagent, s.parent_session_id) = (true, Some(by.into()));
    s
}

fn runs_line(ui: &Ui, ids: &Ids) -> Option<String> {
    let key = super::sidebar::one_off_key("tide");
    ids.repo_chevron_buttons.iter().find(|(_, k)| *k == key).map(|(id, _)| ui.nodes[*id].text().trim_start_matches(['\u{25b8}', '\u{25be}', ' ']).to_string())
}

#[test]
fn a_folded_run_takes_its_agents_with_it() {
    let mut run = quiet("run", 3 * 60);
    run.turn_count = 1;
    let (mut ui, mut ids, mut state) = with(vec![quiet("mine", 5), run, agent_of("helper", "run", 3 * 60), agent_of("helpers-own", "helper", 3 * 60)]);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(rows(&ids), ["mine"], "no agent stands by itself");
    assert_eq!(runs_line(&ui, &ids).as_deref(), Some("1 one-off run"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, &super::sidebar::one_off_key("tide"));
    assert_eq!(rows(&ids), ["mine", "run"], "behind its number of agents, as everywhere");
    // The agent that is read keeps its run in sight, and stands under it.
    state.toggle_repo_collapsed(&mut ui, &mut ids, &super::sidebar::one_off_key("tide"));
    state.open_session_in_focus(&mut ui, &mut ids, "helper".into());
    assert_eq!(rows(&ids), ["mine", "run", "helper"]);
    assert_eq!(runs_line(&ui, &ids), None);
}

#[test]
fn a_run_an_agent_ordered_folds_soon_and_a_persons_own_does_not() {
    let (mut ui, mut ids, mut state) = with(vec![
        asked(quiet("just-ended", 5), 2, ORDER),
        asked(quiet("mine", 20), 2, "Review the change."),
        asked(quiet("ordered", 20), 2, ORDER),
        asked(quiet("i-went-on", 20), 2, ORDER),
        asked(quiet("long", 20), 6, ORDER),
    ]);
    let went_on = state.snapshot.all_sessions.iter_mut().find(|s| s.id == "i-went-on").unwrap();
    *went_on = asked(went_on.clone(), 2, "And the tests?");
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(rows(&ids), ["just-ended", "mine", "i-went-on", "long"]);
    assert_eq!(runs_line(&ui, &ids).as_deref(), Some("1 delegated run"));

    let old = state.snapshot.all_sessions.iter_mut().find(|s| s.id == "mine").unwrap();
    (old.turn_count, old.updated_at) = (1, Some(Utc::now() - chrono::Duration::hours(3)));
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(runs_line(&ui, &ids).as_deref(), Some("2 one-off & delegated runs"));
}

#[test]
fn a_run_an_agent_ordered_comes_to_the_person_only_with_a_question() {
    let ids_of = ["answer", "failed", "asks"];
    let (mut ui, mut ids, mut state) = with(ids_of.iter().map(|id| asked(quiet(id, 1), 1, ORDER)).chain([asked(quiet("mine", 1), 1, "Hello")]).collect());
    state.finished_unseen.extend([("answer".to_string(), true), ("mine".to_string(), false)]);
    state.failed_unseen.insert("failed".into());
    set(&mut state, "asks", SessionStatus::Waiting);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(ids_of.map(|id| at(&state, id)), [None, None, Some(Section::NeedsYou)]);
    assert_eq!(at(&state, "mine"), Some(Section::NeedsYou), "one of the person's own does");
}

#[test]
fn how_a_long_run_began_is_read_from_its_transcript() {
    let dir = std::env::temp_dir().join(format!("hearth_openings_{}", std::process::id()));
    let (claude, agy) = (dir.join("claude"), dir.join("agy"));
    for d in [&claude, &agy] {
        std::fs::create_dir_all(d).unwrap();
    }
    let write = |path: &Path, lines: &[serde_json::Value]| std::fs::write(path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let says = |text: &str| serde_json::json!({ "type": "user", "message": { "role": "user", "content": text } });
    let note = serde_json::json!({ "type": "user", "isMeta": true, "message": { "content": "a note" } });
    write(&claude.join("ordered.jsonl"), &[serde_json::json!({ "type": "mode" }), note.clone(), says(ORDER), says("a result")]);
    write(&claude.join("mine.jsonl"), &[note, serde_json::json!({ "type": "user", "message": { "content": [{ "type": "text", "text": "Hello" }] } }), says(ORDER)]);
    let input = |text: String| serde_json::json!({ "type": "USER_INPUT", "content": text });
    write(&agy.join("transcript.jsonl"), &[input("<USER_REQUEST>\n<t3_code_instructions>Ordi".into())]);
    write(&agy.join("transcript_full.jsonl"), &[input(format!("<USER_REQUEST>\n<t3_code_instructions>Ordinary</t3_code_instructions>\n\n{ORDER}"))]);

    let files = [("ordered", claude.join("ordered.jsonl")), ("mine", claude.join("mine.jsonl")), ("agy", agy.join("transcript.jsonl")), ("gone", dir.join("gone.jsonl"))];
    let sessions = files.iter().map(|(id, file)| SessionRecord { source_path: Some(file.clone()), ..quiet(id, 20) }).collect();
    let (mut ui, mut ids, mut state) = with(sessions);
    // As in the window: read by another thread, taken in later.
    state.thumb_sync_mode = false;
    state.openings = Default::default();
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(rows(&ids).len(), 4, "none folds before it is known");
    let begun = std::time::Instant::now();
    while state.sidebar_waits() && begun.elapsed().as_secs() < 20 {
        state.drain_sidebar(&mut ui, &mut ids);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(rows(&ids), ["mine", "gone"]);
    assert_eq!(runs_line(&ui, &ids).as_deref(), Some("2 delegated runs"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_line_is_one_line_high_unless_it_has_more_to_say() {
    let mut branch = quiet("branch", 6);
    branch.branch = Some("feature/tides".into());
    let mut copy = quiet("copy", 7);
    copy.branch = Some("hearth/tides".into());
    let mut plain = quiet("plain", 5);
    plain.title = "A title far too long for the narrowest list that Hearth can show beside a conversation".into();
    let (mut ui, mut ids, mut state) = with(vec![quiet("works", 4), plain, branch, copy, quiet("lead", 8), agent_of("helper", "lead", 9)]);
    set(&mut state, "works", SessionStatus::Answering);
    for size in [(1420.0, 860.0), (1020.0, 640.0)] {
        ui.size = size;
        state.threads_sig = 0;
        state.refresh_sidebar_threads(&mut ui, &mut ids);
        ui.layout();
        let card = |id: &str| ids.thread_rows.iter().find(|r| r.2 == id).unwrap().0;
        let high = |id: &str| ui.nodes[card(id)].rect.h.round();
        assert_eq!(["plain", "branch", "copy", "lead", "works"].map(high), [30.0, 44.0, 44.0, 44.0, 44.0]);
        let says = |id: &str| super::tests_jobs::texts(&ui, card(id));
        assert!(says("plain").ends_with("| 5m") && !says("plain").contains("main"), "{}", says("plain"));
        assert!(says("branch").contains("feature/tides · 6m") && says("copy").contains("\u{2387} worktree · tides · 7m"), "{} {}", says("branch"), says("copy"));
        assert!(says("works").contains("| tide"), "its project: {}", says("works"));
        // Nothing sticks out of its line, on either side.
        for (card, _, id) in &ids.thread_rows {
            let (line, mut inside) = (ui.nodes[*card].rect, ui.nodes[*card].children.clone());
            while let Some(n) = inside.pop() {
                let r = ui.nodes[n].rect;
                assert!(r.y >= line.y - 0.5 && r.bottom() <= line.bottom() + 0.5 && r.right() <= line.right() + 0.5, "{id}: {r:?} in {line:?}");
                inside.extend(ui.nodes[n].children.iter().copied());
            }
        }
    }
}

#[test]
fn a_projects_picture_stands_by_its_name_and_on_lines_away_from_it() {
    let (mut ui, mut ids, mut state) = with(vec![quiet("works", 4), quiet("plain", 5)]);
    set(&mut state, "works", SessionStatus::Answering);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    ui.layout();
    fn pictures(ui: &Ui, at: Id, side: f32) -> usize {
        let own = matches!(ui.nodes[at].kind, Kind::Paint(_)) && ui.nodes[at].rect.w.round() == side;
        usize::from(own) + ui.nodes[at].children.iter().map(|&c| pictures(ui, c, side)).sum::<usize>()
    }
    let header = ids.repo_buttons.iter().find(|(_, r)| r.as_deref() == Some("tide")).unwrap().0;
    let card = |id: &str| ids.thread_rows.iter().find(|r| r.2 == id).unwrap().0;
    assert_eq!([pictures(&ui, header, 16.0), pictures(&ui, card("works"), 14.0), pictures(&ui, card("plain"), 14.0)], [1, 1, 0]);
    super::tests_jobs::picture(&mut ui, "sidebar_project_pictures");
}
