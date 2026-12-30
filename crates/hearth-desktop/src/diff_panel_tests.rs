use super::*;
use crate::diff_jobs::{Loaded, Problem};
use crate::patch_lines::WrappedCodeLine;
use crate::theme::{code_font, theme_for, DARK};
use hearth_core::git::{Commit, SessionChanges};
use std::time::{Duration, Instant};

/// git as the tests see it: one session with two files and two turns.
fn fake_git(job: Job) -> Answer {
    match job {
        Job::Changes { checkout, .. } if checkout.ends_with("plain-folder") => Answer::Changes(Err(Problem::NotARepo)),
        Job::Changes { .. } => Answer::Changes(Ok(Loaded {
            base: "main".into(),
            changes: SessionChanges {
                fork_point: "f0".into(),
                files: vec![
                    FileChange { path: "src/a.rs".into(), added: Some(1), removed: Some(1) },
                    FileChange { path: "logo.png".into(), added: None, removed: None },
                ],
                commits: vec![
                    Commit { sha: "c2".into(), subject: "turn 2".into() },
                    Commit { sha: "c1".into(), subject: "turn 1".into() },
                ],
            },
            narrowed: false,
        })),
        Job::CommitFiles { .. } | Job::TurnFiles { .. } => Answer::CommitFiles(Ok(vec![FileChange {
            path: "src/a.rs".into(),
            added: Some(1),
            removed: Some(0),
        }])),
        Job::Patch { file, .. } => {
            Answer::Patch(Ok(format!("diff --git a/{0} b/{0}\n@@ -1 +1 @@\n-old\n+new", file.display())))
        }
    }
}

fn panel() -> (Ui, DiffPanel) {
    let ui = Ui::new(theme_for(&DARK));
    (ui, DiffPanel::with_runner(DARK, fake_git))
}

fn target(folder: &str) -> DiffTarget {
    DiffTarget { session_id: "s-1".into(), checkout: PathBuf::from(folder), begun: None }
}

/// Polls until git has answered everything asked.
fn settle(ui: &mut Ui, panel: &mut DiffPanel) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while panel.is_waiting() && Instant::now() < deadline {
        if !panel.poll(ui) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(!panel.is_waiting(), "git answered");
}

fn widgets(panel: &DiffPanel) -> &Widgets {
    panel.widgets.as_ref().expect("built on first open")
}

#[test]
fn opening_shows_the_files_and_the_first_patch() {
    let (mut ui, mut panel) = panel();
    assert!(panel.widgets.is_none(), "nothing is built before it opens");
    panel.open(&mut ui, target("D:/code/demo"));
    let root = widgets(&panel).root;
    assert!(panel.is_open() && ui.is_open(root));
    assert!(ui.nodes[widgets(&panel).notice].visible, "says it is reading");

    settle(&mut ui, &mut panel);
    let w = widgets(&panel);
    assert!(!ui.nodes[w.notice].visible && ui.nodes[w.body].visible);
    assert_eq!(panel.files.borrow().len(), 2);
    let kinds: Vec<LineKind> = panel.lines.borrow().iter().map(|l| l.kind).collect();
    assert_eq!(kinds, [LineKind::FileHeader, LineKind::Hunk, LineKind::Removed, LineKind::Added]);
    assert_eq!(*panel.active_lang.borrow(), SyntaxLang::Rust);
    assert_eq!(panel.pickers.selected_label(w.filter.unwrap()), Some("All changes"));
    assert_eq!(w.filter_labels, ["All changes", "turn 2", "turn 1"]);
    assert_eq!(ui.nodes[w.subtitle].text(), "D:/code/demo \u{b7} against main");
    assert!(!ui.nodes[w.cut_bar].visible);
}

