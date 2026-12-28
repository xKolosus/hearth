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
    queued.tokens = hearth_core::TokenUsage::default();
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
fn team_block_lists_only_live_and_attention_rows_in_order_with_one_indent_per_depth() {
    let (ui, ids, _) = team_ui();
    assert_eq!(
        team_row_names(&ui),
        vec![
            "Team row task sonnet",
            "Team row Neon QA",
            "Team row task h-run",
            "Team row task h-queued",
            "Team row Pick a local model",
        ]
    );
    assert!(node_named(&ui, "Team row task h-done").is_none(), "completed rows never appear in the feed");
    assert!(
        !team_row_names(&ui).iter().any(|n| n.starts_with("Team fold ")),
        "finished fold rows never appear in the feed"
    );
    let indent = |name: &str| ui.nodes[ui.nodes[node_named(&ui, name).unwrap()].children[0]].rect.w;
    assert_eq!(indent("Team row Neon QA"), 34.0);
    assert_eq!(indent("Team row task h-run"), 58.0);
    assert_eq!(ids.subagent_open_buttons.len(), 5 + 9, "5 live feed rows + 9 inspector rows open their session");
    assert!(node_named(&ui, "Handed off from another session").is_some());
}

#[test]
fn team_header_counts_active_agents_and_needs_you_and_totals_each_provider() {
    let (ui, _, _) = team_ui();
    let hdr = node_named(&ui, "Collapse team").expect("expanded while agents are active");
    let texts = all_texts(&ui, hdr);
    assert!(texts.contains(&"Team".to_string()));
    assert!(texts.contains(&"5 active · 1 needs you".to_string()), "{texts:?}");
    assert!(texts.contains(&"free".to_string()), "a provider without quota says free");
}

#[test]
fn rows_say_what_each_agent_is_doing_and_the_question_row_asks_for_the_person() {
    let (ui, _, _) = team_ui();
    let row = |name: &str| all_texts(&ui, node_named(&ui, name).unwrap());
    assert!(row("Team row Pick a local model").contains(&"Needs you: two models fit in 8 GB".to_string()));
    assert!(row("Team row task h-queued").contains(&"Queued · not started".to_string()));
    assert!(row("Team row task sonnet").iter().any(|t| t.starts_with("Running command")));
    assert!(row("Team row Neon QA").contains(&"2".to_string()), "a parent shows how many live agents are under it");
    assert!(node_named(&ui, "Team row task h-done").is_none());
    assert!(node_named(&ui, "Inspector completed task h-done").is_some());
}

#[test]
fn clicking_a_branch_chip_folds_its_children() {
    let (mut ui, mut ids, mut state) = team_ui();
    assert!(!team_row_names(&ui).iter().any(|n| n.starts_with("Team fold ")));
    let chip = node_named(&ui, "Fold 2 under Neon QA").unwrap();
    assert!(state.handle_team_click(&mut ui, &mut ids, chip));
    render_offscreen(&mut ui, 1420, 860, 1.0);
    let names = team_row_names(&ui);
    assert!(!names.contains(&"Team row task h-run".to_string()));
    assert!(node_named(&ui, "Unfold 2 under Neon QA").is_some());
}

#[test]
fn when_all_subagents_are_completed_feed_hides_team_card_and_inspector_lists_them() {
    let (snap, links) = team_snapshot();
    let mut snap = snap;
    for s in &mut snap.all_sessions {
        s.status = SessionStatus::Idle;
        s.pending_questions.clear();
        s.turn_count = s.turn_count.max(1);
        s.updated_at = s.updated_at.map(|t| t - chrono::Duration::hours(5));
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert!(node_named(&ui, "Team panel").is_none(), "no Team card in feed when all subagents are completed");
    assert!(team_row_names(&ui).is_empty());
    assert_eq!(ids.btn_toggle_subagents, None);

    let team = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Team).unwrap();
    assert!(ui.nodes[team.card].visible, "Inspector TEAM stays visible for completed work");
    assert_eq!(ui.nodes[team.summary].text(), "9 completed");
    let completed_count = |ui: &Ui| {
        (0..ui.nodes.len())
            .filter(|&id| ui.nodes[id].visible && ui.name(id).is_some_and(|n| n.starts_with("Inspector completed ")))
            .count()
    };
    assert_eq!(completed_count(&ui), 6);
    let more = node_named(&ui, "+3 older completed").expect("toggle for remaining completed rows");
    assert!(state.handle_team_click(&mut ui, &mut ids, more));
    render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!(completed_count(&ui), 9);
    assert!(node_named(&ui, "Show fewer").is_some());
}

