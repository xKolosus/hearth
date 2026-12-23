//! Every list that grows with the work, filled with far more than anyone has: it stays quick to build, scrolls to
//! an end that is there, and says how much it leaves out. `--nocapture` prints the figures.

use super::sidebar::{more_key, MORE_KEY};
use super::tests_fixtures::*;
use super::titlebar::build_running_popover;
use super::*;
use hearth_core::RepoGroup;
use std::time::Instant;

/// `n` idle sessions over `projects` projects, the newest first.
fn crowd(n: usize, projects: usize) -> WorkspaceSnapshot {
    let mut snap = multi_repo_snapshot();
    let group = snap.repos[0].clone();
    snap.repos = (0..projects).map(|i| RepoGroup { name: format!("project-{i:03}"), path: None, ..group.clone() }).collect();
    let providers = [Provider::Anthropic, Provider::Google, Provider::OpenRouter];
    snap.all_sessions = (0..n)
        .map(|i| {
            let (repo, title) = (format!("project-{:03}", i % projects), format!("Session number {i} with a title of a usual length"));
            make_session(&format!("s-{i:05}"), providers[i % 3], &repo, "Some Model 4", &title, "Done.", SessionStatus::Idle, 60 + i as i64 * 30)
        })
        .collect();
    (snap.claims, snap.overlaps, snap.gallery) = (Vec::new(), Vec::new(), Vec::new());
    snap
}

/// Runs `work` with a layout after it, prints and returns the milliseconds.
fn timed(what: &str, ui: &mut Ui, work: impl FnOnce(&mut Ui)) -> f64 {
    let t0 = Instant::now();
    work(ui);
    ui.layout();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("{what}: {ms:.1} ms, {} nodes in the window", ui.live_nodes());
    ms
}

/// Wheels `list` far past its end and checks that it stops there, with its last row in view.
fn wheels_to_its_end(ui: &mut Ui, list: Id) {
    ui.layout();
    let r = ui.nodes[list].rect;
    for _ in 0..4000 {
        ui.wheel(r.x + r.w / 2.0, r.y + r.h / 2.0, -10.0);
    }
    ui.layout();
    let last = ui.nodes[list].children.iter().rev().copied().find(|&c| ui.nodes[c].visible).expect("rows");
    let last = ui.nodes[last].rect;
    assert!(last.bottom() <= r.bottom() + 1.0 && last.bottom() > r.y, "the last row {last:?} shows in {r:?}");
    let before = get_list_scroll(ui, list);
    ui.wheel(r.x + r.w / 2.0, r.y + r.h / 2.0, -10.0);
    ui.layout();
    assert_eq!(get_list_scroll(ui, list), before, "nothing past the end");
}

#[test]
fn the_whole_build_queue_is_listed_a_page_at_a_time_and_drawn_only_when_it_changes() {
    let (mut ui, mut ids, mut state) = super::tests_jobs::start();
    let queue = |state: &mut RelayUiState, waiting: u64| {
        state.anvil_status.as_mut().unwrap().slots =
            (1..=waiting).map(|i| super::tests_jobs::job(i, "lore-lead", hearth_core::anvil::SlotState::Queued, Some(i as usize))).collect();
    };
    queue(&mut state, 40);
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    let list = ids.anvil.body;
    let cards = |ids: &Ids| ids.job_cards.iter().filter(|c| c.2 == list).count();
    assert_eq!(cards(&ids), 20);
    let more = ids.btn_more_jobs.expect("a way to the rest");
    assert_eq!(ui.nodes[more].text(), "Show 20 more, 20 not shown");
    state.show_more_jobs(&mut ui, &mut ids);
    assert_eq!((cards(&ids), ids.btn_more_jobs), (40, None));
    ui.layout();
    state.sync_anvil_width(&mut ui, &mut ids);
    wheels_to_its_end(&mut ui, list);
    // A refresh leaves the reader where they were.
    let at = get_list_scroll(&ui, list);
    let drawn = ui.nodes[list].children.clone();
    state.refresh_anvil_view(&mut ui, &mut ids);
    assert_eq!(ui.nodes[list].children, drawn, "the same queue is not drawn again");
    state.anvil_status.as_mut().unwrap().slots[0].waits_for = Some("waits for memory".into());
    state.refresh_anvil_view(&mut ui, &mut ids);
    assert_eq!(cards(&ids), 40, "a change is drawn, once");
    ui.layout();
    assert!((get_list_scroll(&ui, list) - at).abs() < 30.0, "still at the end, one line further");

    queue(&mut state, 3);
    state.refresh_anvil_view(&mut ui, &mut ids);
    assert_eq!((cards(&ids), ids.btn_more_jobs), (3, None));
}