#[test]
fn choosing_a_file_and_a_commit_follows_the_view() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    let (file_list, filter) = (widgets(&panel).file_list, widgets(&panel).filter.unwrap());

    ui.select_row(file_list, Some(1));
    assert!(panel.handle(&mut ui, UiEvent::Changed(file_list)));
    assert_eq!(panel.view.file(), Some(1));
    assert!(panel.is_waiting(), "asks for logo.png's patch");
    settle(&mut ui, &mut panel);
    assert!(panel.lines.borrow()[0].text.contains("logo.png"));
    assert_eq!(*panel.active_lang.borrow(), SyntaxLang::Fallback);

    // Open the turn filter (the shared picker) and click its third row.
    assert!(panel.handle(&mut ui, UiEvent::Clicked(filter)));
    let third = panel.pickers.open_rows()[2];
    assert!(panel.handle(&mut ui, UiEvent::Clicked(third)));
    assert!(panel.pickers.open_trigger().is_none(), "picking closes the list");
    assert_eq!(panel.view.filter(), 2);
    settle(&mut ui, &mut panel);
    assert_eq!(panel.files.borrow().len(), 1, "turn 1 changed one file");
    assert_eq!(panel.view.file(), Some(0));
    assert_eq!(*panel.active_lang.borrow(), SyntaxLang::Rust);
}

#[test]
fn esc_or_close_closes_it() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    let root = widgets(&panel).root;
    // Esc: Hyperpane closes the overlay and says so.
    ui.close(root);
    assert!(panel.handle(&mut ui, UiEvent::Closed(root)));
    assert!(!panel.is_open() && !panel.is_waiting());
    assert!(!panel.poll(&mut ui), "an answer on its way goes nowhere");

    panel.open(&mut ui, target("D:/code/demo"));
    let close = widgets(&panel).close;
    assert!(panel.handle(&mut ui, UiEvent::Clicked(close)));
    assert!(!panel.is_open() && !ui.is_open(root));
    assert!(panel.files.borrow().is_empty() && panel.lines.borrow().is_empty());
    assert_eq!(*panel.selected_line.borrow(), None);
}

#[test]
fn it_stands_in_the_tab_goes_large_and_comes_back_without_reading_again() {
    let (mut ui, mut panel) = panel();
    ui.size = (1420.0, 860.0);
    let root = ui.root;
    let slot = ui.column(root, Style::new().size(420.0, 700.0));
    panel.open_beside(&mut ui, target("D:/code/demo"), slot);
    settle(&mut ui, &mut panel);
    ui.layout();
    let (dialog, list, patch, large) = {
        let w = widgets(&panel);
        (w.root, w.file_list, w.patch_list, w.large)
    };
    let inside = |ui: &Ui, id: Id| ui.nodes[id].rect.x >= ui.nodes[slot].rect.x && ui.nodes[id].rect.right() <= ui.nodes[slot].rect.right();
    assert!(!ui.is_open(dialog) && !panel.is_large() && panel.beside_session() == Some("s-1"));
    assert!(inside(&ui, list) && inside(&ui, patch) && ui.nodes[patch].rect.y > ui.nodes[list].rect.y, "the files stand above");
    assert_eq!(ui.nodes[list].rect.h, 2.0 * FILE_ROW_H, "as tall as its files");
    assert!(ui.nodes[patch].rect.h > 200.0);

    assert!(panel.handle(&mut ui, UiEvent::Clicked(large)));
    ui.layout();
    assert!(ui.is_open(dialog) && panel.is_large() && !panel.is_waiting());
    assert!(ui.nodes[patch].rect.x > ui.nodes[list].rect.x && ui.nodes[list].rect.h > 200.0, "side by side");
    assert_eq!(panel.files.borrow().len(), 2);

    // Esc, and it is back in the tab with what it showed.
    ui.close(dialog);
    assert!(panel.handle(&mut ui, UiEvent::Closed(dialog)));
    assert!(!panel.is_large() && panel.is_open() && !panel.is_waiting());
    assert_eq!((panel.files.borrow().len(), panel.beside_session()), (2, Some("s-1")));

    // A comment sent from the tab leaves the changes where they are.
    let send = widgets(&panel).send_review;
    assert!(panel.handle(&mut ui, UiEvent::Clicked(send)));
    assert!(panel.is_open() && matches!(panel.take_action(), Some(DiffAction::SendReview { .. })));
    panel.leave_tab(&mut ui);
    assert!(!panel.is_open() && panel.files.borrow().is_empty());
}