#[test]
fn the_block_is_open_with_rows_while_anything_works_and_a_hand_chosen_fold_wins() {
    let (snap, links) = team_snapshot();
    let mut snap = snap;
    for s in snap.all_sessions.iter_mut().filter(|s| s.id != "lead" && s.id != "sonnet") {
        s.status = SessionStatus::Idle;
        s.pending_questions.clear();
        s.turn_count = s.turn_count.max(1);
        s.updated_at = s.updated_at.map(|t| t - chrono::Duration::hours(5));
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    assert!(node_named(&ui, "Collapse team").is_some(), "open while one agent works");
    assert_eq!(team_row_names(&ui), vec!["Team row task sonnet"]);
    state.subagents_expanded = Some(false);
    redraw(&mut ui, &mut ids, &mut state);
    assert!(team_row_names(&ui).is_empty(), "a fold chosen by hand wins over the default");
    assert!(node_named(&ui, "Expand team").is_some());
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
fn inspector_team_section_sums_each_provider_names_who_needs_you_and_lists_all_rows() {
    let (ui, ids, _) = team_ui();
    let team = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Team).unwrap();
    assert_eq!(ui.nodes[team.summary].text(), "9 agents · 3 working", "the lead is not one of its own agents");
    let texts = all_texts(&ui, ids.aux_team_body);
    assert!(texts.contains(&"1 needs you · Pick a local model".to_string()), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("of 4 · ")), "{texts:?}");
    assert!(texts.contains(&"COMPLETED (4)".to_string()), "{texts:?}");
    assert!(node_named(&ui, "Inspector team task sonnet").is_some());
    assert!(node_named(&ui, "Inspector completed task h-done").is_some());
    assert!(node_named(&ui, "Inspector completed task old0").is_some());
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

fn ledger_run(session: &str, model: &str, ended: chrono::DateTime<chrono::Utc>, secs: f64) -> hearth_core::LedgerRun {
    hearth_core::LedgerRun {
        run_id: format!("run-{session}-{secs}"),
        timestamp: ended,
        provider: Provider::Google,
        session_id: session.into(),
        repo: "hearth".into(),
        tag: None,
        model: model.into(),
        prompt: "go".into(),
        response_preview: String::new(),
        status: "ok".into(),
        duration_secs: secs,
        tokens: hearth_core::TokenUsage::default(),
        images: Vec::new(),
        handoff_from: None,
        boxed: None,
    }
}

#[test]
fn a_team_row_names_the_route_and_the_model_it_runs() {
    let (mut snap, links) = team_snapshot();
    let now = chrono::Utc::now();
    // agy's transcript has not named its model yet: the row used to say only "Antigravity".
    snap.all_sessions.iter_mut().find(|s| s.id == "neon").unwrap().model = "Antigravity".into();
    snap.ledger_runs.push(ledger_run("neon", "claude-opus-5-5-high", now, 40.0));
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);
    let row = |name: &str| all_texts(&ui, node_named(&ui, name).unwrap());
    assert!(row("Team row Neon QA").contains(&"Antigravity · Claude Opus 5.5".to_string()), "{:?}", row("Team row Neon QA"));
    assert!(row("Team row task h-run").contains(&"Antigravity · Helium".to_string()), "{:?}", row("Team row task h-run"));
    assert!(row("Team row task sonnet").contains(&"Claude · Helium".to_string()));
    // The label is one ellipsized cell, so a long model name never pushes the row.
    let cell = (0..ui.nodes.len())
        .find(|&id| shown(&ui, id) && ui.nodes[id].text() == "Antigravity · Claude Opus 5.5")
        .expect("route cell");
    match &ui.nodes[cell].kind {
        Kind::Text(l) => assert_eq!(l.ellipsis, Ellipsis::End),
        _ => panic!("the route cell is a label"),
    }
}

