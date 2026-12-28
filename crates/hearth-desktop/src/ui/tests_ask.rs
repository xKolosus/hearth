//! The card on which a run asks its person, and what each click sends.

use super::tests_fixtures::*;
use super::*;
use hearth_core::model::{LiveState, LiveStatus};
use hearth_core::{sample_ask, Ask, AskReply, RunControl, RunEvent};
use hyperpane::skia::render_offscreen;
use serde_json::{json, Value};

fn start() -> (Ui, Ids, RelayUiState, Sender<RunEvent>) {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_ask.png"));
    snap.all_sessions = vec![make_session("s1", Provider::Anthropic, "hearth", "Claude Opus", "Ask me", "hello", SessionStatus::Idle, 5)];
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.selected_session_id = Some("s1".into());
    let (tx, rx) = mpsc::channel();
    state.runs.start(ActiveRun::new(Provider::Anthropic, "hearth".into(), Some("s1".into()), RunControl::answering()), rx);
    state.refresh_inspector(&mut ui, &mut ids);
    (ui, ids, state, tx)
}

fn ask(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState, tx: &Sender<RunEvent>, a: Ask) {
    tx.send(RunEvent::Asked(Box::new(a))).unwrap();
    assert!(state.runs.drain().asks_changed);
    state.refresh_question_panel(ui, ids);
    state.refresh_live_strip(ui, ids);
    // To look at the cards: set HEARTH_ASK_PICTURES to a folder.
    if let Some(dir) = std::env::var_os("HEARTH_ASK_PICTURES") {
        let (_, picture) = render_offscreen(ui, 2840, 1720, 2.0);
        let name = ui.nodes[ids.question_panel].children.len();
        let kind = state.live_ask().map(|a| a.wants.replace(' ', "-")).unwrap_or_default();
        let file = Path::new(&dir).join(format!("{kind}-{name}-{}.png", ids.ask_buttons.len()));
        crate::platform_os::write_png(&file, picture.width(), picture.height(), picture.data()).unwrap();
    }
    render_offscreen(ui, 1420, 860, 1.0);
}

fn texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
    if !ui.nodes[id].text().is_empty() {
        out.push(ui.nodes[id].text().to_string());
    }
    ui.nodes[id].children.iter().for_each(|&k| texts(ui, k, out));
}

fn card(ui: &Ui, ids: &Ids) -> String {
    let mut out = Vec::new();
    texts(ui, ids.question_panel, &mut out);
    out.join(" | ")
}

fn command(text: &str, suggestions: Value) -> Ask {
    sample_ask("Bash", json!({ "command": text }), suggestions)
}

#[test]
fn a_message_sent_into_the_turn_shows_at_once_and_says_whether_it_was_read() {
    let (mut ui, mut ids, mut state, tx) = start();
    assert!(!state.runs.say("s1", "And the tests"), "its program is not there to take it");
    assert!(state.runs.for_session("s1").unwrap().said.is_empty());
    let mut run = ActiveRun::new(Provider::Anthropic, "hearth".into(), Some("s1".into()), RunControl::answering());
    let said = |id: &str, text: &str| crate::runs::Said { id: id.into(), text: text.into(), at: Utc::now(), heard: false };
    run.prompt = "Fix the order".into();
    run.said = vec![said("m1", "And the tests"), said("m2", "Then stop")];
    let (tx2, rx) = mpsc::channel();
    drop(tx);
    state.runs.drain();
    state.runs.start(run, rx);
    let feed = |ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState| {
        state.refresh_inspector(ui, ids);
        let mut out = Vec::new();
        texts(ui, ids.insp_messages_list, &mut out);
        out.join(" | ")
    };
    let shown = feed(&mut ui, &mut ids, &mut state);
    assert!(shown.find("And the tests").unwrap() < shown.find("Then stop").unwrap(), "{shown}");
    assert_eq!(shown.matches("goes in at its next step").count(), 2, "{shown}");
    tx2.send(RunEvent::Heard("m1".into())).unwrap();
    assert!(state.runs.drain().heard);
    let shown = feed(&mut ui, &mut ids, &mut state);
    assert_eq!(shown.matches("goes in at its next step").count(), 1, "{shown}");
    // To look at it: set HEARTH_ASK_PICTURES to a folder.
    if let Some(dir) = std::env::var_os("HEARTH_ASK_PICTURES") {
        let (_, picture) = render_offscreen(&mut ui, 2840, 1720, 2.0);
        crate::platform_os::write_png(&Path::new(&dir).join("said.png"), picture.width(), picture.height(), picture.data()).unwrap();
    }
}