/// Answers after the moment in which a person changes the view.
fn slow_git(job: Job) -> Answer {
    std::thread::sleep(Duration::from_millis(60));
    fake_git(job)
}

#[test]
fn all_files_is_asked_of_the_window_and_no_git_runs_while_they_are_shown() {
    let mut ui = Ui::new(theme_for(&DARK));
    let mut panel = DiffPanel::with_runner(DARK, slow_git);
    let root = ui.root;
    let slot = ui.column(root, Style::new().size(360.0, 560.0));
    panel.open_beside(&mut ui, target("D:/code/demo"), slot);
    settle(&mut ui, &mut panel);
    let all_files = panel.all_files().unwrap();
    assert!(ui.nodes[all_files].visible && ui.name(all_files).is_some());
    assert!(panel.handle(&mut ui, UiEvent::Clicked(all_files)));
    assert_eq!(panel.take_action(), Some(DiffAction::ShowFiles));

    // Files come in its place in the middle of a reading: what would follow from the answer is not asked.
    panel.read_again(&mut ui);
    assert!(panel.is_waiting());
    panel.rest();
    assert!(!panel.is_waiting());
    panel.run_ended(&mut ui, Some("s-1"));
    std::thread::sleep(Duration::from_millis(120));
    assert!(!panel.poll(&mut ui) && !panel.is_waiting(), "no git behind the files");
    assert_eq!((panel.beside_session(), panel.files.borrow().len()), (Some("s-1"), 2), "what it showed is kept");

    panel.wake();
    assert!(panel.may_read_again(&ui), "and it is read at once when it is seen again");
    panel.read_again(&mut ui);
    settle(&mut ui, &mut panel);
    assert_eq!((panel.files.borrow().len(), panel.lines.borrow().len()), (2, 4));
}

#[test]
fn the_header_fits_in_the_narrowest_tab_with_both_buttons() {
    let (mut ui, mut panel) = panel();
    ui.size = (1020.0, 640.0);
    let root = ui.root;
    let slot = ui.column(root, Style::new().size(360.0, 560.0));
    panel.open_beside(&mut ui, target("D:/code/demo"), slot);
    settle(&mut ui, &mut panel);
    ui.layout();
    let (outer, w) = (ui.nodes[slot].rect, widgets(&panel));
    assert!(ui.nodes[w.filter.unwrap()].rect.w > 150.0, "the choice of turns keeps its room");
    for id in [w.subtitle, w.all_files, w.large, w.filter.unwrap(), w.wrap] {
        let r = ui.nodes[id].rect;
        assert!(r.w > 30.0 && r.x >= outer.x && r.right() <= outer.right(), "{:?}: {r:?} in {outer:?}", ui.nodes[id].text());
    }
    // At 1020 wide with the sidebar open the changes are large, and lead to all files as well.
    panel.open(&mut ui, target("D:/code/demo"));
    ui.layout();
    assert!(panel.is_large() && ui.nodes[widgets(&panel).all_files].rect.right() <= 1020.0);
}

/// A session of three days: its last day at first, a file and a turn more when all of it is asked for.
fn git_of_days(job: Job) -> Answer {
    let last_day = matches!(job, Job::Changes { full_session: false, .. });
    let mut answer = fake_git(job);
    if let Answer::Changes(Ok(loaded)) = &mut answer {
        if last_day {
            (loaded.base, loaded.narrowed) = ("the last 24 hours".into(), true);
            loaded.changes.commits.pop();
        } else {
            loaded.changes.files.insert(0, FileChange { path: "docs/older.md".into(), added: Some(9), removed: Some(0) });
        }
    }
    answer
}