#[test]
fn route_label_names_provider_then_model_and_falls_back_to_the_provider() {
    let now = chrono::Utc::now();
    let mut s = make_session("x", Provider::Google, "hearth", "claude-opus-5-5-high", "t", "m", SessionStatus::Idle, 5);
    assert_eq!(super::subagents::route_label(&s, &[]), "Antigravity · Claude Opus 5.5");
    s.model = "unknown".into();
    assert_eq!(super::subagents::route_label(&s, &[]), "Antigravity");
    let runs = [ledger_run("x", "Gemini 4 Neon (High)", now - chrono::Duration::hours(1), 3.0), ledger_run("x", "Claude Opus 5.5", now, 9.0)];
    assert_eq!(super::subagents::route_label(&s, &runs), "Antigravity · Claude Opus 5.5", "the latest run's model wins");
    let other = [ledger_run("y", "Claude Opus 5.5", now, 9.0)];
    assert_eq!(super::subagents::route_label(&s, &other), "Antigravity", "another session's runs never count");
    // Claude running Claude names the model once.
    let mut c = make_session("c", Provider::Anthropic, "hearth", "claude-opus-5-5", "t", "m", SessionStatus::Idle, 5);
    assert_eq!(super::subagents::route_label(&c, &[]), "Claude Opus 5.5");
    c.model = "Helium".into();
    assert_eq!(super::subagents::route_label(&c, &[]), "Claude · Helium", "another family keeps the provider");
}

/// At 1020 px with the Inspector open the feed is narrow: every Team row, its route, tokens and age cells
/// included, must end inside the card.
#[test]
fn the_team_card_fits_its_columns_at_1020_with_the_inspector_open() {
    let (mut snap, links) = team_snapshot();
    for s in snap.all_sessions.iter_mut() {
        s.tokens.input = 13_100_000;
        if s.id == "sonnet" {
            s.model = "claude-opus-5-5".into();
        }
    }
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1020.0, 640.0);
    assert!(state.show_aux_pane, "the Inspector is open");
    state.team.delegations = links;
    state.selected_session_id = Some("lead".into());
    state.selected_sig = 0;
    state.refresh_inspector(&mut ui, &mut ids);
    ui.layout();
    // The first pass measured a feed that had not been laid out yet; the resize path measures it again.
    state.selected_sig = 0;
    state.refresh_inspector(&mut ui, &mut ids);
    ui.layout();
    let card = node_named(&ui, "Team panel").expect("the Team card");
    let edge = ui.nodes[card].rect.right() - ui.nodes[card].style.pad[2];
    let mut rows = 0;
    for id in 0..ui.nodes.len() {
        let is_row = ui.name(id).is_some_and(|n| n.starts_with("Team row"));
        if !is_row || !shown(&ui, id) {
            continue;
        }
        rows += 1;
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let r = ui.nodes[n].rect;
            assert!(r.right() <= edge + 0.5, "{:?} ends at {} past the card's {edge}", ui.nodes[n].text(), r.right());
            stack.extend_from_slice(&ui.nodes[n].children);
        }
    }
    assert!(rows >= 3, "the card shows its rows: {rows}");
    let texts = all_texts(&ui, card);
    assert!(texts.iter().any(|t| t == "Claude Opus 5.5"), "Claude on Claude names the model once: {texts:?}");
    assert!(!texts.iter().any(|t| t.starts_with("Claude · Claude")));
}

