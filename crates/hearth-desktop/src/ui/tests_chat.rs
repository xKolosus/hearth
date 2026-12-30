//! The agent chat view: its conversations, its messages and its box.

use super::chat::ChatClick;
use super::tests_fixtures::*;
use super::*;
use hearth_core::mailbox::{ChatKey, NewMessage};
use hearth_core::HearthDb;
use hyperpane::skia::render_offscreen;

struct Store(PathBuf);

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn say(db: &HearthDb, from: Option<&str>, to: &str, body: &str) -> i64 {
    let msg = NewMessage {
        from_provider: None,
        from_session_id: from.map(str::to_string),
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: body.into(),
        needs_action: Default::default(),
    };
    db.send_agent_message(msg, Utc::now()).unwrap()
}

/// Two sessions in the list and a store of messages; the caller fills it before the view opens.
fn start(name: &str) -> (Store, Ui, Ids, RelayUiState) {
    let dir = std::env::temp_dir().join(format!("hearth_chat_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut snap = sample_snapshot(dir.join("x.png"));
    snap.all_sessions = vec![
        make_session("s1", Provider::Anthropic, "hearth", "Claude Opus", "Fix the borders", "hello", SessionStatus::Idle, 5),
        make_session("s2", Provider::Google, "lore", "Gemini", "Write the notes", "hello", SessionStatus::Idle, 9),
    ];
    let (mut ui, ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.chat.db = Some(HearthDb::open_path(&dir.join("hearth.db")).unwrap());
    (Store(dir), ui, ids, state)
}

fn db(state: &RelayUiState) -> &HearthDb {
    state.chat.db.as_ref().unwrap()
}

fn show(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState) {
    state.switch_view(ui, ids, ViewMode::Chat);
    ui.layout();
    state.sync_feed_width_if_resized(ui, ids);
    ui.layout();
}

fn texts(ui: &Ui, id: Id) -> String {
    let own = ui.nodes[id].text().to_string();
    let inner = ui.nodes[id].children.iter().filter(|c| ui.nodes[**c].visible).map(|c| texts(ui, *c));
    std::iter::once(own).chain(inner).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | ")
}

fn click(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState, what: &ChatClick) {
    let id = ids.chat.clicks.iter().find(|(_, c)| c == what).unwrap_or_else(|| panic!("no {what:?}")).0;
    assert!(state.handle_chat_click(ui, ids, id));
    ui.layout();
}

fn assert_inside(ui: &Ui, id: Id) {
    let r = ui.nodes[id].rect;
    for &c in ui.nodes[id].children.iter().filter(|c| ui.nodes[**c].visible) {
        let cr = ui.nodes[c].rect;
        assert!(cr.x >= r.x - 0.5 && cr.right() <= r.right() + 0.5, "{cr:?} leaves {r:?}: {}", ui.nodes[c].text());
        assert_inside(ui, c);
    }
}

#[test]
fn a_conversation_shows_both_sides_and_who_read_what() {
    let (_store, mut ui, mut ids, mut state) = start("both");
    let first = say(db(&state), Some("s2"), "s1", "Could you **look** at the diff?");
    say(db(&state), Some("s1"), "s2", "Done, it is fine.");
    say(db(&state), Some("lore-cosmin-19"), "s2", "Older name, no session.");
    db(&state).mark_messages_read("s1", &[first], Utc::now()).unwrap();
    show(&mut ui, &mut ids, &mut state);
    let list = texts(&ui, ids.chat.threads);
    assert!(list.contains("lore-cosmin-19") && list.contains("Done, it is fine."), "{list}");

    click(&mut ui, &mut ids, &mut state, &ChatClick::Thread(ChatKey::new("s1", "s2")));
    let log = texts(&ui, ids.chat.log);
    for part in ["Write the notes", "Fix the borders", "Done, it is fine.", "Read ", "Not read yet"] {
        assert!(log.contains(part), "{part} in {log}");
    }
    assert!(!log.contains("Older name") && !log.contains("**"), "{log}");
    assert_eq!(db(&state).unread_message_counts().unwrap().iter().map(|c| c.1).sum::<u32>(), 2, "looking marks nothing read");

    // Each side keeps to its edge.
    let bubbles: Vec<Rect> = ui.nodes[ids.chat.log].children.iter().map(|r| ui.nodes[ui.nodes[*r].children[0]].rect).collect();
    assert_eq!(bubbles.len(), 2);
    assert!((bubbles[0].x - bubbles[1].x).abs() > 20.0, "{bubbles:?}");
    for size in [(1420.0, 860.0), (1020.0, 640.0)] {
        ui.size = size;
        ui.layout();
        state.sync_feed_width_if_resized(&mut ui, &mut ids);
        ui.layout();
        assert_inside(&ui, ids.chat.view);
    }

    click(&mut ui, &mut ids, &mut state, &ChatClick::Session("s2".into()));
    assert_eq!((state.view, state.selected_session_id.as_deref()), (ViewMode::Focus, Some("s2")));
}

#[test]
fn a_line_says_who_wrote_last_and_a_terminals_message_is_not_shown_as_the_persons() {
    let (_store, mut ui, mut ids, mut state) = start("clear");
    let me = hearth_core::mailbox::shell_sender();
    let id = say(db(&state), Some("s2"), "s1", "Can you look?");
    db(&state).mark_messages_read("s1", &[id], Utc::now()).unwrap();
    say(db(&state), Some(&me), "s2", "Go on");
    state.snapshot.all_sessions[0].title = String::new();
    show(&mut ui, &mut ids, &mut state);
    let list = texts(&ui, ids.chat.threads);
    assert!(list.contains("Write the notes") && list.contains("| to | Untitled session in hearth"), "{list}");
    assert!(list.contains(&format!("Terminal ({me})")), "{list}");
    assert!(texts(&ui, ids.chat.log).contains("an agent may have typed these"));

    click(&mut ui, &mut ids, &mut state, &ChatClick::Unread);
    let list = texts(&ui, ids.chat.threads);
    assert!(list.contains("Go on") && !list.contains("Can you look?"), "only the unread: {list}");
    click(&mut ui, &mut ids, &mut state, &ChatClick::Unread);
    assert!(texts(&ui, ids.chat.threads).contains("Can you look?"));

    // The other one starts working while its conversation is open: the hint follows, nothing is drawn again.
    let hint = |ui: &Ui, ids: &Ids| ui.nodes[ids.chat.hint].text().to_string();
    assert!(hint(&ui, &ids).starts_with("It is not working now") && hint(&ui, &ids).ends_with("of your own."), "{}", hint(&ui, &ids));
    let built = state.chat.builds;
    state.snapshot.all_sessions[1].status = SessionStatus::Answering;
    state.refresh_chat(&mut ui, &mut ids);
    assert!(hint(&ui, &ids).starts_with("It is working"), "{}", hint(&ui, &ids));
    assert_eq!(state.chat.builds, built);
    if let Some(dir) = std::env::var_os("HEARTH_JOB_PICTURES") {
        let (_, picture) = render_offscreen(&mut ui, 1420, 860, 1.0);
        crate::platform_os::write_png(&std::path::Path::new(&dir).join("chat.png"), picture.width(), picture.height(), picture.data()).unwrap();
    }
}

#[test]
fn a_message_of_yours_goes_to_the_chosen_session_and_shows() {
    let (_store, mut ui, mut ids, mut state) = start("send");
    say(db(&state), Some("s2"), "s1", "hello");
    show(&mut ui, &mut ids, &mut state);
    click(&mut ui, &mut ids, &mut state, &ChatClick::Send);
    assert_eq!(state.chat.threads.len(), 1, "an empty box sends nothing");

    click(&mut ui, &mut ids, &mut state, &ChatClick::WriteTo("s2".into()));
    ui.set_field_text(ids.chat.field, "  Please stop after this step. ");
    click(&mut ui, &mut ids, &mut state, &ChatClick::Send);
    assert_eq!(state.chat.open, Some(ChatKey::with_person("s2")));
    assert_eq!(ui.field_text(ids.chat.field), "");
    let log = texts(&ui, ids.chat.log);
    assert!(log.contains("You") && log.contains("Please stop after this step."), "{log}");
    let sent = &db(&state).read_inbox("s2", false, false, Utc::now()).unwrap()[0];
    assert_eq!((sent.from_session_id.as_deref(), sent.to_provider), (None, Some(Provider::Google)));
    assert!(sent.from_person, "only the window says so");

    // Too long: refused, said, and the words are kept.
    ui.set_field_text(ids.chat.field, &"x".repeat(9_000));
    click(&mut ui, &mut ids, &mut state, &ChatClick::Send);
    assert!(state.toast.as_deref().is_some_and(|t| t.starts_with("Not sent: ")), "{:?}", state.toast);
    assert_eq!(ui.field_text(ids.chat.field).len(), 9_000);
}

#[test]
fn an_agents_answer_to_you_is_unread_until_you_see_it() {
    let (_store, mut ui, mut ids, mut state) = start("answer");
    let asked = NewMessage {
        from_provider: None,
        from_session_id: None,
        to_provider: None,
        to_session_id: "s1".into(),
        repo: None,
        body: "Is it done?".into(),
        needs_action: Default::default(),
    };
    db(&state).send_person_message(asked, Utc::now()).unwrap();
    show(&mut ui, &mut ids, &mut state);
    let waiting = |state: &RelayUiState| db(state).read_inbox("", false, false, Utc::now()).unwrap().len();
    // The window is behind another one: nobody saw it.
    state.chat.behind = true;
    say(db(&state), Some("s1"), "person", "Yes, all of it.");
    state.refresh_chat(&mut ui, &mut ids);
    assert!(texts(&ui, ids.chat.log).contains("Yes, all of it.") && waiting(&state) == 1);
    state.chat.behind = false;
    state.refresh_chat(&mut ui, &mut ids);
    assert_eq!(waiting(&state), 0);
    let log = texts(&ui, ids.chat.log);
    assert!(log.contains("Is it done?") && log.contains("Not read yet"), "both sides in one conversation: {log}");
    assert!(!log.contains("| Read "), "an answer you look at needs no note: {log}");
    assert_eq!(state.chat.threads.iter().map(|t| t.unread).sum::<u32>(), 1, "yours to the agent");
    let built = state.chat.builds;
    state.refresh_chat(&mut ui, &mut ids);
    assert_eq!(state.chat.builds, built, "seen once");

    // While another view shows, it waits.
    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    say(db(&state), Some("s1"), "person", "One more thing.");
    state.refresh_chat(&mut ui, &mut ids);
    assert_eq!(waiting(&state), 1);
}

#[test]
fn a_message_to_a_closed_session_says_what_it_waits_for() {
    let (store, mut ui, mut ids, mut state) = start("closed");
    std::fs::create_dir_all(store.0.join("claude").join("sessions")).unwrap();
    state.tasks_paths = Some(hearth_core::HearthPaths {
        agy_brain_dir: store.0.join("agy").join("brain"),
        claude_projects_dir: store.0.join("claude").join("projects"),
        hearth_state_dir: store.0.join("state"),
        code_roots: vec![],
    });
    say(db(&state), Some("s2"), "s1", "Could you look?");
    show(&mut ui, &mut ids, &mut state);
    let log = texts(&ui, ids.chat.log);
    assert!(log.contains("Closed, reads it when opened again") && !log.contains("Not read yet"), "{log}");
    click(&mut ui, &mut ids, &mut state, &ChatClick::WriteTo("s1".into()));
    let hint = ui.nodes[ids.chat.hint].text().to_string();
    assert!(hint.starts_with("It is closed and gets your message when it is opened again."), "{hint}");
    assert_inside(&ui, ids.chat.view);
}

#[test]
fn the_view_is_drawn_again_only_when_something_changed() {
    let (_store, mut ui, mut ids, mut state) = start("quiet");
    show(&mut ui, &mut ids, &mut state);
    assert!(texts(&ui, ids.chat.log).contains("No messages yet"));
    assert!(!ui.nodes[ids.chat.dock].visible, "there is nobody to write to");
    let id = say(db(&state), Some("s2"), "s1", "hello");
    state.refresh_chat(&mut ui, &mut ids);
    assert!(texts(&ui, ids.chat.log).contains("hello") && ui.nodes[ids.chat.dock].visible);
    let built = state.chat.builds;
    for _ in 0..5 {
        state.refresh_chat(&mut ui, &mut ids);
    }
    assert_eq!(state.chat.builds, built);
    db(&state).mark_messages_read("s1", &[id], Utc::now()).unwrap();
    state.refresh_chat(&mut ui, &mut ids);
    assert_eq!(state.chat.builds, built + 1);
}

#[test]
fn long_conversations_open_at_their_end_and_grow_a_page_at_a_time() {
    let (_store, mut ui, mut ids, mut state) = start("long");
    let long = "A sentence that goes on for a while, as agents do. ".repeat(60);
    for i in 0..45 {
        let to = format!("name-{i}");
        say(db(&state), Some("s1"), &to, "one of many");
    }
    for i in 0..90 {
        let id = say(db(&state), Some("s2"), "s1", &format!("number {i}. {long}"));
        db(&state).mark_messages_read("s1", &[id], Utc::now()).unwrap();
    }
    // The first picture of a run also loads the fonts; that is not the chat's time.
    ui.layout();
    render_offscreen(&mut ui, 1420, 860, 1.0);
    let t = Instant::now();
    render_offscreen(&mut ui, 1420, 860, 1.0);
    println!("another view painted: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let t = Instant::now();
    let mut steps = Vec::new();
    let mut step = |name: &str| steps.push(format!("{name} {:.0}", t.elapsed().as_secs_f64() * 1000.0));
    state.switch_view(&mut ui, &mut ids, ViewMode::Chat);
    step("drawn");
    ui.layout();
    step("laid out");
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    step("drawn at its width");
    ui.layout();
    step("laid out");
    render_offscreen(&mut ui, 1420, 860, 1.0);
    step("painted");
    println!("agent chat, ms so far: {}", steps.join(", "));
    let opened = t.elapsed().as_secs_f64() * 1000.0;
    println!("agent chat, 46 conversations and 40 long messages: {opened:.1} ms");
    let budget = if std::env::var_os("CI").is_some() { 4500.0 } else { 1500.0 };
    assert!(opened < budget, "{opened}");

    let log = ids.chat.log;
    let said = texts(&ui, log);
    assert!(said.contains("Show earlier messages (50)") && said.contains("number 89.") && !said.contains("number 49."), "40 of 90");
    assert!(is_list_near_bottom(&ui, log) && get_list_scroll(&ui, log) > 0.0);
    let bar = ui.nodes[log].rect.right() - 10.0;
    for list in [log, ids.chat.threads] {
        let bar = if list == log { bar } else { ui.nodes[list].rect.right() - 10.0 };
        for &row in &ui.nodes[list].children {
            assert!(ui.nodes[row].rect.right() <= bar, "a row under the scroll bar");
        }
    }

    // A long message is short until asked for.
    let whole = ids.chat.clicks.iter().find_map(|(_, c)| matches!(c, ChatClick::Whole(_)).then(|| c.clone())).unwrap();
    let before = texts(&ui, log).len();
    click(&mut ui, &mut ids, &mut state, &whole);
    assert!(texts(&ui, log).len() > before + 1000);

    // The message at the top of the view stays there when earlier ones come above it.
    set_list_scroll(&mut ui, log, 0.0);
    ui.layout();
    let at = |ui: &Ui| ui.nodes[log].children.iter().find(|r| texts(ui, **r).contains("number 50.")).map(|r| ui.nodes[*r].rect.y).unwrap();
    let y = at(&ui);
    click(&mut ui, &mut ids, &mut state, &ChatClick::Earlier);
    assert!((at(&ui) - y).abs() < 60.0, "{} then {}", y, at(&ui));
    assert!(texts(&ui, log).contains("Show earlier messages (10)"));
    click(&mut ui, &mut ids, &mut state, &ChatClick::Earlier);
    assert!(!texts(&ui, log).contains("Show earlier"));
}

#[test]
fn very_long_session_titles_use_ellipsis_and_stay_inside_their_rows() {
    fn title_labels(ui: &Ui, id: Id, target: &str, out: &mut Vec<bool>) {
        if !ui.nodes[id].visible {
            return;
        }
        if let Kind::Text(label) = &ui.nodes[id].kind {
            if ui.nodes[id].text() == target {
                out.push(matches!(label.ellipsis, Ellipsis::End));
            }
        }
        for &c in &ui.nodes[id].children {
            title_labels(ui, c, target, out);
        }
    }

    let (_store, mut ui, mut ids, mut state) = start("long_titles");
    let long_custom = format!("Custom{}", " title".repeat(30));
    let long_title = format!("Plain{}", " title".repeat(30));
    assert!(long_custom.chars().count() > 160 && long_title.chars().count() > 160);
    state.snapshot.all_sessions[0].custom_title = Some(long_custom.clone());
    state.snapshot.all_sessions[1].title = long_title;
    let expected_title = state.snapshot.all_sessions[1].display_title();
    say(db(&state), Some("s2"), "s1", "First message.");
    say(db(&state), Some("s1"), "s2", "Reply with unread badge.");
    show(&mut ui, &mut ids, &mut state);

    for size in [(1420.0, 860.0), (1020.0, 640.0)] {
        ui.size = size;
        ui.layout();
        state.sync_feed_width_if_resized(&mut ui, &mut ids);
        ui.layout();
        assert_inside(&ui, ids.chat.view);
        for target in [long_custom.as_str(), expected_title.as_str()] {
            let mut found = Vec::new();
            title_labels(&ui, ids.chat.view, target, &mut found);
            assert_eq!(found.len(), 4, "{size:?}: expected 4 labels for {target}");
            assert!(found.iter().all(|&ok| ok), "{size:?}: missing Ellipsis::End for {target}: {found:?}");
        }
    }
}
