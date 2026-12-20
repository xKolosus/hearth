//! Render tests of the Team block in the feed and the collapsible inspector sections.

use super::tests_fixtures::*;
use super::*;
use hearth_core::QuestionPrompt;
use hyperpane::skia::render_offscreen;

fn sub(id: &str, provider: Provider, parent: &str, status: SessionStatus, age_secs: i64) -> SessionRecord {
    let mut s = make_session(id, provider, "hearth", "Helium", &format!("task {id}"), "working on it", status, age_secs);
    s.parent_session_id = Some(parent.into());
    s.is_subagent = true;
    s
}

/// A Claude lead with a running subagent, a delegated agy session with three Helium children, a delegated local
/// session that asks a question, and three old finished Claude subagents.
fn team_snapshot() -> (WorkspaceSnapshot, HashMap<String, String>) {
    let png = std::env::temp_dir().join("hearth_desktop_test_team.png");
    let mut snap = sample_snapshot(png);
    snap.build_lock = None;
    let mut asking = make_session("probe", Provider::OpenCode, "hearth", "Qwen3 8B", "Pick a local model", "hm", SessionStatus::Idle, 120);
    asking.pending_questions =
        vec![QuestionPrompt { question: "two models fit in 8 GB".into(), options: vec![], is_multi_select: false }];
    let mut queued = sub("h-queued", Provider::Google, "neon", SessionStatus::Idle, 30);
    queued.turn_count = 0;
    let mut all = vec![
        make_session("lead", Provider::Anthropic, "hearth", "Claude Opus", "Hearth lead", "hello", SessionStatus::ToolUse("Edit".into()), 5),
        sub("sonnet", Provider::Anthropic, "lead", SessionStatus::ToolUse("Bash".into()), 20),
        make_session("neon", Provider::Google, "hearth", "Gemini Neon", "Neon QA", "fixing UI", SessionStatus::Answering, 60),
        sub("h-run", Provider::Google, "neon", SessionStatus::Answering, 30),
        queued,
        sub("h-done", Provider::Google, "neon", SessionStatus::Idle, 3 * 3600),
        asking,
    ];
    for i in 0..3 {
        all.push(sub(&format!("old{i}"), Provider::Anthropic, "lead", SessionStatus::Idle, 4 * 3600 + i));
    }
    snap.all_sessions = all;
    let links = [("neon", "lead"), ("probe", "lead")].iter().map(|(c, p)| (c.to_string(), p.to_string())).collect();
    (snap, links)
}

fn team_ui() -> (Ui, Ids, RelayUiState) {
    let (snap, links) = team_snapshot();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    (ui, ids, state)
}

fn redraw(ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState) {
    state.selected_sig = 0;
    state.refresh_inspector(ui, ids);
    state.refresh_aux_pane(ui, ids);
    render_offscreen(ui, 1420, 860, 1.0);
}

/// Names of the Team rows and fold rows, top to bottom.
fn team_row_names(ui: &Ui) -> Vec<String> {
    let mut rows: Vec<(f32, String)> = (0..ui.nodes.len())
        .filter(|&id| ui.nodes[id].visible)
        .filter_map(|id| ui.name(id).filter(|n| n.starts_with("Team row ") || n.starts_with("Team fold ")).map(|n| (ui.nodes[id].rect.y, n.to_string())))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, n)| n).collect()
}

fn node_named(ui: &Ui, name: &str) -> Option<Id> {
    (0..ui.nodes.len()).find(|&id| ui.nodes[id].visible && ui.name(id) == Some(name))
}

fn texts_under(ui: &Ui, id: Id, out: &mut Vec<String>) {
    let t = ui.nodes[id].text();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    for &k in &ui.nodes[id].children {
        texts_under(ui, k, out);
    }
}

fn all_texts(ui: &Ui, id: Id) -> Vec<String> {
    let mut v = Vec::new();
    texts_under(ui, id, &mut v);
    v
}