#[test]
fn the_inspector_times_a_turn_by_hearths_run_when_the_transcript_saw_less_of_it() {
    let now = chrono::Utc::now();
    let mut s = make_session("t", Provider::Google, "hearth", "Claude Opus 5.5", "t", "m", SessionStatus::Idle, 0);
    s.updated_at = Some(now - chrono::Duration::seconds(3));
    s.last_turn_secs = Some(2.0);
    s.active_secs = 2.0;
    // The transcript stamped the first reply 2 s in; Hearth's run took 45 s and ended after the last step.
    let run = ledger_run("t", "Claude Opus 5.5", now, 45.0);
    assert_eq!(super::inspector::session_times(&s, std::slice::from_ref(&run)), (Some(45.0), 45.0));
    // A run that ended before the transcript's last step is an older turn: the last turn is the transcript's. It was
    // stopped, so the transcript knows nothing of its time.
    let old = ledger_run("t", "Claude Opus 5.5", now - chrono::Duration::minutes(10), 45.0);
    assert_eq!(super::inspector::session_times(&s, &[old]), (Some(2.0), 45.0));
    // A transcript that saw the whole turn keeps its own figure.
    s.last_turn_secs = Some(50.0);
    s.active_secs = 80.0;
    assert_eq!(super::inspector::session_times(&s, &[run]), (Some(50.0), 80.0));
}

#[test]
fn the_board_times_a_turn_by_the_same_rule_as_the_inspector() {
    let now = chrono::Utc::now();
    let mut snap = multi_repo_snapshot();
    let mut s = make_session("board-t", Provider::Google, "hearth", "Claude Opus 5.5", "Timed", "m", SessionStatus::Idle, 0);
    s.updated_at = Some(now - chrono::Duration::seconds(3));
    s.last_turn_secs = Some(2.0);
    snap.all_sessions.insert(0, s);
    snap.ledger_runs.push(ledger_run("board-t", "Claude Opus 5.5", now, 45.0));
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
    let want = format!("{} · ", hearth_core::format_duration(45.0));
    let texts: Vec<String> = (0..ui.nodes.len())
        .filter(|&id| ui.nodes[id].visible)
        .map(|id| ui.nodes[id].text().to_string())
        .collect();
    assert!(texts.iter().any(|t| t.starts_with(&want)), "the Board shows Hearth's 45 s run, as the Inspector does");
    assert!(!texts.iter().any(|t| t.starts_with(&format!("{} · ", hearth_core::format_duration(2.0)))));
}

#[test]
fn every_team_gauge_says_what_is_left_as_the_titlebar_does() {
    let bucket = |provider, window: &str, left: f64| hearth_core::QuotaBucket {
        provider,
        group: "g".into(),
        id: format!("q-{window}"),
        name: format!("{window} limit"),
        window: window.into(),
        remaining_fraction: left,
        reset_time: None,
        description: None,
    };
    for provider in [Provider::Anthropic, Provider::Google] {
        let q = super::team_inspector::team_quota(&[bucket(provider, "5h", 0.62), bucket(provider, "weekly", 0.10)], provider).unwrap();
        assert_eq!((q.label.as_str(), q.left), ("Wk 10%", 0.10), "the tightest window, left and not used");
    }
}