/// Those changes in the narrowest tab.
fn days_tab() -> (Ui, Id, DiffPanel) {
    let mut ui = Ui::new(theme_for(&DARK));
    ui.size = (1020.0, 640.0);
    let root = ui.root;
    let slot = ui.column(root, Style::new().size(360.0, 560.0));
    let mut panel = DiffPanel::with_runner(DARK, git_of_days);
    panel.open_beside(&mut ui, target("D:/code/demo"), slot);
    settle(&mut ui, &mut panel);
    ui.layout();
    (ui, slot, panel)
}

#[test]
fn the_full_session_is_one_press_away_and_keeps_the_chosen_file() {
    let (mut ui, slot, mut panel) = days_tab();
    let (full, list, subtitle) = {
        let w = widgets(&panel);
        (w.full_session, w.file_list, w.subtitle)
    };
    assert!(ui.nodes[full].visible);
    assert_eq!(ui.name(full), Some("Show all changes since this session started"));
    assert_eq!((panel.changed(), ui.nodes[subtitle].text()), (Some(2), "Changes in the last 24 hours"));
    ui.select_row(list, Some(1));
    assert!(panel.handle(&mut ui, UiEvent::Changed(list)));
    settle(&mut ui, &mut panel);

    assert!(panel.handle(&mut ui, UiEvent::Clicked(full)));
    assert!(panel.is_waiting() && !ui.nodes[full].visible);
    assert_eq!((ui.nodes[subtitle].text(), panel.lines.borrow().len()), ("Reading the full session\u{2026}", 4));
    settle(&mut ui, &mut panel);
    assert_eq!((panel.changed(), ui.nodes[subtitle].text()), (Some(3), "Compared with main"));
    assert_eq!(panel.chosen_path(), Some("logo.png".into()));
    assert_eq!(ui.virtual_selected(list), Some(2));

    // Reading again does not go back to the last day; another session starts with it.
    panel.read_again(&mut ui);
    settle(&mut ui, &mut panel);
    assert!(panel.changed() == Some(3) && !ui.nodes[full].visible);
    panel.open_beside(&mut ui, DiffTarget { session_id: "s-2".into(), ..target("D:/code/demo") }, slot);
    settle(&mut ui, &mut panel);
    assert!(panel.changed() == Some(2) && ui.nodes[full].visible);
}

#[test]
fn the_full_session_button_fits_in_the_narrowest_tab_at_every_zoom() {
    let (mut ui, slot, mut panel) = days_tab();
    let mut pass = crate::zoom::ZoomPass::default();
    for zoom in [0.8, 1.0, 1.5] {
        crate::theme::set_zoom(zoom);
        crate::zoom::apply_text_scale(&mut ui, 1.0);
        pass.sync(&mut ui);
        frame(&mut ui, &mut panel);
        let (outer, w) = (ui.nodes[slot].rect, widgets(&panel));
        let [filter, full, wrap] = [w.filter.unwrap(), w.full_session, w.wrap].map(|id| ui.nodes[id].rect);
        assert!(filter.w > 150.0 * zoom, "the choice of turns keeps its room at {zoom}: {filter:?}");
        assert!(full.w > 60.0 * zoom && wrap.w > 30.0 * zoom, "at {zoom}: {full:?} {wrap:?}");
        assert!(filter.x >= outer.x && filter.right() <= full.x && full.right() <= wrap.x && wrap.right() <= outer.right(), "at {zoom}");
    }
    crate::theme::set_zoom(1.0);
    crate::zoom::apply_text_scale(&mut ui, 1.0);
}