#[test]
fn team_block_lists_the_tree_in_order_with_one_indent_per_depth_and_folds_old_work() {
    let (ui, ids, _) = team_ui();
    assert_eq!(
        team_row_names(&ui),
        vec![
            "Team row task sonnet",
            "Team row Neon QA",
            "Team row task h-run",
            "Team row task h-queued",
            "Team row task h-done",
            "Team row Pick a local model",
            "Team fold 3 finished · task old0, task old1, task old2",
        ]
    );
    let indent = |name: &str| ui.nodes[ui.nodes[node_named(&ui, name).unwrap()].children[0]].rect.w;
    assert_eq!(indent("Team row Neon QA"), 34.0);
    assert_eq!(indent("Team row task h-run"), 58.0);
    assert_eq!(ids.subagent_open_buttons.len(), 6, "every real row opens its session; the fold row does not");
    assert!(node_named(&ui, "Handed off from another session").is_some());
}

#[test]
fn team_header_counts_agents_and_working_and_totals_each_provider() {
    let (ui, _, _) = team_ui();
    let hdr = node_named(&ui, "Collapse team").expect("expanded while agents work");
    let texts = all_texts(&ui, hdr);
    assert!(texts.contains(&"Team".to_string()));
    assert!(texts.contains(&"10 agents · 4 working".to_string()), "{texts:?}");
    assert!(texts.contains(&"free".to_string()), "a provider without quota says free");
}

#[test]
fn rows_say_what_each_agent_is_doing_and_the_question_row_asks_for_the_person() {
    let (ui, _, _) = team_ui();
    let row = |name: &str| all_texts(&ui, node_named(&ui, name).unwrap());
    assert!(row("Team row Pick a local model").contains(&"Needs you: two models fit in 8 GB".to_string()));
    assert!(row("Team row task h-queued").contains(&"Queued · not started".to_string()));
    assert!(row("Team row task h-done").iter().any(|t| t.starts_with("Done")));
    assert!(row("Team row task sonnet").iter().any(|t| t.starts_with("Running command")));
    assert!(row("Team row Neon QA").contains(&"3".to_string()), "a parent shows how many are under it");
}

#[test]
fn clicking_the_finished_row_expands_it_and_a_branch_chip_folds_its_children() {
    let (mut ui, mut ids, mut state) = team_ui();
    let fold = node_named(&ui, "Team fold 3 finished · task old0, task old1, task old2").unwrap();
    assert!(state.handle_team_click(&mut ui, &mut ids, fold));
    render_offscreen(&mut ui, 1420, 860, 1.0);
    let names = team_row_names(&ui);
    assert!(names.contains(&"Team row task old1".to_string()));
    assert!(names.contains(&"Team fold Hide 3 finished".to_string()));

    let chip = node_named(&ui, "Fold 3 under Neon QA").unwrap();
    assert!(state.handle_team_click(&mut ui, &mut ids, chip));
    render_offscreen(&mut ui, 1420, 860, 1.0);
    let names = team_row_names(&ui);
    assert!(!names.contains(&"Team row task h-run".to_string()));
    assert!(node_named(&ui, "Unfold 3 under Neon QA").is_some());
}

#[test]
fn a_team_that_is_idle_folds_to_its_header_and_the_header_opens_it() {
    let (snap, links) = team_snapshot();
    let mut snap = snap;
    for s in &mut snap.all_sessions {
        s.status = SessionStatus::Idle;
        s.pending_questions.clear();
        s.updated_at = s.updated_at.map(|t| t - chrono::Duration::hours(5));
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert!(team_row_names(&ui).is_empty());
    let hdr = node_named(&ui, "Expand team").expect("collapsed when nothing works");
    assert_eq!(ids.btn_toggle_subagents, Some(hdr));
}

#[test]
fn the_block_is_open_with_rows_while_anything_works_and_a_hand_chosen_fold_wins() {
    let (snap, links) = team_snapshot();
    let mut snap = snap;
    // Only the lead works: every child is idle and old, none asks anything.
    for s in snap.all_sessions.iter_mut().filter(|s| s.id != "lead") {
        s.status = SessionStatus::Idle;
        s.pending_questions.clear();
        s.updated_at = s.updated_at.map(|t| t - chrono::Duration::hours(5));
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert!(node_named(&ui, "Collapse team").is_some(), "open while one agent works");
    assert!(!team_row_names(&ui).is_empty());
    state.subagents_expanded = Some(false);
    redraw(&mut ui, &mut ids, &mut state);
    assert!(team_row_names(&ui).is_empty(), "a fold chosen by hand wins over the default");
}

#[test]
fn a_session_with_nobody_under_it_shows_no_team_block_and_no_team_section() {
    let (mut ui, mut ids, mut state) = team_ui();
    state.selected_session_id = Some("h-run".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert!(node_named(&ui, "Team panel").is_none());
    let team = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Team).unwrap();
    assert!(!ui.nodes[team.card].visible);
}

#[test]
fn inspector_team_section_sums_each_provider_and_names_who_needs_you() {
    let (ui, ids, _) = team_ui();
    let team = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Team).unwrap();
    assert_eq!(ui.nodes[team.summary].text(), "10 agents · 4 working");
    let texts = all_texts(&ui, ids.aux_team_body);
    assert!(texts.contains(&"1 needs you · Pick a local model".to_string()), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("of 5 · ")), "{texts:?}");
}