#[test]
fn a_providers_line_keeps_its_last_word_inside_however_big_its_counts() {
    let (mut ui, mut ids, mut state) = team_ui();
    let mut snap = state.snapshot.clone();
    for s in &mut snap.all_sessions {
        s.tokens.cache_read = 1_454_500_000;
    }
    snap.quota = [(Provider::Anthropic, "weekly", 0.96), (Provider::Google, "5h", 0.45)]
        .map(|(provider, window, left)| hearth_core::QuotaBucket {
            provider,
            group: "g".into(),
            id: format!("q-{window}"),
            name: format!("{window} limit"),
            window: window.into(),
            remaining_fraction: left,
            reset_time: None,
            description: None,
        })
        .to_vec();
    state.apply_snapshot(&mut ui, &mut ids, snap);
    redraw(&mut ui, &mut ids, &mut state);
    let body = ui.nodes[ids.aux_team_body].rect;
    let quota: Vec<Id> = ui.nodes[ids.aux_team_body].children.iter().filter_map(|&row| ui.nodes[row].children.last().copied()).collect();
    let quota: Vec<Id> = quota.into_iter().filter(|&id| ui.nodes[id].text().starts_with("Wk ") || ui.nodes[id].text().starts_with("5h ")).collect();
    assert_eq!(quota.len(), 2, "a line for each provider with a limit");
    for id in quota {
        assert!(ui.nodes[id].rect.right() <= body.right() + 0.5, "{} ends at {} of {}", ui.nodes[id].text(), ui.nodes[id].rect.right(), body.right());
    }
}

#[test]
fn team_and_inspector_rows_show_short_name_or_first_sentence() {
    let png = std::env::temp_dir().join("hearth_desktop_test_team_titles.png");
    let mut snap = sample_snapshot(png);
    snap.build_lock = None;
    let lead = make_session("lead", Provider::Anthropic, "hearth", "Claude Opus", "Hearth lead", "hello", SessionStatus::Answering, 5);

    let mut prompt_sub = make_session(
        "prompt",
        Provider::Anthropic,
        "hearth",
        "Helium",
        "[sub] Fix spacing in chat.rs. Also audit sidebar.rs.\nIgnore this second line.",
        "working",
        SessionStatus::ToolUse("Edit".into()),
        10,
    );
    prompt_sub.parent_session_id = Some("lead".into());
    prompt_sub.is_subagent = true;
    prompt_sub.pending_questions = vec![QuestionPrompt { question: "keep padding?".into(), options: vec![], is_multi_select: false }];

    let mut custom_sub = sub("custom", Provider::Anthropic, "lead", SessionStatus::Answering, 15);
    custom_sub.title = "Long raw prompt that should not show. Extra sentence.".into();
    custom_sub.custom_title = Some("Short custom name".into());

    let mut live_sub = sub("live", Provider::Google, "lead", SessionStatus::Answering, 20);
    live_sub.title = "Another raw prompt. Extra sentence.".into();
    live_sub.live = Some(hearth_core::LiveState {
        status: hearth_core::LiveStatus::Busy,
        since: None,
        name: Some("Live\nhelper".into()),
        asks: false,
    });

    let mut done_sub = make_session(
        "done",
        Provider::Anthropic,
        "hearth",
        "Helium",
        "[sub] Review model.rs! Check tests too.\nSecond line.",
        "done",
        SessionStatus::Idle,
        3600,
    );
    done_sub.parent_session_id = Some("lead".into());
    done_sub.is_subagent = true;

    snap.all_sessions = vec![lead, prompt_sub, custom_sub, live_sub, done_sub];
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.selected_session_id = Some("lead".into());
    redraw(&mut ui, &mut ids, &mut state);

    let names = team_row_names(&ui);
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&"Team row Fix spacing in chat.rs.".to_string()), "{names:?}");
    assert!(names.contains(&"Team row Short custom name".to_string()), "{names:?}");
    assert!(names.contains(&"Team row Live helper".to_string()), "{names:?}");
    assert!(node_named(&ui, "Inspector team Fix spacing in chat.rs.").is_some());
    assert!(node_named(&ui, "Inspector team Short custom name").is_some());
    assert!(node_named(&ui, "Inspector team Live helper").is_some());
    assert!(node_named(&ui, "Inspector completed Review model.rs!").is_some());
    let team_texts = all_texts(&ui, ids.aux_team_body);
    assert!(team_texts.contains(&"1 needs you · Fix spacing in chat.rs.".to_string()), "{team_texts:?}");
}