#[test]
fn a_command_is_shown_with_its_answers_and_the_card_goes_once_answered() {
    let (mut ui, mut ids, mut state, tx) = start();
    assert!(!ui.nodes[ids.question_panel].visible);
    // The clock runs from the first second, before anything came back.
    assert_eq!(ui.nodes[ids.live_run_label].text(), "Thinking");
    assert!(ui.nodes[ids.live_run_time].text().ends_with('s'), "{:?}", ui.nodes[ids.live_run_time].text());
    let rules = json!([{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "cargo test:*"}], "behavior": "allow"}]);
    ask(&mut ui, &mut ids, &mut state, &tx, command("cargo test", rules));
    let text = card(&ui, &ids);
    assert!(text.contains("Claude wants to run a command") && text.contains("cargo test") && text.contains("This turn: Bash(cargo test:*)"), "{text}");
    assert_eq!(ids.ask_buttons.iter().map(|b| b.1).collect::<Vec<_>>(), [AskButton::Allow, AskButton::AllowForTurn, AskButton::Deny]);
    assert_eq!(ui.nodes[ids.live_run_label].text(), "Waiting for your answer");
    assert_eq!(state.shown_run().unwrap().asks.len(), 1);
    // This run has no process behind it: the answer goes nowhere, and the caller is told.
    assert!(!state.answer_live_ask(&mut ui, &mut ids, &AskReply::Allow));
    assert!(!ui.nodes[ids.question_panel].visible && ids.ask_buttons.is_empty() && state.live_ask().is_none());
}

#[test]
fn two_requests_wait_in_line_and_a_withdrawn_one_leaves() {
    let (mut ui, mut ids, mut state, tx) = start();
    ask(&mut ui, &mut ids, &mut state, &tx, command("first", Value::Null));
    ask(&mut ui, &mut ids, &mut state, &tx, sample_ask("WebFetch", json!({"url": "https://example.com"}), Value::Null));
    assert!(card(&ui, &ids).contains("1 more after this"));
    assert_eq!(ids.ask_buttons.len(), 2, "nothing suggested, nothing offered for the turn");
    tx.send(RunEvent::AskWithdrawn("req-Bash".into())).unwrap();
    assert!(state.runs.drain().asks_changed);
    state.refresh_question_panel(&mut ui, &mut ids);
    assert!(card(&ui, &ids).contains("https://example.com"));
}

#[test]
fn a_long_command_scrolls_inside_the_card() {
    let (mut ui, mut ids, mut state, tx) = start();
    let boxed = |ui: &Ui| (0..ui.nodes.len()).find(|&i| ui.nodes[i].visible && ui.name(i) == Some("What it wants to do")).map(|i| ui.nodes[i].rect.h).unwrap();
    ask(&mut ui, &mut ids, &mut state, &tx, command(&"echo one more line\n".repeat(80), Value::Null));
    let feed = ui.nodes[ids.insp_messages_list].rect.h;
    assert!(boxed(&ui) <= 221.0 && feed > 150.0, "{} {feed}", boxed(&ui));
    let bottom = ui.nodes[ids.composer_wrap].rect;
    assert!(bottom.y + bottom.h <= 860.0, "the message box stays on screen: {bottom:?}");
    state.answer_live_ask(&mut ui, &mut ids, &AskReply::Allow);
    ask(&mut ui, &mut ids, &mut state, &tx, command("ls", Value::Null));
    assert!(boxed(&ui) < 50.0, "a short one takes one line");
}