/// The changes showed keys and passwords that Files and the phone hide.
#[test]
fn the_changes_of_a_file_that_may_hold_secrets_are_not_shown() {
    let top = std::env::temp_dir().join(format!("hearth-diff-hidden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(&top).unwrap();
    let g = |args: &[&str]| hearth_core::git::git(&top, args).unwrap();
    g(&["init", "-q", "-b", "main"]);
    std::fs::write(top.join(".env"), "TOKEN=made-up-one\n").unwrap();
    g(&["add", "."]);
    g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
    std::fs::write(top.join(".env"), "TOKEN=made-up-two\n").unwrap();

    let mut ui = Ui::new(theme_for(&DARK));
    let mut panel = DiffPanel::with_runner(DARK, run);
    panel.open(&mut ui, DiffTarget { session_id: "s".into(), checkout: top.clone(), begun: None });
    settle(&mut ui, &mut panel);
    let _ = std::fs::remove_dir_all(&top);
    assert_eq!(panel.files.borrow().len(), 1, "it is named, with its counts");
    let w = widgets(&panel);
    assert!(panel.lines.borrow().is_empty());
    assert!(ui.nodes[w.patch_notice].visible);
    assert_eq!(ui.nodes[w.patch_notice].text(), "Hidden because this file may hold secrets.");
    let send = w.send_review;
    assert!(panel.handle(&mut ui, UiEvent::Clicked(send)));
    let Some(DiffAction::SendReview { prompt }) = panel.take_action() else { panic!("a comment is sent") };
    assert!(!prompt.contains("made-up"), "{prompt}");
}

#[test]
fn a_folder_outside_git_is_said_plainly() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/notes/plain-folder"));
    settle(&mut ui, &mut panel);
    let w = widgets(&panel);
    assert!(ui.nodes[w.notice].visible && !ui.nodes[w.body].visible);
    assert!(ui.nodes[w.notice].text().contains("is not a git repository"));
}

#[test]
fn a_run_ending_reads_the_shown_session_again() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    panel.run_ended(&mut ui, Some("s-other"));
    assert!(!panel.is_waiting());
    panel.run_ended(&mut ui, Some("s-1"));
    assert!(panel.is_waiting());
    settle(&mut ui, &mut panel);
    assert_eq!(panel.files.borrow().len(), 2);
}

#[test]
fn other_events_are_not_the_panels() {
    let (mut ui, mut panel) = panel();
    let root = ui.root;
    assert!(!panel.handle(&mut ui, UiEvent::Clicked(root)), "nothing built yet");
    panel.open(&mut ui, target("D:/code/demo"));
    assert!(!panel.handle(&mut ui, UiEvent::Clicked(root)));
}

#[test]
fn lines_take_the_themes_colours() {
    assert_eq!(line_colors(LineKind::Added, &DARK), (DARK.green, Some(DARK.green_bg)));
    assert_eq!(line_colors(LineKind::Removed, &DARK), (DARK.red, Some(DARK.red_bg)));
    assert_eq!(line_colors(LineKind::Context, &DARK).1, None);
}

#[test]
fn sending_review_with_selected_line_and_comment_queues_action_and_closes() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    let (patch_list, review_field, send_review, review_hint) = {
        let w = widgets(&panel);
        (w.patch_list, w.review_field, w.send_review, w.review_hint)
    };

    ui.select_row(patch_list, Some(3));
    assert!(panel.handle(&mut ui, UiEvent::Changed(patch_list)));
    assert_eq!(*panel.selected_line.borrow(), Some(3));
    assert!(ui.nodes[review_hint].text().contains("Line 4 selected"));

    ui.set_field_text(review_field, "Handle empty input here.");
    assert!(panel.handle(&mut ui, UiEvent::Clicked(send_review)));
    assert!(!panel.is_open(), "closes so user can watch agent respond");
    assert_eq!(ui.field_text(review_field), "");

    let Some(DiffAction::SendReview { prompt }) = panel.take_action() else {
        panic!("expected SendReview action");
    };
    assert!(prompt.contains("src/a.rs"));
    assert!(prompt.contains("Handle empty input here."));
    assert!(prompt.contains("Selected line (4): `+new`"));
    assert!(prompt.contains("```diff"));
    assert_eq!(panel.take_action(), None, "action is drained");
}

