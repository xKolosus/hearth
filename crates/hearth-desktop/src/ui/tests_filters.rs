use super::filters::{FilterAct, SessionShow};
use super::sidebar::agents_key;
use super::tests_fixtures::*;
use super::*;
use hyperpane::widgets::UiEvent;

const LEAD: &str = "claude-parrots-0003";

/// The lead with two subagents, one of which has its own, and an agy session it started.
fn with_agents() -> (Ui, Ids, RelayUiState) {
    let mut snap = multi_repo_snapshot();
    for (id, by, secs) in [("sub-a", LEAD, 60), ("sub-b", LEAD, 90), ("sub-a-1", "sub-a", 70), ("orphan", "gone", 80)] {
        let mut s = make_session(id, Provider::Anthropic, "parrots", "Claude Opus 5.6", &format!("[sub] Task of {id}"), "Done", SessionStatus::Idle, secs);
        s.is_subagent = true;
        s.parent_session_id = Some(by.into());
        snap.all_sessions.push(s);
    }
    snap.all_sessions.push(make_session("agy-review", Provider::Google, "parrots", "Gemini 4 Neon", "Review the change", "Done", SessionStatus::Idle, 120));
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.set_started(HashMap::from([("agy-review".to_string(), LEAD.to_string())]));
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    ui.layout();
    (ui, ids, state)
}

fn listed(ids: &Ids) -> Vec<&str> {
    ids.thread_rows.iter().map(|r| r.2.as_str()).collect()
}

fn fold_of(ids: &Ids, session: &str) -> Option<Id> {
    ids.repo_chevron_buttons.iter().find(|(_, k)| *k == agents_key(session)).map(|(b, _)| *b)
}

fn click(ui: &mut Ui, id: Id) -> Option<UiEvent> {
    ui.layout();
    let r = ui.nodes[id].rect;
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    ui.mouse_down(x, y, false, false);
    ui.mouse_up(x, y)
}

fn pick(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState, act: FilterAct) {
    let row = ids.filters.open.as_ref().expect("open").rows.iter().find(|r| r.1 == act).expect("that row").0;
    assert!(state.handle_filter_event(ui, ids, &UiEvent::Clicked(row)));
}

#[test]
fn agents_stay_behind_their_sessions_number_until_it_is_clicked() {
    let (mut ui, mut ids, mut state) = with_agents();
    let before = listed(&ids).len();
    assert!(!listed(&ids).iter().any(|s| s.starts_with("sub-") || *s == "agy-review" || *s == "orphan"));
    let fold = fold_of(&ids, LEAD).expect("a number");
    assert!(ui.nodes[fold].text().ends_with("3 agents"), "{}", ui.nodes[fold].text());
    // The number is its own button inside the line: the click does not open the session.
    assert_eq!(click(&mut ui, fold), Some(UiEvent::Clicked(fold)));
    state.toggle_repo_collapsed(&mut ui, &mut ids, &agents_key(LEAD));
    let at = listed(&ids).iter().position(|s| *s == LEAD).unwrap();
    assert_eq!(listed(&ids)[at + 1..at + 4], ["sub-a", "sub-b", "agy-review"], "the newest first");
    assert!(ui.nodes[fold_of(&ids, "sub-a").unwrap()].text().ends_with("1 agent"));
    // By time they sit under it too.
    state.set_sidebar_grouping(&mut ui, &mut ids, SidebarGrouping::Inbox);
    let at = listed(&ids).iter().position(|s| *s == LEAD).unwrap();
    assert_eq!(listed(&ids)[at + 1..at + 4], ["sub-a", "sub-b", "agy-review"]);
    state.set_sidebar_grouping(&mut ui, &mut ids, SidebarGrouping::ByRepo);
    state.toggle_repo_collapsed(&mut ui, &mut ids, &agents_key(LEAD));
    assert_eq!(listed(&ids).len(), before);
}

#[test]
fn opening_an_agent_unfolds_only_what_is_above_it() {
    let (mut ui, mut ids, mut state) = with_agents();
    state.open_session_in_focus(&mut ui, &mut ids, "sub-a-1".into());
    assert!(["sub-a", "sub-a-1"].iter().all(|s| listed(&ids).contains(s)));
    assert!(!listed(&ids).contains(&"orphan"));
    // One without its session here shows while it is read, or by its name.
    state.open_session_in_focus(&mut ui, &mut ids, "orphan".into());
    assert!(listed(&ids).contains(&"orphan"));
    state.open_session_in_focus(&mut ui, &mut ids, LEAD.into());
    assert!(!listed(&ids).contains(&"orphan"));
    state.set_search_query(&mut ui, &mut ids, "task of orphan".into());
    assert_eq!(listed(&ids), ["orphan"]);
}

