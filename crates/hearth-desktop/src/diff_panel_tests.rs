use super::*;
use crate::diff_jobs::{Loaded, Problem};
use crate::theme::{theme_for, DARK};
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
fn copy_path_and_revert_file_queue_expected_actions() {
    let (mut ui, mut panel) = panel();
    panel.open(&mut ui, target("D:/code/demo"));
    settle(&mut ui, &mut panel);
    let (copy_path, revert_file) = {
        let w = widgets(&panel);
        (w.copy_path, w.revert_file)
    };

    assert!(panel.handle(&mut ui, UiEvent::Clicked(copy_path)));
    assert_eq!(panel.take_action(), Some(DiffAction::CopyPath(PathBuf::from("D:/code/demo").join("src/a.rs"))));

    assert!(panel.handle(&mut ui, UiEvent::Clicked(revert_file)));
    assert_eq!(
        panel.take_action(),
        Some(DiffAction::RevertFile { checkout: PathBuf::from("D:/code/demo"), file: PathBuf::from("src/a.rs") })
    );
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