#[test]
fn every_section_folds_to_a_summary_and_defaults_to_team_and_tokens_open() {
    let (mut ui, mut ids, mut state) = team_ui();
    let summary = |ui: &Ui, ids: &Ids, k: AuxSection| ui.nodes[ids.aux_sections.iter().find(|s| s.kind == k).unwrap().summary].text().to_string();
    assert_eq!(summary(&ui, &ids, AuxSection::Session), "2 turns · 1m 00s active");
    assert_eq!(summary(&ui, &ids, AuxSection::Notes), "empty");
    assert_eq!(summary(&ui, &ids, AuxSection::Artifacts), "0 images");
    assert_eq!(summary(&ui, &ids, AuxSection::Coordination), "lock free");
    assert!(summary(&ui, &ids, AuxSection::Tokens).ends_with("tok"));

    assert!(shown(&ui, ids.aux_team_body), "team open by default");
    assert!(shown(&ui, ids.aux_tok_in), "tokens open by default");
    assert!(!shown(&ui, ids.aux_notes_field), "notes closed by default");
    assert!(!shown(&ui, ids.aux_artifacts_grid));
    assert!(!shown(&ui, ids.aux_coord_body));
    assert!(!shown(&ui, ids.btn_pin_session));

    let notes = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Notes).unwrap().header;
    assert!(state.handle_team_click(&mut ui, &mut ids, notes));
    assert!(shown(&ui, ids.aux_notes_field));
    let tokens = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Tokens).unwrap().header;
    assert!(state.handle_team_click(&mut ui, &mut ids, tokens));
    assert!(!shown(&ui, ids.aux_tok_in));
    assert!(state.team.is_open(AuxSection::Notes) && !state.team.is_open(AuxSection::Tokens));
    render_offscreen(&mut ui, 1420, 860, 1.0);
}

#[test]
fn a_held_build_lock_names_its_holder_in_the_coordination_summary() {
    let (snap, links) = team_snapshot();
    let mut snap = snap;
    snap.build_lock = Some(hearth_core::BuildLock {
        holder: "forge-run".into(),
        provider: Some(Provider::Google),
        repo: "hearth".into(),
        command: "cargo test".into(),
        acquired_at: Utc::now(),
        pid: 1,
    });
    let (mut ui, mut ids, mut state) = build(snap);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert_eq!(ui.nodes[ids.aux_lock_badge].text(), "locked · forge-run");
}

/// Visible itself and through every ancestor.
fn shown(ui: &Ui, mut id: Id) -> bool {
    loop {
        if !ui.nodes[id].visible {
            return false;
        }
        match ui.nodes[id].parent {
            Some(p) => id = p,
            None => return true,
        }
    }
}

/// Writes the fixture's focus view to `HEARTH_TEAM_PNG` for a look by eye: `cargo test -- --ignored team_fixture`.
#[test]
#[ignore = "writes a screenshot when HEARTH_TEAM_PNG is set"]
fn team_fixture_screenshot() {
    let Ok(dest) = std::env::var("HEARTH_TEAM_PNG") else { return };
    let (mut ui, _, _) = team_ui();
    let (_ms, pixmap) = render_offscreen(&mut ui, 1420, 860, 1.0);
    crate::platform_os::write_png(std::path::Path::new(&dest), pixmap.width(), pixmap.height(), pixmap.data()).unwrap();
}