fn line(ui: &Ui, ids: &Ids, key: &str) -> Option<String> {
    ids.repo_chevron_buttons.iter().find(|(_, k)| k == key).map(|(id, _)| ui.nodes[*id].text().to_string())
}

#[test]
fn a_project_shows_its_newest_sessions_and_a_line_for_the_older_ones() {
    let (mut ui, mut ids, mut state) = build(crowd(200, 2));
    let key = more_key("project-000");
    assert_eq!(ids.thread_rows.len(), 2 * PROJECT_ROWS, "every project gets its share");
    assert!(line(&ui, &ids, &key).unwrap().contains("88 older sessions"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, &key);
    assert_eq!(ids.thread_rows.len(), 100 + PROJECT_ROWS);
    state.toggle_repo_collapsed(&mut ui, &mut ids, &key);
    // The open session is never behind the line.
    state.select_session(&mut ui, &mut ids, "s-00060".into());
    assert!(ids.thread_rows.iter().any(|(_, _, s)| s == "s-00060"));
    assert!(line(&ui, &ids, &key).unwrap().contains("69 older sessions"));
}

#[test]
fn a_search_shows_its_first_page_and_a_line_for_the_rest() {
    let (mut ui, mut ids, mut state) = build(crowd(200, 4));
    state.set_search_query(&mut ui, &mut ids, "session number".into());
    assert_eq!(ids.thread_rows.len(), MAX_SIDEBAR_THREADS);
    assert!(line(&ui, &ids, MORE_KEY).unwrap().contains("150 more"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, MORE_KEY);
    assert_eq!(ids.thread_rows.len(), 200);
    assert!(line(&ui, &ids, MORE_KEY).unwrap().contains("all 200 sessions"));
    state.set_search_query(&mut ui, &mut ids, "number 19".into());
    assert_eq!(ids.thread_rows.len(), 11, "19 and 190 to 199");
    assert!(line(&ui, &ids, MORE_KEY).is_none());
}

#[test]
fn the_sidebar_and_the_board_hold_two_thousand_sessions_of_two_hundred_projects() {
    let snap = crowd(2000, 200);
    let t0 = Instant::now();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    ui.layout();
    println!("window: {:.1} ms, {} nodes", t0.elapsed().as_secs_f64() * 1000.0, ui.live_nodes());
    let list = ids.sidebar_threads_list;
    let shut = timed("sidebar", &mut ui, |ui| {
        state.threads_sig = 0;
        state.refresh_sidebar_threads(ui, &mut ids);
    });
    wheels_to_its_end(&mut ui, list);
    let all = timed("sidebar, every project open", &mut ui, |ui| expand_all_repos(&mut state, ui, &mut ids));
    wheels_to_its_end(&mut ui, list);
    let same = timed("sidebar, nothing new", &mut ui, |ui| state.refresh_sidebar_threads(ui, &mut ids));
    collapse_all_repos(&mut state, &mut ui, &mut ids);
    let search = timed("sidebar, a search", &mut ui, |ui| state.set_search_query(ui, &mut ids, "session".into()));
    state.set_search_query(&mut ui, &mut ids, String::new());
    let board = timed("board", &mut ui, |ui| state.switch_view(ui, &mut ids, ViewMode::Fleet));
    assert!(ids.session_cards.len() <= 3 * MAX_SESSION_CARDS_PER_COL);
    let last = *ui.nodes[ids.list_anthropic].children.last().unwrap();
    assert!(ui.nodes[last].text().starts_with("607 more"), "{}", ui.nodes[last].text());
    let list = ids.list_anthropic;
    wheels_to_its_end(&mut ui, list);
    // Generous for a debug build on a busy PC; the printed figures are the ones to read.
    assert!(shut < 400.0 && all < 2500.0 && same < 100.0 && search < 400.0 && board < 700.0, "{shut} {all} {same} {search} {board}");
}

#[test]
fn the_gallery_adds_pages_and_never_outgrows_its_thumbnails() {
    let mut snap = crowd(3, 1);
    let picture = sample_snapshot(std::env::temp_dir().join("hearth_many_rows.png")).gallery[0].clone();
    snap.gallery = (0..400)
        .map(|i| GalleryImage { path: std::env::temp_dir().join(format!("hearth_many_{i:03}.png")), name: format!("many_{i:03}.png"), ..picture.clone() })
        .collect();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    let ms = timed("gallery", &mut ui, |ui| state.switch_view(ui, &mut ids, ViewMode::Gallery));
    let said = |ui: &Ui, ids: &Ids| ui.nodes[ids.gallery_count].text().to_string();
    assert_eq!(said(&ui, &ids), "Newest 36 of 400 images");
    while ids.btn_gallery_more.is_some() {
        state.show_more_gallery(&mut ui, &mut ids);
    }
    assert_eq!(said(&ui, &ids), "Newest 108 of 400 images");
    assert_eq!(ids.gallery_thumb_canvases.len(), GALLERY_MOST);
    const { assert!(GALLERY_MOST < MAX_THUMB_CACHE) };
    let list = ids.gallery_list;
    wheels_to_its_end(&mut ui, list);
    assert!(ms < 700.0, "{ms}");
}

/// Every row of a long list ends before its scroll bar, and the list reaches the status bar.
#[test]
fn scroll_bars_never_cover_a_row() {
    let mut snap = crowd(300, 5);
    let claim = sample_snapshot(PathBuf::from("x.png")).claims[0].clone();
    snap.claims = (0..50).map(|i| hearth_core::Claim { id: format!("clm-{i}"), ..claim.clone() }).collect();
    let picture = sample_snapshot(std::env::temp_dir().join("hearth_scroll_rows.png")).gallery[0].clone();
    snap.gallery = (0..60)
        .map(|i| GalleryImage { path: std::env::temp_dir().join(format!("hearth_scroll_{i:03}.png")), ..picture.clone() })
        .collect();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    for mode in [ViewMode::Focus, ViewMode::Gallery, ViewMode::Claims] {
        state.switch_view(&mut ui, &mut ids, mode);
        ui.layout();
        let list = match mode {
            ViewMode::Gallery => ids.gallery_list,
            ViewMode::Claims => ids.claims_list,
            _ => ids.sidebar_threads_list,
        };
        let r = ui.nodes[list].rect;
        let bar = r.right() - 10.0;
        for &row in &ui.nodes[list].children {
            assert!(ui.nodes[row].rect.right() <= bar, "{mode:?}: {:?} under the bar at {bar}", ui.nodes[row].rect);
        }
        assert!(ui.nodes[list].children.len() > 5, "{mode:?}");
    }
}

#[test]
fn claims_and_running_sessions_stay_inside_their_lists() {
    let mut snap = crowd(300, 5);
    let claim = sample_snapshot(PathBuf::from("x.png")).claims[0].clone();
    snap.claims = (0..500).map(|i| hearth_core::Claim { id: format!("clm-{i}"), area: format!("crates/part-{i}"), ..claim.clone() }).collect();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    let claims = timed("claims", &mut ui, |ui| state.switch_view(ui, &mut ids, ViewMode::Claims));
    assert_eq!(ids.claim_release_buttons.len(), MAX_CLAIM_ROWS);
    let list = ids.claims_list;
    assert!(ui.nodes[*ui.nodes[list].children.last().unwrap()].text().starts_with("440 older claims"));
    wheels_to_its_end(&mut ui, list);

    let sessions: Vec<&SessionRecord> = state.snapshot.all_sessions.iter().collect();
    let mut pop = None;
    let running = timed("running popover, 300 rows", &mut ui, |ui| pop = Some(build_running_popover(ui, (600.0, 40.0), 500.0, &sessions, &DARK).0));
    let pop = pop.unwrap();
    ui.open(pop);
    ui.layout();
    assert!(ui.nodes[pop].rect.h <= 500.0, "{:?}", ui.nodes[pop].rect);
    let body = *ui.nodes[pop].children.last().unwrap();
    wheels_to_its_end(&mut ui, body);
    assert!(claims < 500.0 && running < 500.0, "{claims} {running}");
}

#[test]
fn a_message_full_of_files_shows_a_few_and_counts_the_rest() {
    let mut snap = crowd(1, 1);
    let text: String = (0..300).map(|i| format!("- [file-{i}.rs](file:///D:/code/demo/src/file-{i}.rs)\n")).collect();
    snap.all_sessions[0].recent_messages[0].text = text;
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    let ms = timed("a message naming 300 files", &mut ui, |ui| state.select_session(ui, &mut ids, "s-00000".into()));
    assert_eq!(ids.message_link_buttons.len(), 16);
    assert!((0..ui.nodes.len()).any(|id| ui.nodes[id].text() == "284 more files"));
    assert!(ms < 900.0, "{ms}");
}

#[test]
fn a_long_document_opens_and_scrolls_to_its_end() {
    let dir = std::env::temp_dir().join(format!("hearth-many-rows-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("long.md");
    let text: String = (0..6000).map(|i| if i % 9 == 0 { format!("# Part {i}\n") } else { format!("- point {i}\n") }).collect();
    std::fs::write(&path, text).unwrap();
    let (mut ui, ids, mut state) = build(multi_repo_snapshot());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let ms = timed("a 128 KB document", &mut ui, |ui| state.open_artifact_preview(ui, &ids, &path));
    let (body, more) = (ids.artifact_preview.body_scroll, ids.artifact_preview.btn_more);
    wheels_to_its_end(&mut ui, body);
    let (total, page) = (state.artifact_preview.content_lines.len(), state.artifact_preview.shown);
    assert!(page < total && ui.nodes[more].visible, "{page} of {total}");
    assert_eq!(ui.nodes[more].text(), format!("Show more ({} lines left)", total - page));
    let before = ui.nodes[body].children.clone();
    let next = timed("its next page", &mut ui, |ui| state.show_more_of_preview(ui, &ids));
    assert_eq!(state.artifact_preview.shown, 2 * page);
    assert_eq!(ui.nodes[body].children[..before.len()], before[..], "what was on screen is not drawn again");
    while state.artifact_preview.shown < total {
        state.show_more_of_preview(&mut ui, &ids);
    }
    assert!(!ui.nodes[more].visible);
    wheels_to_its_end(&mut ui, body);
    std::fs::remove_dir_all(&dir).ok();
    assert!(ms < 1000.0 && next < 1000.0, "{ms} {next}");
}

#[test]
fn a_conversation_of_very_long_answers_opens_whole() {
    let file = std::env::temp_dir().join(format!("hearth_long_answers_{}.jsonl", std::process::id()));
    let line = |kind: &str, text: &str| {
        serde_json::json!({ "type": kind, "timestamp": "2026-12-23T10:00:00Z", "message": { "role": kind, "content": [{ "type": "text", "text": text }] } }).to_string()
    };
    // No two paragraphs are the same; every other one has words set apart.
    let page = |i: usize| -> String {
        (0..90)
            .map(|k| match k % 2 {
                0 => format!("Sentence {i}.{k} goes on for a while, as agents do, with **a strong word{k}** and `name_{i}_{k}`.\n\n"),
                _ => format!("Sentence {i}.{k} goes on for a while, as agents do, and has nothing but plain words in it.\n\n"),
            })
            .collect()
    };
    let mut said: Vec<String> = Vec::new();
    for i in 0..15 {
        said.push(line("user", &format!("Question {i}")));
        said.push(line("assistant", &format!("{}The end of answer {i}.", page(i))));
    }
    std::fs::write(&file, said.join("\n") + "\n").unwrap();

    let (mut ui, mut ids, mut state) = build(crowd(3, 1));
    state.thumb_sync_mode = true;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.size = (1420.0, 860.0);
    ui.layout();
    let id = state.snapshot.all_sessions[0].id.clone();
    (state.snapshot.all_sessions[0].source_path, state.selected_session_id) = (Some(file.clone()), Some(id));
    let opened = timed("15 answers of 8,000 characters", &mut ui, |ui| state.refresh_inspector(ui, &mut ids));
    let again = timed("the same, drawn again", &mut ui, |ui| state.refresh_inspector(ui, &mut ids));
    let whole = state.active_history.as_ref().unwrap().messages.iter().filter(|m| m.text.contains("The end of answer")).count();
    assert_eq!(whole, 15);
    // Drawn again is what happens each time something in the conversation changes.
    assert!(opened < 6000.0 && again < 400.0, "{opened} {again}");
    std::fs::remove_file(file).unwrap();
}