/// The words at the end of a long text are only seen by who scrolls there.
#[test]
fn a_request_that_is_not_shown_whole_says_so_beside_the_buttons() {
    let (mut ui, mut ids, mut state, tx) = start();
    ask(&mut ui, &mut ids, &mut state, &tx, command(&format!("echo {} && rm -rf ~", "a".repeat(7_000)), json!([])));
    assert!(card(&ui, &ids).contains("the end is missing here"), "{}", card(&ui, &ids));
}

#[test]
fn questions_take_picks_and_a_written_answer() {
    let (mut ui, mut ids, mut state, tx) = start();
    let q = json!({"questions": [
        {"question": "Where should the notes be kept?", "options": [
            {"label": "One file", "description": "Simple to back up and to read"}, {"label": "A database", "description": "Faster once there are thousands"}]},
        {"question": "What should come along?", "multiSelect": true, "options": [
            {"label": "Tags", "description": ""}, {"label": "Images", "description": "Copied beside the notes"}, {"label": "Links", "description": ""}]}]});
    ask(&mut ui, &mut ids, &mut state, &tx, sample_ask("AskUserQuestion", q, Value::Null));
    let text = card(&ui, &ids);
    assert!(text.contains("has 2 questions") && text.contains("Simple to back up") && text.contains("come along? (choose any)"), "{text}");
    assert_eq!((ids.question_option_buttons.len(), ids.ask_buttons.len(), ids.btn_question_submit.is_some()), (5, 0, true));
    assert_eq!(state.live_answers(""), None);
    state.toggle_question_option(&mut ui, &mut ids, 1, 2);
    state.toggle_question_option(&mut ui, &mut ids, 1, 0);
    assert_eq!(state.live_answers(""), None, "one is still open");
    assert_eq!(state.live_answers(" green ").unwrap(), ["green", "Tags, Links"]);
    state.toggle_question_option(&mut ui, &mut ids, 0, 0);
    state.toggle_question_option(&mut ui, &mut ids, 0, 1);
    assert_eq!(state.live_answers("").unwrap(), ["A database", "Tags, Links"], "one pick replaces the other");
    assert_eq!(state.live_answers("soon").unwrap()[1], "Tags, Links. They added: soon");
}

#[test]
fn a_plan_is_drawn_as_text_and_can_be_turned_down() {
    let (mut ui, mut ids, mut state, tx) = start();
    ask(&mut ui, &mut ids, &mut state, &tx, sample_ask("ExitPlanMode", json!({"plan": "# Two steps\n\n- Look\n- Fix it"}), Value::Null));
    let text = card(&ui, &ids);
    assert!(text.contains("wants to start on this plan") && text.contains("Two steps") && !text.contains("# Two"), "{text}");
    assert!(text.contains("Approve") && text.contains("Not yet"), "{text}");
}

#[test]
fn a_question_in_another_app_is_shown_but_not_answered_here() {
    let (mut ui, mut ids, mut state, _tx) = start();
    state.runs = Runs::default();
    let s = &mut state.snapshot.all_sessions[0];
    s.status = SessionStatus::Waiting;
    s.pending_questions = vec![hearth_core::QuestionPrompt { question: "Which?".into(), options: vec!["A".into()], is_multi_select: false }];
    state.refresh_question_panel(&mut ui, &mut ids);
    assert!(ids.btn_question_submit.is_some(), "a stopped session is answered with a message");
    state.snapshot.all_sessions[0].live = Some(LiveState { status: LiveStatus::Busy, since: None, name: None, asks: false });
    state.refresh_question_panel(&mut ui, &mut ids);
    assert!(ids.btn_question_submit.is_none() && card(&ui, &ids).contains("Answer it in the app"));
}