#[test]
fn an_agent_that_needs_the_person_is_never_folded_away() {
    let (mut ui, mut ids, mut state) = with_agents();
    state.snapshot.all_sessions.iter_mut().find(|s| s.id == "agy-review").unwrap().status = SessionStatus::Waiting;
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert!(listed(&ids).contains(&"agy-review") && !listed(&ids).contains(&"sub-a"));
    let Kind::Button(number) = &ui.nodes[fold_of(&ids, LEAD).unwrap()].kind else { panic!("a button") };
    assert_eq!(number.label.color, state.palette.green, "green while one of them works");
}

#[test]
fn the_filter_panel_sets_what_is_listed_and_the_chips_take_it_back() {
    let (mut ui, mut ids, mut state) = with_agents();
    let all = listed(&ids).len();
    let button = ids.filters.button;
    assert!(ids.filters.chip_buttons.is_empty());
    let ev = click(&mut ui, button).expect("a click");
    assert!(state.handle_filter_event(&mut ui, &mut ids, &ev));
    ui.layout();
    let panel = ui.nodes[ids.filters.open.as_ref().unwrap().overlay].rect;
    assert!(panel.x >= ui.nodes[ids.side].rect.right() && panel.bottom() <= 860.0, "beside the list: {panel:?}");

    pick(&mut ui, &mut ids, &mut state, FilterAct::Assistant(Provider::Anthropic));
    assert_eq!(state.only, [Provider::Anthropic]);
    assert!(listed(&ids).iter().all(|s| s.starts_with("claude")));
    pick(&mut ui, &mut ids, &mut state, FilterAct::Show(SessionShow::Working));
    assert_eq!(listed(&ids), [LEAD]);
    // The conversation on screen keeps its line when its agent ends.
    let shown = state.selected_session_id.replace(LEAD.to_string());
    let before = state.snapshot.all_sessions.clone();
    for s in &mut state.snapshot.all_sessions {
        s.status = SessionStatus::Idle;
    }
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(listed(&ids), [LEAD]);
    state.selected_session_id = None;
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert!(listed(&ids).is_empty());
    state.snapshot.all_sessions = before;
    // An agent that works while its session rests is listed itself, and counted.
    for s in &mut state.snapshot.all_sessions {
        s.status = if s.id == "sub-a" { SessionStatus::Answering } else { SessionStatus::Idle };
    }
    pick(&mut ui, &mut ids, &mut state, FilterAct::Show(SessionShow::Working));
    assert_eq!(listed(&ids), ["sub-a"]);
    let working = ids.filters.open.as_ref().unwrap().rows.iter().find(|r| r.1 == FilterAct::Show(SessionShow::Working)).unwrap().0;
    assert_eq!(ui.name(working), Some("Working now, 1, on"));
    assert_eq!(ids.filters.chip_buttons.len(), 3, "two filters and Clear");
    state.selected_session_id = shown;
    // Every assistant ticked is no filter.
    pick(&mut ui, &mut ids, &mut state, FilterAct::Show(SessionShow::Recent));
    for other in ids.filters.open.as_ref().unwrap().rows.iter().map(|r| r.1).collect::<Vec<_>>() {
        if matches!(other, FilterAct::Assistant(p) if p != Provider::Anthropic) {
            pick(&mut ui, &mut ids, &mut state, other);
        }
    }
    assert!(state.only.is_empty() && ids.filters.chip_buttons.is_empty());
    assert_eq!(listed(&ids).len(), all);

    state.set_only(&mut ui, &mut ids, vec![Provider::Google]);
    state.set_show(&mut ui, &mut ids, SessionShow::Archived);
    assert!(ids.thread_rows.is_empty());
    let clear = ids.filters.chip_buttons.last().unwrap().0;
    assert!(state.handle_filter_event(&mut ui, &mut ids, &UiEvent::Clicked(clear)));
    assert_eq!((state.show, state.only.len(), listed(&ids).len()), (SessionShow::Recent, 0, all));
    // A session opened from elsewhere is never opened into a list that hides it.
    state.set_only(&mut ui, &mut ids, vec![Provider::Google]);
    state.open_session_in_focus(&mut ui, &mut ids, LEAD.into());
    assert!(state.only.is_empty() && listed(&ids).contains(&LEAD));
}

