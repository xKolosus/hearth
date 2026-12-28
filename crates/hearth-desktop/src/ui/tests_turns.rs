//! The card under an answer that changed files, and the list's lines: what they say, and that they stay in place.

use super::tests_fixtures::*;
use super::*;
use crate::turn_log::{Turn, TurnTrees};
use hearth_core::git::{git, plan_landing, FileChange};
use hearth_core::RunControl;
use hyperpane::skia::render_offscreen;

fn texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
    if !ui.nodes[id].text().is_empty() {
        out.push(ui.nodes[id].text().to_string());
    }
    ui.nodes[id].children.iter().for_each(|&k| texts(ui, k, out));
}

fn said(ui: &Ui, id: Id) -> String {
    let mut out = Vec::new();
    texts(ui, id, &mut out);
    out.join(" | ")
}

/// To look at it: set HEARTH_ASK_PICTURES to a folder.
fn picture(ui: &mut Ui, name: &str) {
    if let Some(dir) = std::env::var_os("HEARTH_ASK_PICTURES") {
        let (_, picture) = render_offscreen(ui, 2840, 1720, 2.0);
        crate::platform_os::write_png(&Path::new(&dir).join(name), picture.width(), picture.height(), picture.data()).unwrap();
    }
    render_offscreen(ui, 1420, 860, 1.0);
}

#[test]
fn the_newest_change_has_a_card_older_ones_a_line_and_a_clash_says_that_main_is_untouched() {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_turns.png"));
    snap.all_sessions = vec![make_session("s1", Provider::Anthropic, "tide", "Claude Opus", "Fix the search order", "Sorted.", SessionStatus::Idle, 5)];
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.selected_session_id = Some("s1".into());
    let trees = || TurnTrees { store: "s".into(), before: "a".into(), after: "b".into() };
    let turn = |names: &[&str]| {
        let files = names.iter().map(|n| FileChange { path: n.into(), added: Some(41), removed: Some(12) }).collect();
        Turn::new("s1".into(), "D:/x".into(), trees(), files, false, Some("main".into()))
    };
    state.turns.keep(turn(&["src/old.rs"])).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    state.turns.keep(turn(&["src/search/order.rs", "src/search/mod.rs", "tests/a/very/long/folder/that/goes/on/and/on/and/on/and/on/for/ever/and/ever/and/ever/until/it/does/not/fit/search_order.rs"])).unwrap();
    state.refresh_inspector(&mut ui, &mut ids);
    let shown = said(&ui, ids.insp_messages_list);
    assert!(shown.contains("1 file changed | +41 | \u{2212}12 | 3 files changed | +123 | \u{2212}36 | See changes | Bring into main | src/search/ | order.rs"), "{shown}");
    assert_eq!(shown.matches("Bring into main").count(), 1);
    picture(&mut ui, "turn-card.png");

    // A real clash, between a project and its worktree.
    let tmp = std::env::temp_dir().join(format!("hearth-turn-card-{}", std::process::id()));
    let (main, work) = (tmp.join("tide"), tmp.join("work"));
    std::fs::create_dir_all(&main).unwrap();
    let g = |at: &Path, args: &[&str]| git(at, args).unwrap();
    g(&main, &["init", "-q", "-b", "main"]);
    let commit = |at: &Path, text: &str| {
        std::fs::write(at.join("order.rs"), text).unwrap();
        g(at, &["add", "."]);
        g(at, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x"]);
    };
    commit(&main, "one\n");
    g(&main, &["worktree", "add", "-q", "-b", "hearth/x", work.to_str().unwrap()]);
    commit(&work, "two\n");
    let mut show = |plan| {
        state.bringing = Some(("s1".into(), LandState::Planned(plan)));
        state.refresh_inspector(&mut ui, &mut ids);
        said(&ui, ids.insp_messages_list)
    };
    let store = tmp.join("store");
    let ready = show(plan_landing(&work, &store).unwrap());
    assert!(ready.contains("Bring \u{201c}Fix the search order\u{201d} into main?"), "{ready}");
    assert!(ready.contains("1 file, +1 \u{2212}1, in 1 commit | main has nothing newer | Your own unsaved work in main is not touched | Bring into main | See changes | Not now"), "{ready}");
    commit(&main, "three\n");
    let clash = show(plan_landing(&work, &store).unwrap());
    assert!(clash.contains("Not brought in: one file clashes | order.rs was changed here and in main, in the same place | main is exactly as it was | Let the agent solve it"), "{clash}");
    picture(&mut ui, "turn-clash.png");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn lines_say_what_each_session_does_and_stay_where_they_are() {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_list.png"));
    let make = |id: &str, title: &str, status, mins| make_session(id, Provider::Anthropic, "tide", "Claude Opus", title, "hello", status, mins);
    snap.all_sessions = vec![
        make("a", "Works elsewhere", SessionStatus::Answering, 0),
        make("b", "Asks", SessionStatus::Waiting, 1),
        make("c", "Quiet", SessionStatus::Idle, 20),
        make("d", "Quiet too", SessionStatus::Idle, 30),
    ];
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.order_sessions();
    let order = |state: &RelayUiState| state.snapshot.all_sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join("");
    let was = order(&state);
    // It ends, and another asks no more: nothing moves.
    for id in ["a", "b"] {
        state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap().status = SessionStatus::Idle;
        state.order_sessions();
        assert_eq!(order(&state), was);
    }
    // A turn begins in the last one while the pointer is on the list: it moves once the pointer has left.
    state.hold_list(&mut ui, &mut ids);
    ui.hovered = Some(ids.sidebar_threads_list);
    state.hold_list(&mut ui, &mut ids);
    state.goes_on("d");
    state.snapshot.all_sessions.iter_mut().find(|s| s.id == "d").unwrap().status = SessionStatus::Answering;
    state.order_sessions();
    assert_eq!(order(&state), was, "the pointer is on the list");
    ui.hovered = None;
    state.hold_list(&mut ui, &mut ids);
    assert!(order(&state).starts_with('d'), "{}", order(&state));

    let run = ActiveRun::new(Provider::Anthropic, "tide".into(), Some("c".into()), RunControl::answering());
    let (_tx, rx) = mpsc::channel();
    state.runs.start(run, rx);
    state.finished_unseen.insert("a".into(), false);
    state.failed_unseen.insert("b".into());
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    let list = said(&ui, ids.sidebar_threads_list);
    for word in ["Answer", "Failed", "0s"] {
        assert!(list.split(" | ").any(|t| t == word), "{word} in {list}");
    }
    picture(&mut ui, "list-a.png");
}