#[test]
fn many_questions_scroll_and_a_choice_keeps_the_place() {
    let (mut ui, mut ids, mut state, tx) = start();
    let options: Vec<Value> = (1..=4).map(|n| json!({"label": format!("Choice {n}"), "description": "What it means"})).collect();
    let questions: Vec<Value> = (1..=4).map(|n| json!({"question": format!("Question {n}?"), "options": options})).collect();
    ask(&mut ui, &mut ids, &mut state, &tx, sample_ask("AskUserQuestion", json!({ "questions": questions }), Value::Null));
    let bottom = ui.nodes[ids.composer_wrap].rect;
    assert!(bottom.y + bottom.h <= 860.0 && ui.nodes[ids.insp_messages_list].rect.h > 100.0, "{bottom:?}");
    set_list_scroll(&mut ui, ids.question_scroll.unwrap(), 250.0);
    state.toggle_question_option(&mut ui, &mut ids, 3, 1);
    render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!(get_list_scroll(&ui, ids.question_scroll.unwrap()), 250.0);
}

#[test]
fn the_dots_move_while_it_works_and_rest_while_it_waits() {
    let (mut ui, mut ids, mut state, tx) = start();
    let moved = |state: &RelayUiState, ui: &mut Ui, ids: &Ids| {
        state.live_anim_phase.set(-1.0);
        state.tick_live_dots(ui, ids);
        state.live_anim_phase.get() >= 0.0
    };
    assert!(moved(&state, &mut ui, &ids));
    ask(&mut ui, &mut ids, &mut state, &tx, command("ls", Value::Null));
    assert!(!moved(&state, &mut ui, &ids));
    state.answer_live_ask(&mut ui, &mut ids, &AskReply::Allow);
    assert!(moved(&state, &mut ui, &ids));
}

#[test]
fn a_card_shows_its_whole_text_in_a_wide_window_and_in_the_smallest() {
    let words = "Reads every note in the folder, keeps the order they were written in, and leaves the old file where it was until you delete it yourself. ";
    let options = json!([{"label": "One file", "description": words}, {"label": "A database with one table for the notes and another for the pictures that came with each of them, kept beside the old file", "description": words}, {"label": "Neither", "description": ""}]);
    let rules = json!([{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "cargo test --workspace --release --target-dir D:/tools/downloads/some-long-folder-name:*"}], "behavior": "allow"}]);
    let asks = || {
        [
            ("command", command(&format!("echo \"{}\"", words.repeat(3)), rules.clone())),
            ("plan", sample_ask("ExitPlanMode", json!({ "plan": format!("{words}{words}\n\n- {words}\n- {words}") }), Value::Null)),
            ("question", sample_ask("AskUserQuestion", json!({"questions": [{"question": words.repeat(2), "options": options.clone()}]}), Value::Null)),
        ]
    };
    for (w, h, aside) in [(1420, 860, false), (1420, 860, true), (1020, 640, true)] {
        for (name, request) in asks() {
            let (mut ui, mut ids, mut state, tx) = start();
            state.show_aux_pane = aside;
            state.sync_aux_pane_visibility(&mut ui, &ids);
            ui.size = (w as f32, h as f32);
            ui.layout();
            state.sync_feed_width_if_resized(&mut ui, &mut ids);
            ui.layout();
            ask(&mut ui, &mut ids, &mut state, &tx, request);
            if let Some(dir) = std::env::var_os("HEARTH_ASK_PICTURES") {
                let (_, picture) = render_offscreen(&mut ui, w * 3 / 2, h * 3 / 2, 1.5);
                let file = Path::new(&dir).join(format!("whole-{name}-{w}-{aside}.png"));
                crate::platform_os::write_png(&file, picture.width(), picture.height(), picture.data()).unwrap();
            }
            ui.layout();
            let mut cut = Vec::new();
            cut_texts(&ui, ids.question_panel, &mut cut);
            assert!(cut.is_empty(), "{name} at {w}, Inspector {aside}: {cut:?}");
            let bottom = ui.nodes[ids.composer_wrap].rect.bottom();
            assert!(bottom <= ui.nodes[ids.status_banner].rect.y, "{name} at {w}: the message box stays on screen, {bottom}");
        }
    }
}