#[test]
fn empty_review_comment_uses_default_prompt_with_hunk_context() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    let send_review = widgets(&panel).send_review;

    assert!(panel.handle(&mut ui, UiEvent::Clicked(send_review)));
    let Some(DiffAction::SendReview { prompt }) = panel.take_action() else {
        panic!("expected SendReview action");
    };
    assert!(prompt.starts_with("Please review and refine the changes in `src/a.rs`."));
    assert!(prompt.contains("@@ -1 +1 @@"));
}

#[test]
fn copy_path_queues_the_whole_path() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    let copy_path = widgets(&panel).copy_path;

    assert!(panel.handle(&mut ui, UiEvent::Clicked(copy_path)));
    assert_eq!(panel.take_action(), Some(DiffAction::CopyPath(PathBuf::from("D:/code/demo").join("src/a.rs"))));
}

/// One press on "Revert File" threw the changes away.
#[test]
fn a_revert_asks_first_and_can_be_undone_even_after_the_panel_was_closed() {
    let top = std::env::temp_dir().join(format!("hearth-revert-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(&top).unwrap();
    let g = |args: &[&str]| hearth_core::git::git(&top, args).unwrap();
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "core.autocrlf", "false"]);
    std::fs::write(top.join("a.rs"), "one\n").unwrap();
    g(&["add", "."]);
    g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
    std::fs::write(top.join("a.rs"), "one\ntwo\n").unwrap();
    let on_disk = || std::fs::read_to_string(top.join("a.rs")).unwrap();

    let mut ui = Ui::new(theme_for(&DARK));
    let mut panel = DiffPanel::with_runner(DARK, run);
    let open = |ui: &mut Ui, panel: &mut DiffPanel| {
        panel.open(ui, DiffTarget { session_id: "s".into(), checkout: top.clone(), begun: None });
        settle(ui, panel);
    };
    open(&mut ui, &mut panel);
    let (revert, act, keep, bar, text) = {
        let w = widgets(&panel);
        (w.revert_file, w.revert_act, w.revert_close, w.revert_bar, w.revert_text)
    };
    let press = |ui: &mut Ui, panel: &mut DiffPanel, id| {
        assert!(panel.handle(ui, UiEvent::Clicked(id)));
        settle(ui, panel);
    };
    press(&mut ui, &mut panel, revert);
    assert_eq!(on_disk(), "one\ntwo\n", "it only asks");
    assert!(ui.nodes[bar].visible && ui.nodes[text].text().contains("1 added and 0 removed lines"));
    press(&mut ui, &mut panel, keep);
    assert!(!ui.nodes[bar].visible);

    press(&mut ui, &mut panel, revert);
    press(&mut ui, &mut panel, act);
    assert_eq!(on_disk(), "one\n");
    assert!(panel.files.borrow().is_empty(), "the list is read again");
    panel.close(&mut ui);
    open(&mut ui, &mut panel);
    assert!(ui.nodes[bar].visible, "the undo is still there");
    press(&mut ui, &mut panel, act);
    assert_eq!(on_disk(), "one\ntwo\n");
    assert_eq!(panel.files.borrow().len(), 1);
    let _ = std::fs::remove_dir_all(&top);
}

#[test]
fn the_file_lists_edge_resizes_it_and_the_width_is_kept_for_next_time() {
    let (mut ui, mut panel) = panel();
    ui.size = (1420.0, 860.0);
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    ui.layout();
    let (edge, list) = panel.widgets.as_ref().map(|w| (w.files_edge, w.file_list)).unwrap();
    let drag = |ui: &mut Ui, panel: &mut DiffPanel, dx: f32| {
        let r = ui.nodes[edge].rect;
        let y = r.y + r.h / 2.0;
        ui.mouse_down(r.x, y, false, false);
        ui.mouse_move(r.x + dx, y);
        let mut events = ui.take_events();
        events.extend(ui.mouse_up(r.x + dx, y));
        for ev in events {
            assert!(panel.handle(ui, ev), "{ev:?}");
        }
        ui.layout();
        ui.nodes[list].rect.w
    };
    assert_eq!(drag(&mut ui, &mut panel, 60.0), 360.0);
    assert_eq!(panel.take_action(), Some(DiffAction::SaveFilesWidth(360.0)));
    assert_eq!(drag(&mut ui, &mut panel, -600.0), 200.0);
    assert!(drag(&mut ui, &mut panel, 300.0) <= 480.0);
    assert!(panel.handle(&mut ui, UiEvent::Clicked(edge)));
    ui.layout();
    assert_eq!(ui.nodes[list].rect.w, 300.0);
}