#[test]
fn the_chips_stay_inside_the_narrowest_list() {
    let (mut ui, mut ids, mut state) = with_agents();
    ui.nodes[ids.side].style.w = Len::Px(crate::controller::panels::SIDEBAR.min);
    ui.layout();
    state.set_only(&mut ui, &mut ids, vec![Provider::Anthropic, Provider::Google, Provider::OpenRouter]);
    state.set_show(&mut ui, &mut ids, SessionShow::Waiting);
    ui.layout();
    let side = ui.nodes[ids.side].rect;
    for (chip, _) in &ids.filters.chip_buttons {
        let r = ui.nodes[*chip].rect;
        assert!(r.w > 20.0 && r.right() <= side.right() - 10.0, "{:?} {r:?}", ui.name(*chip));
    }
}

#[test]
fn filters_close_when_the_view_or_the_list_goes() {
    let (mut ui, mut ids, mut state) = with_agents();
    state.toggle_filters(&mut ui, &mut ids);
    state.switch_view(&mut ui, &mut ids, ViewMode::Settings);
    assert!(ids.filters.open.is_none() && ui.top_overlay().is_none());
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    state.toggle_filters(&mut ui, &mut ids);
    state.toggle_sidebar_drawer(&mut ui, &mut ids);
    assert!(ids.filters.open.is_none() && ui.top_overlay().is_none());
}

#[test]
fn projects_without_recent_sessions_stand_level_with_the_projects() {
    let mut snap = multi_repo_snapshot();
    for old in snap.all_sessions.iter_mut().filter(|s| s.repo == "lore") {
        old.updated_at = Some(Utc::now() - chrono::Duration::days(400));
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.threads_sig = 0;
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    ui.layout();
    super::tests_jobs::picture(&mut ui, "projects-without-recent");
    let named = |ui: &Ui, start: &str| (0..ui.nodes.len()).find(|&i| ui.nodes[i].visible && ui.nodes[i].rect.w > 0.0 && ui.name(i).is_some_and(|n| n.starts_with(start)));
    let fold = named(&ui, "Show 1 project without recent sessions").expect("the line");
    let chevron = named(&ui, "Collapse parrots").expect("an open project");
    let ink = ui.nodes[fold].rect.x + ui.nodes[fold].style.pad[0];
    let r = ui.nodes[chevron].rect;
    assert!(ink >= r.x && ink < r.right(), "its arrow stands under the project's: {ink} and {r:?}");
}

/// The state with `lore` in `folder`.
fn lore_in(folder: &Path) -> RelayUiState {
    let mut snap = multi_repo_snapshot();
    snap.repos.iter_mut().find(|r| r.name == "lore").unwrap().path = Some(folder.to_path_buf());
    build(snap).2
}

#[test]
fn a_folder_that_has_no_git_or_is_a_lost_copy_is_no_project() {
    // This crate's folder is there, and the repository's `.git` is further up.
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    for folder in [here.to_path_buf(), here.join(".hearth").join("worktrees").join("lore-1")] {
        let mut state = lore_in(&folder);
        assert!(state.is_other("lore") && !state.is_other("parrots"), "{}", folder.display());
        state.config.kept_projects.push("LORE".into());
        assert!(!state.is_other("lore"), "what the person kept stays: {}", folder.display());
    }
    // An offline or missing folder is not demoted until a code_roots rule says it is outside.
    let offline = lore_in(&here.join("offline-drive"));
    assert!(!offline.is_other("lore"));
}

#[test]
fn a_project_outside_the_code_folders_stands_apart_unless_that_hides_them_all() {
    let (_, _, mut state) = build(multi_repo_snapshot());
    for (roots, lore_is_other) in [
        (vec![], false),
        (vec!["d:/CODE/"], false),
        (vec!["D:\\code\\parrots"], true),
        (vec!["", "d:/code/Parrots"], true),
        // A folder is not in another one whose name begins the same.
        (vec!["D:/code/parrots", "D:/code/lo"], true),
        (vec!["E:/elsewhere"], false),
    ] {
        state.config.code_roots = roots.iter().map(|r| r.to_string()).collect();
        assert_eq!(state.is_other("lore"), lore_is_other, "{roots:?}");
        assert!(!state.is_other("parrots"), "{roots:?}");
    }
    state.config.kept_projects.push("lore".into());
    state.config.code_roots = vec!["D:/code/parrots".into()];
    assert!(!state.is_other("lore"));
}