/// The patch's fourth line is far longer than any panel is wide.
fn wordy_git(job: Job) -> Answer {
    match job {
        Job::Patch { file, .. } => {
            let words: Vec<String> = (0..60).map(|i| format!("word_{i:02}")).collect();
            let words = words.join(", ");
            Answer::Patch(Ok(format!("diff --git a/{0} b/{0}\n@@ -1 +1,2 @@\n-old\n+let all = \"{words}\";\n+end", file.display())))
        }
        other => fake_git(other),
    }
}
const LONG: usize = 3;

/// The changes with a long line, in a tab `width` wide.
fn wordy_tab(width: f32) -> (Ui, Id, DiffPanel) {
    let mut ui = Ui::new(theme_for(&DARK));
    ui.size = (1420.0, 860.0);
    let root = ui.root;
    let slot = ui.column(root, Style::new().size(width, 560.0));
    let mut panel = DiffPanel::with_runner(DARK, wordy_git);
    panel.open_beside(&mut ui, target("D:/code/demo"), slot);
    settle(&mut ui, &mut panel);
    frame(&mut ui, &mut panel);
    (ui, slot, panel)
}

/// What the window does around a frame.
fn frame(ui: &mut Ui, panel: &mut DiffPanel) {
    ui.layout();
    panel.close_picker_if_covered(ui);
    ui.layout();
}

/// The rows on screen, each inside the list, which counts as many.
fn fitting_rows(ui: &Ui, panel: &DiffPanel) -> Vec<WrappedCodeLine> {
    let list = &ui.nodes[widgets(panel).patch_list];
    let rows = panel.rows.borrow();
    let face = CodeFace { font: code_font(), size: PATCH_SIZE, left: LINE_LEFT };
    assert!(rows.reach(face, true) <= list.rect.w, "{} in {:?}", rows.reach(face, true), list.rect);
    let Kind::List { virt: Some(v), .. } = &list.kind else { panic!("a virtual list") };
    assert_eq!(v.count, rows.rows().len());
    rows.rows().to_vec()
}

fn rows_of(rows: &[WrappedCodeLine], line: usize) -> Vec<usize> {
    (0..rows.len()).filter(|&i| rows[i].source_index == line).collect()
}

/// In the tab a long line ran out at the right, and there was no way to read the rest.
#[test]
fn a_long_line_wraps_in_the_tab_and_a_press_on_any_of_its_rows_pins_all_of_it() {
    let (mut ui, _, mut panel) = wordy_tab(420.0);
    let rows = fitting_rows(&ui, &panel);
    let long = rows_of(&rows, LONG);
    assert!(long.len() > 3, "{rows:?}");
    assert_eq!(long.iter().map(|&i| rows[i].text.as_str()).collect::<String>(), panel.lines.borrow()[LONG].text[1..], "nothing is lost");
    assert!(!rows[long[0]].continuation && long[1..].iter().all(|&i| rows[i].continuation));

    let (list, hint, send) = {
        let w = widgets(&panel);
        (w.patch_list, w.review_hint, w.send_review)
    };
    ui.select_row(list, Some(long[2]));
    assert!(panel.handle(&mut ui, UiEvent::Changed(list)));
    assert_eq!(*panel.selected_line.borrow(), Some(LONG));
    assert!(ui.nodes[hint].text().contains("Line 4 selected"), "{}", ui.nodes[hint].text());
    ui.select_row(list, Some(long.last().unwrap() + 1));
    assert!(panel.handle(&mut ui, UiEvent::Changed(list)));
    assert_eq!(*panel.selected_line.borrow(), Some(LONG + 1), "the line below is the next one");

    ui.select_row(list, Some(long[1]));
    assert!(panel.handle(&mut ui, UiEvent::Changed(list)));
    assert!(panel.handle(&mut ui, UiEvent::Clicked(send)));
    let Some(DiffAction::SendReview { prompt }) = panel.take_action() else { panic!("a comment is sent") };
    assert!(prompt.contains(&format!("Selected line (4): `{}`", panel.lines.borrow()[LONG].text)), "{prompt}");
}

#[test]
fn the_wrap_button_turns_it_off_and_on_and_keeps_the_file_and_the_pinned_line() {
    let (mut ui, _, mut panel) = wordy_tab(420.0);
    let (list, wrap) = (widgets(&panel).patch_list, widgets(&panel).wrap);
    assert_eq!(ui.name(wrap), Some("Wrap long lines, on"));
    let row = rows_of(&fitting_rows(&ui, &panel), LONG)[2];
    ui.select_row(list, Some(row));
    assert!(panel.handle(&mut ui, UiEvent::Changed(list)));
    let file = panel.chosen_path();

    assert!(panel.handle(&mut ui, UiEvent::Clicked(wrap)));
    assert_eq!(panel.rows.borrow().rows().len(), panel.lines.borrow().len(), "a row for each line, at once");
    assert_eq!((ui.virtual_selected(list), ui.name(wrap)), (Some(LONG), Some("Wrap long lines, off")));
    frame(&mut ui, &mut panel);
    assert_eq!(panel.rows.borrow().rows().len(), panel.lines.borrow().len());

    assert!(panel.handle(&mut ui, UiEvent::Clicked(wrap)));
    let long = rows_of(&fitting_rows(&ui, &panel), LONG);
    assert!(long.len() > 3 && long.contains(&ui.virtual_selected(list).unwrap()));
    assert_eq!((*panel.selected_line.borrow(), panel.chosen_path()), (Some(LONG), file));
    assert!(!panel.is_waiting(), "git is not asked again");
}

#[test]
fn the_patch_wraps_again_when_its_pane_changes() {
    let (mut ui, slot, mut panel) = wordy_tab(420.0);
    let count = |ui: &Ui, panel: &DiffPanel| rows_of(&fitting_rows(ui, panel), LONG).len();
    let first = count(&ui, &panel);
    let resize = |ui: &mut Ui, panel: &mut DiffPanel, width: f32| {
        ui.nodes[slot].style.w = Len::Px(width);
        ui.mark_dirty(slot);
        frame(ui, panel);
        count(ui, panel)
    };
    assert!(resize(&mut ui, &mut panel, 800.0) < first);
    assert!(resize(&mut ui, &mut panel, 360.0) > first);
    assert_eq!(resize(&mut ui, &mut panel, 420.0), first);

    // Large over the window there is more room, and back in the tab it is as it was.
    let large = widgets(&panel).large;
    assert!(panel.handle(&mut ui, UiEvent::Clicked(large)));
    frame(&mut ui, &mut panel);
    assert!(panel.is_large() && count(&ui, &panel) < first);
    panel.close(&mut ui);
    frame(&mut ui, &mut panel);
    assert_eq!(count(&ui, &panel), first);
}

#[test]
fn wrapped_rows_fit_at_every_zoom() {
    let (mut ui, _, mut panel) = wordy_tab(360.0);
    let mut pass = crate::zoom::ZoomPass::default();
    for zoom in [0.8, 1.0, 1.25, 1.5] {
        crate::theme::set_zoom(zoom);
        crate::zoom::apply_text_scale(&mut ui, 1.0);
        pass.sync(&mut ui);
        frame(&mut ui, &mut panel);
        assert!(rows_of(&fitting_rows(&ui, &panel), LONG).len() > 3, "at {zoom}");
    }
    crate::theme::set_zoom(1.0);
    crate::zoom::apply_text_scale(&mut ui, 1.0);
}
