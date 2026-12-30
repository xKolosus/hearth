use super::*;
use super::tests_fixtures::*;
use chrono::Duration;
use hearth_core::MessagePreview;

#[test]
fn live_search_filters_the_list_and_clears_cleanly() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    // Default ByRepo folds scratch-tmp until "Show Scratch / Other" is toggled (3 primary sessions shown)
    assert_eq!(ids.thread_rows.len(), 3);
    assert!(!ui.nodes[ids.btn_search_clear].visible);

    // Filter Focus sidebar threads
    state.set_search_query(&mut ui, &mut ids, "parrots".into());
    assert!(ui.nodes[ids.btn_search_clear].visible);
    assert_eq!(ids.thread_rows.len(), 2);

    for (words, found) in [("gemini 3", "agy-lore-0002"), ("wind shader", "claude-parrots-0003"), ("bm25", "agy-lore-0002")] {
        state.set_search_query(&mut ui, &mut ids, words.into());
        assert_eq!(ids.thread_rows.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(), [found], "{words}");
    }

    // Clear restores all sessions and hides Clear button
    state.set_search_query(&mut ui, &mut ids, String::new());
    assert!(!ui.nodes[ids.btn_search_clear].visible);
    assert_eq!(ids.thread_rows.len(), 3);
}

#[test]
fn active_only_toggle_filters_and_restores_sessions() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert_eq!(state.show, SessionShow::Recent);
    assert_eq!(ids.thread_rows.len(), 3);

    state.set_show(&mut ui, &mut ids, SessionShow::Working);
    assert_eq!(ids.thread_rows.len(), 2);

    let rows: Vec<&str> = ids.thread_rows.iter().map(|r| r.2.as_str()).collect();
    assert!(rows.contains(&"agy-parrots-0001") && rows.contains(&"claude-parrots-0003"));

    state.set_show(&mut ui, &mut ids, SessionShow::Recent);
    assert_eq!(ids.thread_rows.len(), 3);
}

#[test]
fn a_new_session_offers_no_queue() {
    let (mut ui, ids, mut state) = build(multi_repo_snapshot());
    state.sync_draft_provider_ui(&mut ui, &ids);
    assert_eq!(ui.nodes[ids.btn_queue].visible, state.selected_session().is_some());
    state.selected_session_id = None;
    state.sync_draft_provider_ui(&mut ui, &ids);
    assert!(!ui.nodes[ids.btn_queue].visible && ui.nodes[ids.btn_send].visible);
}

#[test]
fn repo_filter_and_other_repos_grouping_toggle() {
    assert!(!is_other_repo("parrots"));
    assert!(!is_other_repo("lore"));
    assert!(is_other_repo("scratch-tmp"));
    assert!(is_other_repo("local_test"));
    assert!(is_other_repo("downloads"));
    assert!(is_other_repo("ask"));
    assert!(is_other_repo("(unassigned)"));

    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert!(!state.show_other_repos);
    assert!(ui.nodes[ids.btn_toggle_other_repos].visible);
    assert_eq!(ids.repo_buttons.len(), 3);
    assert!(ui.nodes[ids.btn_toggle_other_repos]
        .text()
        .contains("Show Scratch / Other (2)"));

    state.toggle_show_other_repos(&mut ui, &mut ids);
    assert!(state.show_other_repos);
    assert_eq!(ids.repo_buttons.len(), 5);
    assert!(ui.nodes[ids.btn_toggle_other_repos]
        .text()
        .contains("Hide Scratch / Other (2)"));

    state.set_repo_filter(&mut ui, &mut ids, Some("parrots".into()));
    assert_eq!(state.filtered_sessions().len(), 2);
    // ByRepo keeps all repos visible so you can switch workspaces in one click.
    assert_eq!(ids.repo_buttons.len(), 5);
    assert_eq!(ids.thread_rows.len(), 4);

    state.set_repo_filter(&mut ui, &mut ids, None);
    assert_eq!(state.filtered_sessions().len(), 4);
    assert_eq!(ids.thread_rows.len(), 4);
}

#[test]
fn by_repo_keeps_other_repos_visible_collapse_works_and_clicking_session_focuses() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());

    // Filtering by "parrots" filters the Gallery while keeping "lore" in the sidebar tree.
    state.set_repo_filter(&mut ui, &mut ids, Some("parrots".into()));
    assert_eq!(state.filtered_sessions().len(), 2);
    assert!(ids
        .repo_buttons
        .iter()
        .any(|(_, r)| r.as_deref() == Some("lore")));
    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);

    // Clicking a session while in the Gallery switches cleanly to Focus.
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert_eq!(state.view, ViewMode::Focus);
    assert_eq!(state.selected_session_id.as_deref(), Some("agy-lore-0002"));

    // Collapsing a project hides its sessions even while one is selected; those at work stay above the projects.
    let shown = |ids: &Ids, id: &str| ids.thread_rows.iter().any(|r| r.2 == id);
    assert!(shown(&ids, "agy-lore-0002"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, "lore");
    assert!(state.collapsed_repos.contains("lore"));
    assert!(!shown(&ids, "agy-lore-0002"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, "parrots");
    assert!(shown(&ids, "agy-parrots-0001") && shown(&ids, "claude-parrots-0003"));

    // Toggling again re-expands it.
    state.toggle_repo_collapsed(&mut ui, &mut ids, "lore");
    assert!(!state.collapsed_repos.contains("lore"));
    assert!(shown(&ids, "agy-lore-0002"));

    // Selecting a session in a collapsed repo reopens that repo so its row shows.
    state.toggle_repo_collapsed(&mut ui, &mut ids, "lore");
    assert!(!shown(&ids, "agy-lore-0002"));
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert!(!state.collapsed_repos.contains("lore"));
    assert!(shown(&ids, "agy-lore-0002"));
}

#[test]
fn selecting_session_updates_inspector_target_and_handoff_label() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());

    // Select Google session -> Handoff targets Claude
    state.select_session(&mut ui, &mut ids, "agy-parrots-0001".into());
    assert_eq!(state.selected_session_id.as_deref(), Some("agy-parrots-0001"));
    assert!(ui.nodes[ids.btn_handoff].text().contains("Hand off → Claude"));
    let target_g = ui.nodes[ids.insp_target_label].text().to_string();
    assert!(target_g.contains("parrots"), "got {target_g}");
    assert!(!target_g.contains("Gemini"), "its model stands in the picker beside it: got {target_g}");
    assert!(ui.nodes[ids.insp_meta].text().contains("Gemini 4 Neon"));

    // Select Anthropic session -> Handoff targets Gemini
    state.select_session(&mut ui, &mut ids, "claude-parrots-0003".into());
    assert_eq!(state.selected_session_id.as_deref(), Some("claude-parrots-0003"));
    assert!(ui.nodes[ids.btn_handoff].text().contains("Hand off → Gemini"));
    let target_a = ui.nodes[ids.insp_target_label].text().to_string();
    assert!(target_a.contains("parrots"), "got {target_a}");
    assert!(ui.nodes[ids.insp_meta].text().contains("Claude Opus 4.6"), "the model's name, not its id");

    // Clear selection -> fallback target & handoff label
    state.selected_session_id = None;
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(ui.nodes[ids.btn_handoff].text().contains("Hand off →"));
    assert!(ui.nodes[ids.insp_target_label]
        .text()
        .starts_with("Starting new session in "));
}

#[test]
fn api_chat_providers_need_no_folder_and_worktrees_resolve_to_main_project() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.selected_session_id = None;
    state.selected_repo = None;
    state.draft_provider = Provider::OpenRouter;
    state.sync_draft_provider_ui(&mut ui, &mut ids);
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(!state.needs_folder());
    assert_eq!(state.active_repo_for_new_session(), ("general".to_string(), None));
    assert_eq!(ui.nodes[ids.insp_target_label].text(), "New chat with OpenRouter");
    assert_eq!(ui.nodes[ids.insp_repo_badge].text(), "General chat");
    assert!(!ui.nodes[ids.btn_folder].visible);
    assert!(!ui.nodes[ids.btn_own_worktree].visible);

    // Starting a local-agent session from a git worktree resolves back to its main repository, not the worktree name.
    let root = std::env::temp_dir().join(format!("hearth-wt-nav-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let main_repo = root.join("parrots");
    let wt = root.join("env2-a6ec60");
    std::fs::create_dir_all(&main_repo).unwrap();
    let g = |args: &[&str]| hearth_core::git::git(&main_repo, args).unwrap();
    g(&["init", "-q", "-b", "main"]);
    g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
    g(&["worktree", "add", "-q", "-b", "claude/env2", wt.to_str().unwrap()]);
    state.draft_provider = Provider::Anthropic;
    state.draft_folder = Some(wt);
    let (repo_name, dir) = state.active_repo_for_new_session();
    assert_eq!(repo_name, "parrots");
    assert_eq!(
        dir.as_deref().map(hearth_core::path_key::canonical_path),
        Some(hearth_core::path_key::canonical_path(&main_repo))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn each_turn_shows_its_own_model_when_the_model_changed_mid_session() {
    let root = std::env::temp_dir().join(format!("hearth-multi-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let transcript = root.join("openrouter-multi.jsonl");
    let lines = [
        r#"{"role":"user","content":"hola","timestamp":"2026-12-30T14:29:08Z","model":"deepseek/deepseek-v4.1-flash","repo":"general"}"#,
        r#"{"role":"error","content":"OpenRouter says: credit needed (error 402)","timestamp":"2026-12-30T14:29:09Z","repo":"general"}"#,
        r#"{"role":"user","content":"2+3?","timestamp":"2026-12-30T14:32:15Z","model":"recursive/flint-v1.1:free","repo":"general"}"#,
        r#"{"role":"assistant","content":"2+3=5","timestamp":"2026-12-30T14:32:22Z","model":"recursive/flint-v1.1:free","repo":"general"}"#,
        r#"{"role":"user","content":"hola","timestamp":"2026-12-30T14:38:22Z","model":"nvidia/nemotron-3.5-super-vl:free","repo":"general"}"#,
        r#"{"role":"assistant","content":"Hola!","timestamp":"2026-12-30T14:38:24Z","model":"nvidia/nemotron-3.5-super-vl:free","repo":"general"}"#,
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();

    let mut snap = multi_repo_snapshot();
    let mut sess = make_session(
        "openrouter-multi",
        Provider::OpenRouter,
        "general",
        "nvidia/nemotron-3.5-super-vl:free",
        "hola",
        "Hola!",
        SessionStatus::Idle,
        1,
    );
    sess.source_path = Some(transcript.clone());
    snap.all_sessions.push(sess);

    let (mut ui, mut ids, mut state) = build(snap);
    state.thumb_sync_mode = true;
    state.select_session(&mut ui, &mut ids, "openrouter-multi".into());

    fn collect_texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
        let t = ui.nodes[id].text();
        if !t.is_empty() {
            out.push(t.to_string());
        }
        for &c in &ui.nodes[id].children {
            collect_texts(ui, c, out);
        }
    }
    let mut texts = Vec::new();
    collect_texts(&ui, ids.insp_messages_list, &mut texts);
    assert!(texts.iter().any(|t| t.contains("deepseek-v4.1-flash") && t.contains("did not answer")), "expected failed turn to name deepseek: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("flint-v1.1")), "expected earlier reply to keep flint model: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("nemotron-3.5-super-vl")), "expected latest reply to name nemotron: {texts:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cross_project_agent_mail_renders_inline_with_peer_jump_and_in_chat_view() {
    let root = std::env::temp_dir().join(format!("hearth-cross-mail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let paths = hearth_core::HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("hearth"),
        code_roots: Vec::new(),
    };
    let db = hearth_core::HearthDb::open(&paths).unwrap();
    let now = chrono::Utc::now();

    // Session A in "hearth" sends a cross-project message to Session B in "hyperpane", and B replies back.
    db.send_agent_message_as(
        hearth_core::mailbox::NewMessage {
            from_provider: Some(Provider::Anthropic),
            from_session_id: Some("claude-hearth-1".into()),
            to_provider: Some(Provider::Google),
            to_session_id: "agy-hyperpane-1".into(),
            repo: Some("hyperpane".into()),
            body: "Pin moved to 39b9b09e, CI green?".into(),
            needs_action: Default::default(),
        },
        hearth_core::mailbox::SenderCheck::Checked,
        now - chrono::Duration::seconds(20),
    )
    .unwrap();
    db.send_agent_message_as(
        hearth_core::mailbox::NewMessage {
            from_provider: Some(Provider::Google),
            from_session_id: Some("agy-hyperpane-1".into()),
            to_provider: Some(Provider::Anthropic),
            to_session_id: "claude-hearth-1".into(),
            repo: Some("hearth".into()),
            body: "All 4 checks passed on dc0645cb.".into(),
            needs_action: Default::default(),
        },
        hearth_core::mailbox::SenderCheck::Checked,
        now - chrono::Duration::seconds(10),
    )
    .unwrap();

    let mut snap = multi_repo_snapshot();
    let s_hearth = make_session("claude-hearth-1", Provider::Anthropic, "hearth", "claude-sonnet-4-6", "Ship v0.1.0", "Working on it", SessionStatus::Idle, 1);
    let s_hp = make_session("agy-hyperpane-1", Provider::Google, "hyperpane", "Gemini 4 Neon", "Check CI", "Checking CI", SessionStatus::Idle, 1);
    snap.all_sessions.push(s_hearth);
    snap.all_sessions.push(s_hp);

    let (mut ui, mut ids, mut state) = build(snap);
    state.chat.db = Some(hearth_core::HearthDb::open(&paths).unwrap());
    state.agent_mail = db.recent_agent_mail(now - chrono::Duration::hours(1), 50).unwrap();
    state.select_session(&mut ui, &mut ids, "claude-hearth-1".into());

    fn collect_texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
        let t = ui.nodes[id].text();
        if !t.is_empty() {
            out.push(t.to_string());
        }
        for &c in &ui.nodes[id].children {
            collect_texts(ui, c, out);
        }
    }
    let mut texts = Vec::new();
    collect_texts(&ui, ids.insp_messages_list, &mut texts);
    assert!(texts.iter().any(|t| t.contains("Pin moved to 39b9b09e")), "missing outgoing cross-project mail: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("All 4 checks passed on dc0645cb")), "missing incoming cross-project reply: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("hyperpane")), "peer project name should be shown: {texts:?}");
    // Peer link buttons point straight to hyperpane's session.
    assert!(ids.mail_session_buttons.iter().any(|(_, sid)| sid == "agy-hyperpane-1"), "expected clickable jump to hyperpane session");

    // Switching to hyperpane's session shows the reverse perspective and clickable link back to hearth.
    state.select_session(&mut ui, &mut ids, "agy-hyperpane-1".into());
    texts.clear();
    collect_texts(&ui, ids.insp_messages_list, &mut texts);
    assert!(texts.iter().any(|t| t.contains("Pin moved to 39b9b09e")), "missing incoming mail on hyperpane side: {texts:?}");
    assert!(ids.mail_session_buttons.iter().any(|(_, sid)| sid == "claude-hearth-1"), "expected clickable jump back to hearth session");

    // Agent Chat view also lists the cross-project conversation cleanly.
    state.switch_view(&mut ui, &mut ids, ViewMode::Chat);
    let mut chat_texts = Vec::new();
    collect_texts(&ui, ids.chat.log, &mut chat_texts);
    assert!(chat_texts.iter().any(|t| t.contains("Pin moved to 39b9b09e") || t.contains("All 4 checks passed")), "expected cross-project thread in Agent Chat: {chat_texts:?}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn jump_to_most_urgent_opens_the_live_session_and_leaves_the_repo_filter() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert_eq!(ui.nodes[ids.titlebar.running_text].text(), "2 running");

    state.set_repo_filter(&mut ui, &mut ids, Some("lore".into()));
    let jumped = state.jump_to_most_urgent(&mut ui, &mut ids);
    assert_eq!(jumped.as_deref(), Some("claude-parrots-0003"));
    assert_eq!(state.selected_session_id.as_deref(), Some("claude-parrots-0003"));
    assert!(state.selected_repo.is_none());
    assert_eq!(state.view, ViewMode::Focus);

    let mut calm = multi_repo_snapshot();
    for s in &mut calm.all_sessions {
        s.status = SessionStatus::Idle;
    }
    calm.overlaps.clear();
    state.apply_snapshot(&mut ui, &mut ids, calm);
    assert!(!ui.nodes[ids.titlebar.running_chip].visible);
}

#[test]

fn subagents_hidden_by_default_and_toggle_restores_them() {
    let mut snap = multi_repo_snapshot();
    let mut sub = make_session(
        "agy-sub-9999",
        Provider::Google,
        "parrots",
        "Gemini 4 Neon",
        "[sub] Inspect hyperpane timer",
        "Found set_timer",
        SessionStatus::Idle,
        45,
    );
    sub.is_subagent = true;
    snap.all_sessions.push(sub.clone());
    snap.repos[0].google_sessions.push(sub);

    let (mut ui, mut ids, mut state) = build(snap);
    // 3 primary main sessions visible (scratch-tmp folded); 1 subagent hidden
    assert_eq!(ids.thread_rows.len(), 3);

    // Reading it lists it, and leaving it takes it out again.
    state.open_session_in_focus(&mut ui, &mut ids, "agy-sub-9999".into());
    assert_eq!(ids.thread_rows.len(), 4);
    state.open_session_in_focus(&mut ui, &mut ids, "claude-parrots-0003".into());
    assert_eq!(ids.thread_rows.len(), 3);
}

#[test]
fn select_session_updates_sidebar_rows_in_place_without_rebuilding() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let before_ids: Vec<(Id, Id, String)> = ids.thread_rows.clone();
    assert_eq!(before_ids.len(), 3);

    // Select another thread already visible in the sidebar
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert_eq!(
        ids.thread_rows, before_ids,
        "select_session should mutate existing row IDs in-place instead of rebuilding"
    );
    let prev_row = before_ids.iter().find(|(_, _, id)| id == "agy-parrots-0001").unwrap();
    let next_row = before_ids.iter().find(|(_, _, id)| id == "agy-lore-0002").unwrap();
    assert_eq!(ui.nodes[prev_row.0].style.fill, Some(Color::TRANSPARENT));
    assert_eq!(
        ui.nodes[next_row.0].style.fill,
        Some(state.palette.selection)
    );
}

#[test]
fn unified_sidebar_switches_between_by_repo_and_inbox_without_duplicates() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert_eq!(state.sidebar_grouping, SidebarGrouping::ByRepo);
    // Zero duplicate session IDs in ByRepo mode + per-repo `+` quick buttons present
    let unique_repo: HashSet<&str> = ids.thread_rows.iter().map(|(_, _, id)| id.as_str()).collect();
    assert_eq!(unique_repo.len(), ids.thread_rows.len());
    assert!(!ids.repo_new_buttons.is_empty());

    // Switch to T3 Code Inbox mode -> all 4 filtered sessions shown flat, zero duplicates
    state.set_sidebar_grouping(&mut ui, &mut ids, SidebarGrouping::Inbox);
    assert_eq!(state.sidebar_grouping, SidebarGrouping::Inbox);
    assert_eq!(ids.thread_rows.len(), 4);
    let unique_inbox: HashSet<&str> = ids.thread_rows.iter().map(|(_, _, id)| id.as_str()).collect();
    assert_eq!(unique_inbox.len(), 4);
}

#[test]
fn the_running_chip_keeps_counting_the_session_in_view() {
    let mut snap = multi_repo_snapshot();
    // Make only agy-parrots-0001 active
    for s in &mut snap.all_sessions {
        if s.id != "agy-parrots-0001" {
            s.status = SessionStatus::Idle;
        }
    }
    let (mut ui, mut ids, mut state) = build(snap);
    assert_eq!(state.selected_session_id.as_deref(), Some("agy-parrots-0001"));
    // Unlike the old triage strip, the chip is telemetry: it stays while its only session is in view.
    assert!(ui.nodes[ids.titlebar.running_chip].visible);
    assert_eq!(ui.nodes[ids.titlebar.running_text].text(), "1 running");
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert!(ui.nodes[ids.titlebar.running_chip].visible);
}

#[test]
fn async_thumbnail_worker_decodes_and_drains_without_blocking_ui() {
    let png = std::env::temp_dir().join("hearth_desktop_test_async_thumb.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, ids, mut state) = build_with_config(
        sample_snapshot(png.clone()),
        HearthConfig::default(),
        SystemDiagnostics::default(),
        false,
    );
    assert!(state.has_pending_thumbnails());

    // Wait up to 2 seconds for background worker to decode the tiny PNG
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    let mut drained = false;
    while Instant::now() < deadline {
        if state.drain_thumbnails(&mut ui, &ids) && !state.has_pending_thumbnails() {
            drained = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(drained, "background thumbnail worker should finish within 2s");
    assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

    let _ = std::fs::remove_file(png);
}

#[test]
fn bounded_sliding_window_history_pages_evicts_and_drops_on_session_switch() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!(
        "hearth_desktop_hist_window_{}.jsonl",
        std::process::id()
    ));
    {
        let mut f = std::fs::File::create(&path).expect("create temp transcript");
        for i in 0..80usize {
            writeln!(
                f,
                r#"{{"index":{},"type":"USER_INPUT","status":"DONE","created_at":"2026-12-12T10:00:00Z","content":"<USER_REQUEST>\nPrompt #{i:03}\n</USER_REQUEST>"}}"#,
                i * 2
            )
            .unwrap();
            writeln!(
                f,
                r#"{{"index":{},"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-12T10:00:02Z","tool_calls":[{{"name":"Bash"}}],"content":"Answer #{i:03}"}}"#,
                i * 2 + 1
            )
            .unwrap();
        }
    }

    let mut snap = multi_repo_snapshot();
    snap.all_sessions[0].source_path = Some(path.clone());
    let (mut ui, mut ids, mut state) = build(snap);

    // Initial load: latest page (~30 messages), has_older = true, has_newer = false
    let hist = state.active_history.as_ref().expect("history initialized");
    assert!(hist.messages.len() >= HISTORY_PAGE_SIZE && hist.messages.len() <= HISTORY_WINDOW_MAX);
    assert!(hist.has_older);
    assert!(!hist.has_newer);
    assert!(ids.btn_hist_older.is_some());
    assert!(ids.btn_hist_newer.is_none());

    // Page older 3 times -> sliding window MUST remain strictly <= HISTORY_WINDOW_MAX
    // and evict the newest tail (setting has_newer = true)
    state.load_older_history(&mut ui, &mut ids);
    state.load_older_history(&mut ui, &mut ids);
    state.load_older_history(&mut ui, &mut ids);
    let hist = state.active_history.as_ref().unwrap();
    assert!(
        hist.messages.len() <= HISTORY_WINDOW_MAX,
        "window must stay bounded <= {HISTORY_WINDOW_MAX}, got {}",
        hist.messages.len()
    );
    assert!(hist.has_newer, "evicting newest tail should expose Load newer");
    assert!(ids.btn_hist_newer.is_some());
    assert!(ids.btn_hist_latest.is_some());

    // Jump to start reaches byte 0
    state.load_oldest_history(&mut ui, &mut ids);
    let hist = state.active_history.as_ref().unwrap();
    assert_eq!(hist.start_offset, 0);
    assert!(!hist.has_older);
    assert!(hist.has_newer);
    assert!(hist.messages[0].text.contains("Prompt #000"));

    // Toggle tools off filters out tool messages cleanly
    state.toggle_history_tools(&mut ui, &mut ids);
    assert!(!state.show_history_tools);
    let hist = state.active_history.as_ref().unwrap();
    assert!(hist.messages.iter().all(|m| m.role != "tool"));

    // Jump back to latest restores live tail
    state.load_latest_history(&mut ui, &mut ids);
    let hist = state.active_history.as_ref().unwrap();
    assert!(!hist.has_newer);
    assert!(hist.messages.last().unwrap().text.contains("Answer #079"));

    // Switching to a session without source_path immediately drops the history buffer
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert!(state.active_history.is_none());

    let _ = std::fs::remove_file(path);
}

#[test]
fn the_open_session_stays_when_a_new_list_leaves_it_out() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let open = "claude-parrots-0003";
    state.select_session(&mut ui, &mut ids, open.into());
    state.keep_drafts(&mut ui, &mut ids);
    ui.set_field_text(ids.composer, "half a sentence");
    let without = || {
        let mut snap = multi_repo_snapshot();
        snap.all_sessions.retain(|s| s.id != open);
        snap
    };
    let says_gone = |ui: &Ui| (0..ui.nodes.len()).any(|n| ui.nodes[n].text().starts_with("This conversation is no longer on this PC"));
    for _ in 0..2 {
        state.apply_snapshot(&mut ui, &mut ids, without());
        state.keep_drafts(&mut ui, &mut ids);
        assert_eq!(state.selected_session().map(|s| s.id.as_str()), Some(open));
        assert_eq!(ui.field_text(ids.composer), "half a sentence");
        assert_eq!(ui.nodes[ids.insp_model].text(), "Fix wind shader");
        assert!(!says_gone(&ui));
    }
    // Its file is gone: it says so, and stays.
    let s = state.snapshot.all_sessions.iter_mut().find(|s| s.id == open).unwrap();
    s.source_path = Some(std::env::temp_dir().join("hearth-no-such-transcript.jsonl"));
    state.selected_sig = 0;
    state.apply_snapshot(&mut ui, &mut ids, without());
    assert!(says_gone(&ui) && state.selected_session().is_some());
    // Another one opened by the person: the old one goes from the list.
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    state.apply_snapshot(&mut ui, &mut ids, without());
    assert!(state.snapshot.find_session(open).is_none() && !ui.nodes[ui.nodes[ids.elsewhere.go].parent.unwrap()].visible);
}

/// Someone reads further up while the agent writes its next lines.
#[test]
fn what_is_read_further_up_stays_while_the_agent_works() {
    let path = std::env::temp_dir().join(format!("hearth-reading-{}.jsonl", std::process::id()));
    let line = |i: usize| {
        let text = "A line of the conversation. ".repeat(12);
        format!(r#"{{"type":"user","sessionId":"r","timestamp":"2026-12-12T10:{:02}:{:02}Z","message":{{"role":"user","content":"Number {i:03}. {text}"}}}}"#, i / 60, i % 60) + "\n"
    };
    std::fs::write(&path, (0..80).map(line).collect::<String>()).unwrap();
    let grow = |i: usize| std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(&path).unwrap(), line(i).as_bytes()).unwrap();
    let snap = || {
        let mut snap = multi_repo_snapshot();
        snap.all_sessions.iter_mut().find(|s| s.id == "claude-parrots-0003").unwrap().source_path = Some(path.clone());
        snap
    };
    let (mut ui, mut ids, mut state) = build(snap());
    ui.size = (1420.0, 860.0);
    state.select_session(&mut ui, &mut ids, "claude-parrots-0003".into());
    let list = ids.insp_messages_list;
    // What the reader has at the top of the page.
    let seen = |ui: &mut Ui, state: &RelayUiState| {
        ui.layout();
        let top = ui.nodes[list].rect.y;
        let item = state.feed_items.iter().position(|&id| ui.nodes[id].rect.bottom() > top).unwrap();
        (state.active_history.as_ref().unwrap().messages[0].text.clone(), item, (ui.nodes[state.feed_items[item]].rect.y - top).round())
    };
    for older in [false, true] {
        if older {
            state.load_older_history(&mut ui, &mut ids);
        }
        ui.layout();
        set_list_scroll(&mut ui, list, 300.0);
        let before = seen(&mut ui, &state);
        for i in 0..3 {
            grow(80 + i + if older { 3 } else { 0 });
            state.apply_snapshot(&mut ui, &mut ids, snap());
            assert_eq!(seen(&mut ui, &state), before, "older pages: {older}, new line {i}");
        }
    }
    // Back at the end, the next lines show by themselves again.
    state.show_newest(&mut ui, &mut ids);
    ui.layout();
    grow(90);
    state.apply_snapshot(&mut ui, &mut ids, snap());
    let shown = state.active_history.as_ref().unwrap();
    assert!(!shown.has_newer && shown.messages.last().unwrap().text.starts_with("Number 090"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn queued_messages_support_enqueue_edit_send_now_and_attachments() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert!(!ui.nodes[ids.queue_tray].visible);

    let att = PathBuf::from(r"D:\code\hearth\assets\hearth-icon.png");
    let q1 = state.enqueue_message(
        &mut ui,
        &mut ids,
        Provider::Google,
        Some("agy-parrots-0001".into()),
        "parrots".into(),
        None,
        "First queued task".into(),
        vec![att.clone()],
    );
    let q2 = state.enqueue_message(
        &mut ui,
        &mut ids,
        Provider::Anthropic,
        Some("claude-parrots-0003".into()),
        "parrots".into(),
        None,
        "Second queued task".into(),
        Vec::new(),
    );
    assert!(ui.nodes[ids.queue_tray].visible);
    assert_eq!(state.message_queue.len(), 2);

    // Edit puts prompt + attachments back into the composer, before what is written there
    ui.set_field_text(ids.composer, "Half a thought");
    state.pending_attachments = vec!["plum.png".into()];
    assert!(state.take_queued_for_edit(&mut ui, &mut ids, q1));
    assert_eq!(ui.field_text(ids.composer), "First queued task\n\nHalf a thought");
    assert_eq!(state.pending_attachments, vec![att.clone(), "plum.png".into()]);
    assert_eq!(state.message_queue.len(), 1);

    // Attachment formatting produces clean prompt envelope
    let env = format_prompt_with_attachments("Inspect this icon", &[att]);
    assert!(env.contains("[Attached files]"));
    assert!(env.contains("hearth-icon.png"));
    assert!(env.contains("Inspect this icon"));

    // Send Now pops by ID and hides empty tray
    let taken = state.take_queued_by_id(&mut ui, &mut ids, q2).expect("q2 present");
    assert_eq!(taken.prompt, "Second queued task");
    assert!(!ui.nodes[ids.queue_tray].visible);
}

#[test]
fn interactive_multi_question_selection_and_lightbox_navigation_work() {
    let png1 = std::env::temp_dir().join("hearth_lb_test_1.png");
    let png2 = std::env::temp_dir().join("hearth_lb_test_2.png");
    std::fs::write(&png1, TINY_PNG).unwrap();
    std::fs::write(&png2, TINY_PNG).unwrap();

    let mut snap = multi_repo_snapshot();
    snap.all_sessions[0].status = SessionStatus::Waiting;
    snap.all_sessions[0].pending_questions = vec![
        hearth_core::QuestionPrompt {
            question: "Target backend?".into(),
            options: vec!["Hyperpane".into(), "Tauri".into()],
            is_multi_select: false,
        },
        hearth_core::QuestionPrompt {
            question: "Enable features?".into(),
            options: vec!["Queue".into(), "Lightbox".into(), "PQC".into()],
            is_multi_select: true,
        },
    ];

    let (mut ui, mut ids, mut state) = build(snap);
    assert!(ui.nodes[ids.question_panel].visible);
    assert_eq!(ids.question_option_buttons.len(), 5);

    state.toggle_question_option(&mut ui, &mut ids, 0, 0);
    state.toggle_question_option(&mut ui, &mut ids, 1, 0);
    state.toggle_question_option(&mut ui, &mut ids, 1, 2);
    let reply = state
        .build_question_answer_prompt("Ship it!")
        .expect("built answer");
    assert!(reply.contains("1. Target backend? -> Hyperpane"));
    assert!(reply.contains("2. Enable features? -> Queue, PQC"));
    assert!(reply.contains("Additional note: Ship it!"));

    // Lightbox opens, navigates next/prev across related images, and releases buffer on close
    state.open_lightbox(&mut ui, &ids, vec![png1.clone(), png2.clone()], 0);
    assert!(state.lightbox_open);
    assert!(ui.nodes[ids.lightbox_view].visible);
    assert!(!ui.nodes[ids.workspace_body].visible);
    assert_eq!(ui.nodes[ids.lightbox_counter].text(), "1 / 2");

    state.step_lightbox(&mut ui, &ids, 1);
    assert_eq!(ui.nodes[ids.lightbox_counter].text(), "2 / 2");
    assert_eq!(state.current_lightbox_path().as_ref(), Some(&png2));

    state.close_lightbox(&mut ui, &ids);
    assert!(!state.lightbox_open);
    assert!(ui.nodes[ids.workspace_body].visible);
    assert!(state.lightbox.borrow().decoded.is_none());

    let _ = std::fs::remove_file(png1);
    let _ = std::fs::remove_file(png2);
}

#[test]
fn archived_stale_pin_and_session_notes_lifecycle_works() {
    let mut snap = multi_repo_snapshot();
    // Add a stale session (5 days old) and one idle past the week, which counts as archived
    let stale = make_session(
        "agy-stale-0005",
        Provider::Google,
        "parrots",
        "Gemini 4 Neon",
        "Old lookdev experiment",
        "Paused",
        SessionStatus::Idle,
        5 * 86_400,
    );
    let old_arch = make_session(
        "claude-old-0006",
        Provider::Anthropic,
        "lore",
        "claude-opus-4-6",
        "Legacy migration",
        "Complete",
        SessionStatus::Idle,
        8 * 86_400,
    );
    snap.all_sessions.push(stale);
    snap.all_sessions.push(old_arch);

    let (mut ui, mut ids, mut state) = build(snap);
    // 3 primary fresh + 1 stale visible (scratch-tmp folded by default); 1 archived (idle past a week) hidden
    assert_eq!(ids.thread_rows.len(), 4);

    state.set_show(&mut ui, &mut ids, SessionShow::Archived);
    assert_eq!(ids.thread_rows.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(), ["claude-old-0006"]);
    state.set_show(&mut ui, &mut ids, SessionShow::Recent);

    // Pin + save notes on the stale session and verify it sorts to top & updates Aux
    state.select_session(&mut ui, &mut ids, "agy-stale-0005".into());
    assert_eq!(ui.nodes[ids.aux_id_val].text(), "id: agy-stale-0005");
    assert!(ui.nodes[ids.aux_lifecycle_badge].visible);
    assert_eq!(ui.nodes[ids.aux_lifecycle_badge].text(), "Stale");

    state.update_session_prefs_local(
        &mut ui,
        &mut ids,
        "agy-stale-0005",
        Some(true),
        None,
        Some("Carry over warm palette notes".into()),
    );
    assert_eq!(state.snapshot.all_sessions[0].id, "agy-stale-0005");
    assert_eq!(ui.nodes[ids.aux_lifecycle_badge].text(), "Pinned");
    assert_eq!(ui.nodes[ids.btn_pin_session].text(), "Pinned");

    // Search finds session by its saved notes
    state.set_search_query(&mut ui, &mut ids, "warm palette".into());
    assert_eq!(state.filtered_sessions().len(), 1);
    assert_eq!(state.filtered_sessions()[0].id, "agy-stale-0005");
}

#[test]
fn scrolling_heavy_chat_feed_stays_submillisecond_per_frame() {
    let mut snap = multi_repo_snapshot();
    let now = Utc::now();
    // Build 30 hefty multi-paragraph + fenced code block messages
    let mut msgs = Vec::new();
    for i in 0..30usize {
        let body = format!(
            "### Step {i}: SQLite WAL and layout verification\n\n\
             This paragraph exercises realistic multi-line text wrapping across the Focus conversation \
             feed so that scrolling through a long session with code blocks never re-shapes paragraphs \
             during Hyperpane's `flow()` pass. Iteration {i} carries extra detail for realistic line wrapping.\n\n\
             ```rust\n\
             pub fn step_{i}(val: usize) -> usize {{\n\
                 (0..val).map(|x| x.saturating_mul(2)).sum()\n\
             }}\n\
             ```\n"
        );
        msgs.push(MessagePreview {
            role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
            text: body,
            timestamp: Some(now - Duration::seconds((30 - i) as i64 * 10)),
            tool_name: None,
        });
    }
    snap.all_sessions[0].recent_messages = msgs;

    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    ui.layout();

    // Point inside insp_messages_list
    let r = ui.nodes[ids.insp_messages_list].rect;
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;

    // Time 60 consecutive scroll-wheel ticks + full layouts
    let t0 = Instant::now();
    for i in 0..60 {
        let delta = if i < 30 { 1.0 } else { -1.0 };
        assert!(ui.wheel(cx, cy, delta));
        ui.layout();
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        elapsed_ms < 80.0,
        "60 scroll+layout frames should complete well under 80 ms, took {elapsed_ms:.2} ms"
    );
}

#[test]
fn background_tasks_are_scanned_off_thread_and_only_from_the_app_paths() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    // Without app paths (every other UI test) nothing is scanned, so no test reads the real home folder.
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(!state.bg_tasks.pending);
    assert!(!ui.nodes[ids.bg_tasks_section].visible);

    let root = std::env::temp_dir().join(format!("hearth-bg-tasks-{}", std::process::id()));
    let tasks_dir = root
        .join("brain")
        .join("agy-parrots-0001")
        .join(".system_generated")
        .join("tasks");
    std::fs::create_dir_all(&tasks_dir).unwrap();
    std::fs::write(tasks_dir.join("cargo_build.log"), "Compiling hearth\nFinished dev\n").unwrap();
    state.tasks_paths = Some(hearth_core::HearthPaths {
        agy_brain_dir: root.join("brain"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("state"),
        code_roots: Vec::new(),
    });
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(state.bg_tasks.pending);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !state.drain_bg_tasks(&mut ui, &mut ids) {
        assert!(std::time::Instant::now() < deadline, "the scan never arrived");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = std::fs::remove_dir_all(&root);

    assert!(!state.bg_tasks.pending);
    assert!(ui.nodes[ids.bg_tasks_section].visible);
    let header = ui.nodes[ids.bg_tasks_header_label].text().to_string();
    assert!(header.contains("1 active · 1 total"), "{header}");
    // Expanded while a task is active, and collapses on click.
    assert!(ui.nodes[ids.bg_tasks_list].visible);
    assert_eq!(ids.bg_task_open_buttons.len(), 1);
    state.toggle_bg_tasks_expanded(&mut ui, &mut ids);
    assert_eq!(state.bg_tasks_expanded, Some(false));
    assert!(!ui.nodes[ids.bg_tasks_list].visible);
}

#[test]
fn utility_views_hide_sidebar_and_session_views_restore_it() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert_eq!(ids.bar.height, 36.0);
    let body_children = ui.nodes[ids.workspace_body].children.clone();
    assert_eq!(
        body_children.len(),
        5,
        "workspace_body should be [rail, rail_div, side, side_div, main_stage]"
    );
    let rail_id = body_children[0];
    let rail_div_id = body_children[1];
    let side_id = body_children[2];
    let side_div_id = body_children[3];

    let nav_items = [
        (ViewMode::Focus, ids.nav_focus, ids.nav_ind_focus),
        (ViewMode::Gallery, ids.nav_gallery, ids.nav_ind_gallery),
        (ViewMode::Anvil, ids.nav_anvil, ids.nav_ind_anvil),
        (ViewMode::Charts, ids.nav_charts, ids.nav_ind_charts),
        (ViewMode::Chat, ids.nav_chat, ids.nav_ind_chat),
        (ViewMode::Settings, ids.nav_settings, ids.nav_ind_settings),
    ];
    let accent = state.palette.accent;
    let assert_active_rail = |ui: &Ui, expected: ViewMode| {
        for (mode, btn_id, ind_id) in nav_items {
            // Claims are a page of Builds.
            let active = mode == if expected == ViewMode::Claims { ViewMode::Anvil } else { expected };
            let expected_ind = if active { accent } else { Color::TRANSPARENT };
            assert_eq!(
                ui.nodes[ind_id].style.fill,
                Some(expected_ind),
                "unexpected indicator fill for {mode:?} when viewing {expected:?}"
            );
            let icons = &ui.nodes[btn_id].children;
            assert_eq!(icons.len(), 2, "rail button should hold [active_icon, muted_icon]");
            assert_eq!(
                ui.nodes[icons[0]].visible, active,
                "active icon visibility mismatch for {mode:?} when viewing {expected:?}"
            );
            assert_eq!(
                ui.nodes[icons[1]].visible, !active,
                "muted icon visibility mismatch for {mode:?} when viewing {expected:?}"
            );
        }
    };

    // Focus (default session view): rail + divider + sidebar + divider visible
    assert_eq!(state.view, ViewMode::Focus);
    assert!(ui.nodes[rail_id].visible);
    assert!(ui.nodes[rail_div_id].visible);
    assert!(ui.nodes[side_id].visible);
    assert!(ui.nodes[side_div_id].visible);
    assert_active_rail(&ui, ViewMode::Focus);

    // Utility views: rail + divider stay visible, sidebar + divider are hidden
    for view in [
        ViewMode::Charts,
        ViewMode::Anvil,
        ViewMode::Claims,
        ViewMode::Gallery,
        ViewMode::Settings,
    ] {
        state.switch_view(&mut ui, &mut ids, view);
        assert!(
            ui.nodes[rail_id].visible,
            "icon rail should stay visible on {view:?}"
        );
        assert!(
            ui.nodes[rail_div_id].visible,
            "icon rail divider should stay visible on {view:?}"
        );
        assert!(
            !ui.nodes[side_id].visible,
            "sidebar should be hidden on {view:?}"
        );
        assert!(
            !ui.nodes[side_div_id].visible,
            "sidebar divider should be hidden on {view:?}"
        );
        assert_active_rail(&ui, view);
    }

    // Returning to Focus restores both sidebar and divider and updates rail state
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    assert!(ui.nodes[rail_id].visible);
    assert!(ui.nodes[rail_div_id].visible);
    assert!(ui.nodes[side_id].visible);
    assert!(ui.nodes[side_div_id].visible);
    assert_active_rail(&ui, ViewMode::Focus);
}

#[test]
fn toggle_sidebar_drawer_and_topbar_breadcrumb_update_cleanly() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let body_children = ui.nodes[ids.workspace_body].children.clone();
    let rail_id = body_children[0];
    let side_id = body_children[2];
    let side_div_id = body_children[3];

    // Focus breadcrumb shows "<repo> / <title>"
    let focus_bc = ui.nodes[ids.topbar_breadcrumb].text().to_string();
    assert!(focus_bc.contains(" / "), "expected repo / title breadcrumb, got {focus_bc:?}");

    // Toggle sidebar drawer hides only the 248px drawer while keeping the 48px rail anchored
    assert!(!state.sidebar_hidden_manual);
    assert!(ui.nodes[rail_id].visible);
    assert!(ui.nodes[side_id].visible);
    assert!(ui.nodes[side_div_id].visible);
    assert!(ui.nodes[ids.btn_toggle_sidebar].visible);

    state.toggle_sidebar_drawer(&mut ui, &mut ids);
    assert!(state.sidebar_hidden_manual);
    assert!(ui.nodes[rail_id].visible);
    assert!(!ui.nodes[side_id].visible);
    assert!(!ui.nodes[side_div_id].visible);

    state.toggle_sidebar_drawer(&mut ui, &mut ids);
    assert!(!state.sidebar_hidden_manual);
    assert!(ui.nodes[side_id].visible);
    assert!(ui.nodes[side_div_id].visible);

    // Selecting another session updates the Focus breadcrumb
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    let selected_bc = ui.nodes[ids.topbar_breadcrumb].text().to_string();
    assert!(selected_bc.contains("lore / "), "got {selected_bc:?}");

    // Breadcrumb updates across all views, and toggle button hides on utility views
    state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
    assert!(!ui.nodes[ids.btn_toggle_sidebar].visible);
    assert_eq!(ui.nodes[ids.topbar_breadcrumb].text(), "Usage & Quotas");

    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    assert_eq!(ui.nodes[ids.topbar_breadcrumb].text(), "Builds / Claims and lock");

    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    assert_eq!(ui.nodes[ids.topbar_breadcrumb].text(), "Gallery");

    state.switch_view(&mut ui, &mut ids, ViewMode::Settings);
    assert_eq!(ui.nodes[ids.topbar_breadcrumb].text(), "Settings");
}

#[test]
fn unified_artifacts_and_anvil_tasks_render_in_inspector() {
    use hearth_core::anvil::{Budget, BudgetSummary, DiskLoad, JobKind, Load, Slot, SlotState, Weight};
    use hearth_core::serve::{SlotView, StatusView};
    use hearth_core::{ArtifactKind, SessionArtifact};

    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let sel_id = state.selected_session_id.clone().unwrap();
    let sel_repo = state.selected_session().unwrap().repo.clone();
    let now = Utc::now();

    // Seed local doc artifacts for the selected session and verify unified summary + open handles
    state.bg_tasks.session_id = Some(sel_id.clone());
    state.bg_tasks.artifacts = vec![
        SessionArtifact {
            path: PathBuf::from(r"C:\tmp\design-plan.md"),
            name: "design-plan.md".into(),
            kind: ArtifactKind::Markdown,
            size_bytes: 2048,
            updated_at: Some(now - Duration::minutes(2)),
        },
        SessionArtifact {
            path: PathBuf::from(r"C:\tmp\preview.html"),
            name: "preview.html".into(),
            kind: ArtifactKind::Html,
            size_bytes: 4096,
            updated_at: Some(now - Duration::minutes(5)),
        },
    ];

    // Seed a matching live Anvil slot and verify unified TASKS section auto-expands
    state.anvil_status = Some(StatusView {
        summary: BudgetSummary {
            budget: Budget { cores: 6, ram_mb: 12288 },
            in_use: Load { cores: 2, ram_mb: 2048, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 0,
            free_cores: 4,
            free_ram_mb: 10240,
        },
        slots: vec![SlotView {
            slot: Slot {
                id: 42,
                holder: sel_id.clone(),
                provider: Some(Provider::Google),
                repo: sel_repo,
                command: "cargo test -p hearth-desktop".into(),
                kind: JobKind::Test,
                weight: Weight::new(2, 2048, DiskLoad::Heavy),
                pid: 1234,
                expected_secs: Some(120),
                state: SlotState::Running,
                lease_expires_at: now + Duration::minutes(5),
                created_at: now - Duration::seconds(45),
                started_at: Some(now - Duration::seconds(30)),
                ended_at: None,
                night_only: false,
                night_skip: false,
                failed: None,
                session: None,
                name: None,
            },
            position: None,
            deferred: None, waits_for: None,
        }],
        unread: Vec::new(),
        holds: Vec::new(),
    });

    state.refresh_aux_pane(&mut ui, &mut ids);

    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "2 files");
    assert_eq!(ids.aux_artifact_open_buttons.len(), 2);
    assert_eq!(ui.nodes[ids.aux_artifacts_docs].children.len(), 2);

    assert!(ui.nodes[ids.bg_tasks_section].visible);
    assert!(ui.nodes[ids.bg_tasks_list].visible);
    assert_eq!(ui.nodes[ids.bg_tasks_header_label].text(), "1 active · 1 total");
    assert!(state.team.is_open(AuxSection::Tasks));
}

fn indexed(path: &Path, kind: &str, title: &str, session_id: &str, age_mins: i64) -> hearth_core::IndexedArtifact {
    hearth_core::IndexedArtifact {
        path: path.display().to_string(),
        kind: kind.into(),
        title: title.into(),
        provider: "google".into(),
        session_id: session_id.into(),
        project: Some("parrots".into()),
        private: false,
        size: 12,
        mtime: Some((Utc::now() - Duration::minutes(age_mins)).to_rfc3339()),
        first_seen: None,
        last_seen: None,
        sha256: None,
        missing: false,
    }
}

fn files(rows: Vec<hearth_core::IndexedArtifact>) -> hearth_core::SessionFiles {
    hearth_core::SessionFiles { total: rows.len(), rows }
}

#[test]
fn inspector_thumbnail_click_opens_the_image_preview_even_after_a_feed_refresh() {
    let png = std::env::temp_dir().join(format!("hearth_aux_thumb_click_{}.png", std::process::id()));
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    assert!(!ids.aux_image_preview_buttons.is_empty());
    let (tile, images, _) = ids.aux_image_preview_buttons[0].clone();
    assert!(images.contains(&png));

    // The feed refresh clears the feed's own preview buttons; the Inspector's thumbnails stay clickable.
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(ids.aux_image_preview_buttons.iter().any(|(b, _, _)| *b == tile));

    assert!(state.handle_aux_artifact_click(&mut ui, &ids, tile));
    assert!(state.lightbox_open);
    assert!(!ui.nodes[ids.workspace_body].visible);
    assert_eq!(state.lightbox.borrow().images, images);
    // A double click is a second click on the same tile: still one open preview.
    assert!(state.handle_aux_artifact_click(&mut ui, &ids, tile));
    assert!(state.lightbox_open);
    assert!(!state.artifact_preview.open);

    // An id that is no Inspector artifact is left to the other handlers.
    assert!(!state.handle_aux_artifact_click(&mut ui, &ids, ids.btn_pin_session));
    let _ = std::fs::remove_file(png);
}

#[test]
fn inspector_lists_indexed_files_of_the_selected_session_only_and_opens_them_in_app() {
    let dir = std::env::temp_dir().join(format!("hearth_aux_indexed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("rollout-plan.md");
    let page = dir.join("preview.html");
    let shot = dir.join("shot.png");
    let foreign = dir.join("someone-else.md");
    std::fs::write(&plan, "# Rollout plan\n- step\n").unwrap();
    std::fs::write(&page, "<html><body>Hi</body></html>").unwrap();
    std::fs::write(&shot, TINY_PNG).unwrap();
    std::fs::write(&foreign, "# Not yours").unwrap();

    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let sel_id = state.selected_session_id.clone().unwrap();
    state.bg_tasks.session_id = Some(sel_id.clone());
    let mut private_plan = indexed(&plan, "plan", "Rollout plan", &sel_id, 1);
    private_plan.private = true;
    state.bg_tasks.indexed = files(vec![
        indexed(&page, "html", "Live Preview", &sel_id, 5),
        private_plan,
        indexed(&shot, "image", "shot.png", &sel_id, 0),
        indexed(&foreign, "doc", "Not yours", "some-other-session", 0),
    ]);
    state.refresh_aux_pane(&mut ui, &mut ids);

    // Images stay thumbnails; another session's row never shows; the session's private row does.
    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "2 files");
    let rows = ui.nodes[ids.aux_artifacts_docs].children.clone();
    assert_eq!(rows.len(), 2);
    let names: Vec<String> = rows.iter().map(|r| ui.name(*r).unwrap_or_default().to_string()).collect();
    assert!(names[0].contains("Rollout plan") && names[0].contains("rollout-plan.md"), "{names:?}");
    assert!(names[1].contains("Live Preview"), "{names:?}");
    assert!(names.iter().all(|n| !n.contains("Not yours") && !n.contains("shot.png")));
    assert_eq!(ids.aux_artifact_open_buttons.len(), 2);

    assert!(state.handle_aux_artifact_click(&mut ui, &ids, rows[0]));
    assert!(state.artifact_preview.open);
    assert_eq!(state.artifact_preview.path.as_deref(), Some(plan.as_path()));
    assert!(state.artifact_preview.error.is_none());
    assert_eq!(state.artifact_preview.kind_badge, "MD");

    // Another real session selected while the cache still holds the first one's rows: none of them show.
    state.close_artifact_preview(&mut ui, &ids);
    assert_ne!(sel_id, "agy-lore-0002");
    state.selected_session_id = Some("agy-lore-0002".into());
    state.refresh_aux_pane(&mut ui, &mut ids);
    assert_eq!(state.bg_tasks.session_id.as_deref(), Some(sel_id.as_str()));
    assert!(ui.nodes[ids.aux_artifacts_docs].children.is_empty());
    assert!(ids.aux_artifact_open_buttons.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_indexed_kinds_get_no_click_and_only_reveal_or_copy_path() {
    let dir = std::env::temp_dir().join(format!("hearth_aux_unsupported_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let flow = dir.join("flow.mmd");
    let report = dir.join("report.pdf");
    let notes = dir.join("notes.txt");
    std::fs::write(&flow, "graph TD; a-->b").unwrap();
    std::fs::write(&report, b"%PDF-1.4").unwrap();
    std::fs::write(&notes, "plain notes").unwrap();

    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let sel_id = state.selected_session_id.clone().unwrap();
    state.bg_tasks.session_id = Some(sel_id.clone());
    state.bg_tasks.indexed = files(vec![
        indexed(&flow, "diagram", "flow.mmd", &sel_id, 1),
        indexed(&report, "doc", "report.pdf", &sel_id, 2),
        indexed(&notes, "doc", "notes", &sel_id, 3),
    ]);
    state.refresh_aux_pane(&mut ui, &mut ids);

    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "3 files");
    let rows = ui.nodes[ids.aux_artifacts_docs].children.clone();
    assert_eq!(rows.len(), 3);
    // Only the txt opens in-app.
    assert_eq!(ids.aux_artifact_open_buttons.len(), 1);
    assert_eq!(ids.aux_artifact_open_buttons[0].1, notes);
    for row in &rows[..2] {
        assert!(!state.handle_aux_artifact_click(&mut ui, &ids, *row));
        assert!(!state.artifact_preview.open && !state.lightbox_open);
    }

    // Their context menu keeps Reveal / Copy Path, with Open disabled.
    for path in [&flow, &report] {
        let target = ContextMenuTarget::InspectorArtifact { path: path.clone(), line: None };
        assert_eq!(ids.context_targets.get(&rows[if path == &flow { 0 } else { 1 }]), Some(&target));
        let entries = build_entries(&target, &ui, &state);
        let item = |id: &str| {
            entries.iter().find_map(|e| match e {
                hyperpane::menu::MenuEntry::Item(i) if i.id == id => Some(i.clone()),
                _ => None,
            })
        };
        assert!(item("artifact_open").unwrap().disabled_reason.is_some());
        assert!(item("artifact_reveal").unwrap().disabled_reason.is_none());
        assert!(item("artifact_copy_path").unwrap().disabled_reason.is_none());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_rows_merge_newest_first_and_count_past_the_shown_rows() {
    use hearth_core::{ArtifactKind, SessionArtifact};
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let sel_id = state.selected_session_id.clone().unwrap();
    let now = Utc::now();
    state.bg_tasks.session_id = Some(sel_id.clone());
    state.bg_tasks.artifacts = vec![SessionArtifact {
        path: PathBuf::from(r"C:\tmp\old-notes.md"),
        name: "old-notes.md".into(),
        kind: ArtifactKind::Markdown,
        size_bytes: 10,
        updated_at: Some(now - Duration::minutes(30)),
    }];
    // 10 indexed rows newer than the scanned file, and 40 more in the index than were fetched.
    let rows: Vec<_> = (0..10)
        .map(|i| indexed(&PathBuf::from(format!(r"C:\tmp\doc{i}.md")), "doc", &format!("Doc {i}"), &sel_id, i))
        .collect();
    state.bg_tasks.indexed = hearth_core::SessionFiles { rows, total: 50 };
    state.refresh_aux_pane(&mut ui, &mut ids);

    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "51 files");
    let children = ui.nodes[ids.aux_artifacts_docs].children.clone();
    assert_eq!(children.len(), 9, "8 rows and the +N line");
    assert!(ui.name(children[0]).unwrap_or_default().contains("Doc 0"));
    assert!(ui.name(children[7]).unwrap_or_default().contains("Doc 7"));
    assert_eq!(ui.nodes[children[8]].text(), "+43 more");
}

#[test]
fn a_late_index_result_for_the_previous_session_is_dropped() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let first = state.selected_session_id.clone().unwrap();
    let (tx, rx) = mpsc::channel();
    state.bg_tasks.res_rx = Some(rx);
    // B is selected (the cache moves to B and empties) before A's answer arrives.
    state.select_session(&mut ui, &mut ids, "agy-lore-0002".into());
    assert_eq!(state.bg_tasks.session_id.as_deref(), Some("agy-lore-0002"));
    let late = files(vec![indexed(Path::new(r"C:\tmp\a-plan.md"), "plan", "A plan", &first, 0)]);
    tx.send((first.clone(), Vec::new(), Vec::new(), Ok(late))).unwrap();
    assert!(!state.drain_bg_tasks(&mut ui, &mut ids));
    assert_eq!(state.bg_tasks.indexed, hearth_core::SessionFiles::default());
    assert!(ui.nodes[ids.aux_artifacts_docs].children.is_empty());
}

#[test]
fn an_index_read_error_keeps_the_rows_already_shown() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let sel_id = state.selected_session_id.clone().unwrap();
    let (tx, rx) = mpsc::channel();
    state.bg_tasks.res_rx = Some(rx);
    state.bg_tasks.session_id = Some(sel_id.clone());
    let shown = files(vec![indexed(Path::new(r"C:\tmp\plan.md"), "plan", "Plan", &sel_id, 0)]);
    tx.send((sel_id.clone(), Vec::new(), Vec::new(), Ok(shown.clone()))).unwrap();
    assert!(state.drain_bg_tasks(&mut ui, &mut ids));
    assert_eq!(state.bg_tasks.indexed, shown);
    let rows_before = ui.nodes[ids.aux_artifacts_docs].children.len();
    assert_eq!(rows_before, 1);

    // A busy database: nothing changed, so no rebuild, and the row stays.
    tx.send((sel_id.clone(), Vec::new(), Vec::new(), Err("database is locked".into()))).unwrap();
    assert!(!state.drain_bg_tasks(&mut ui, &mut ids));
    assert_eq!(state.bg_tasks.indexed, shown);
    assert_eq!(ui.nodes[ids.aux_artifacts_docs].children.len(), 1);
}

#[test]
fn only_decodable_images_open_in_the_lightbox() {
    for (name, lightbox) in [("a.png", true), ("a.JPG", true), ("a.jpeg", true), ("a.webp", false), ("a.gif", false), ("a.svg", false)] {
        let path = PathBuf::from(name);
        assert_eq!(is_lightbox_image(&path), lightbox, "{name}");
        assert_eq!(previewable_in_app(&path), lightbox, "{name}");
    }
    let dir = std::env::temp_dir().join(format!("hearth_aux_webp_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let webp = dir.join("shot.webp");
    std::fs::write(&webp, b"RIFF....WEBP").unwrap();
    let (mut ui, ids, mut state) = build(multi_repo_snapshot());
    state.open_artifact_preview(&mut ui, &ids, &webp);
    assert!(!state.lightbox_open, "no empty lightbox for an undecodable image");
    assert!(state.artifact_preview.error.is_some(), "and no bytes shown as text");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undecodable_thumbnails_are_not_clickable_and_menu_open_uses_the_thumbnail_list() {
    let dir = std::env::temp_dir().join(format!("hearth_aux_thumb_kinds_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("one.png");
    let png2 = dir.join("two.png");
    let svg = dir.join("flow.svg");
    std::fs::write(&png, TINY_PNG).unwrap();
    std::fs::write(&png2, TINY_PNG).unwrap();
    std::fs::write(&svg, "<svg/>").unwrap();
    let mut snap = sample_snapshot(png.clone());
    let sel = snap.all_sessions.iter_mut().find(|s| s.id == "agy-1111-2222-3333").unwrap();
    sel.images = vec![png.clone(), svg.clone(), png2.clone()];
    let (mut ui, ids, mut state) = build(snap);

    let clickable: Vec<PathBuf> = ids
        .aux_image_preview_buttons
        .iter()
        .map(|(_, images, idx)| images[*idx].clone())
        .collect();
    assert!(clickable.contains(&png) && clickable.contains(&png2));
    assert!(!clickable.contains(&svg));
    assert!(ids.aux_image_preview_buttons.iter().all(|(_, images, _)| !images.contains(&svg)));

    // The menu's Open on the second PNG opens the lightbox on it, with Prev / Next over the PNGs.
    state.open_aux_artifact(&mut ui, &ids, &png2);
    assert!(state.lightbox_open);
    let lb = state.lightbox.borrow();
    assert_eq!(lb.images[lb.index], png2);
    assert!(lb.images.contains(&png) && !lb.images.contains(&svg));
    drop(lb);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn artifacts_summary_counts_images_and_files() {
    assert_eq!(super::inspector::aux_artifacts_summary(3, 5), "3 images · 5 files");
    assert_eq!(super::inspector::aux_artifacts_summary(1, 0), "1 image");
    assert_eq!(super::inspector::aux_artifacts_summary(0, 1), "1 file");
    assert_eq!(super::inspector::aux_artifacts_summary(0, 0), "0 images");
}

#[test]
fn settings_config_error_banner_shows_and_clears_parse_error() {
    let (mut ui, ids, mut state) = build(multi_repo_snapshot());
    assert!(state.config_parse_error.is_none());
    assert!(!ui.nodes[ids.set.error_banner].visible);

    state.set_config_parse_error(&mut ui, &ids, Some("bad json".into()));
    assert_eq!(state.config_parse_error.as_deref(), Some("bad json"));
    assert!(ui.nodes[ids.set.error_banner].visible);
    assert!(
        ui.nodes[ids.set.error_text].text().contains("bad json"),
        "expected banner text to include error message, got: {}",
        ui.nodes[ids.set.error_text].text()
    );

    state.set_config_parse_error(&mut ui, &ids, None);
    assert!(state.config_parse_error.is_none());
    assert!(!ui.nodes[ids.set.error_banner].visible);
    assert_eq!(ui.nodes[ids.set.error_text].text(), "");
}

#[test]
fn composing_new_session_draft_survives_snapshot_refresh() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.composing_new_session = true;
    state.selected_session_id = None;

    state.apply_snapshot(&mut ui, &mut ids, multi_repo_snapshot());
    assert!(state.composing_new_session);
    assert!(
        state.selected_session_id.is_none(),
        "background snapshot refresh should not overwrite an active new-session draft"
    );

    // Selecting a concrete session clears compose mode
    state.select_session(&mut ui, &mut ids, "agy-parrots-0001".into());
    assert!(!state.composing_new_session);
    assert_eq!(state.selected_session_id.as_deref(), Some("agy-parrots-0001"));
}

#[test]
fn switch_view_dismisses_open_artifact_preview_and_lightbox() {
    let dir = std::env::temp_dir().join(format!("hearth_switch_view_modal_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir temp dir");
    let md_path = dir.join("notes.md");
    let png_path = dir.join("shot.png");
    std::fs::write(&md_path, "# Hello\nWorld\n").expect("write md");
    std::fs::write(&png_path, TINY_PNG).expect("write png");

    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());

    // Open artifact preview, then switch to Builds
    state.open_artifact_preview(&mut ui, &ids, &md_path);
    assert!(state.artifact_preview.open);
    assert!(!ui.nodes[ids.workspace_body].visible);

    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    assert!(!state.artifact_preview.open);
    assert!(ui.nodes[ids.workspace_body].visible);
    assert_eq!(state.view, ViewMode::Anvil);

    // Open lightbox, then switch to Claims
    state.open_lightbox(&mut ui, &ids, vec![png_path.clone()], 0);
    assert!(state.lightbox_open);
    assert!(!ui.nodes[ids.workspace_body].visible);

    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    assert!(!state.lightbox_open);
    assert!(ui.nodes[ids.workspace_body].visible);
    assert_eq!(state.view, ViewMode::Claims);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn focus_view_composer_send_and_queue_fit_within_1020px_min_width() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.sidebar_hidden_manual = false;
    state.show_aux_pane = true;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);

    ui.size = (1020.0, 640.0);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    let _ = hyperpane::skia::render_offscreen(&mut ui, 1020, 640, 1.0);

    let send_rect = ui.nodes[ids.btn_send].rect;
    let queue_rect = ui.nodes[ids.btn_queue].rect;
    assert!(send_rect.w > 0.0, "btn_send should have positive width, got {send_rect:?}");
    assert!(queue_rect.w > 0.0, "btn_queue should have positive width, got {queue_rect:?}");
    assert!(
        send_rect.x + send_rect.w <= 1020.0,
        "btn_send overflows 1020px min-width: {send_rect:?}"
    );
    assert!(
        queue_rect.x + queue_rect.w <= 1020.0,
        "btn_queue overflows 1020px min-width: {queue_rect:?}"
    );
}

#[test]
fn one_off_runs_fold_into_one_line_and_open_on_click() {
    let mut snap = multi_repo_snapshot();
    let old = chrono::Utc::now() - chrono::Duration::hours(3);
    for id in ["run-a", "run-b"] {
        let mut s = snap.all_sessions.iter().find(|s| s.id == "agy-lore-0002").unwrap().clone();
        s.id = id.into();
        s.turn_count = 1;
        s.updated_at = Some(old);
        snap.all_sessions.push(s);
    }
    let (mut ui, mut ids, mut state) = build(snap);
    let shown = |ids: &Ids, id: &str| ids.thread_rows.iter().any(|(_, _, s)| s == id);
    assert!(!shown(&ids, "run-a") && !shown(&ids, "run-b"));
    let key = super::sidebar::one_off_key("lore");
    let (row, _) = ids.repo_chevron_buttons.iter().find(|(_, k)| *k == key).cloned().expect("a fold line");
    assert!(ui.nodes[row].text().contains("2 one-off runs"), "{}", ui.nodes[row].text());
    state.toggle_repo_collapsed(&mut ui, &mut ids, &key);
    assert!(shown(&ids, "run-a") && shown(&ids, "run-b"));
    state.toggle_repo_collapsed(&mut ui, &mut ids, &key);
    assert!(!shown(&ids, "run-a"));
}

#[test]
fn a_project_with_only_one_off_runs_does_not_say_zero() {
    let mut snap = multi_repo_snapshot();
    let old = chrono::Utc::now() - chrono::Duration::hours(3);
    for s in snap.all_sessions.iter_mut().filter(|s| s.repo == "lore") {
        s.turn_count = 1;
        s.updated_at = Some(old);
        s.status = SessionStatus::Idle;
    }
    let (ui, ids, _) = build(snap);
    let key = super::sidebar::one_off_key("lore");
    assert!(ids.repo_chevron_buttons.iter().any(|(_, k)| *k == key), "its runs have their own line");
    let (header, _) = ids.repo_buttons.iter().find(|(_, r)| r.as_deref() == Some("lore")).expect("the project's line");
    let texts: Vec<&str> = ui.nodes[*header].children.iter().map(|&c| ui.nodes[c].text()).collect();
    assert!(texts.contains(&"lore") && !texts.contains(&"0"), "{texts:?}");
}

#[test]
fn a_folder_that_is_no_git_repository_is_not_a_project() {
    // Under the system's temp folder, so it counts as scratch whether it exists or not.
    let tmp = std::env::temp_dir().join("hearth-not-a-project");
    let mut snap = multi_repo_snapshot();
    snap.repos.iter_mut().find(|r| r.name == "lore").unwrap().path = Some(tmp);
    let (_ui, _ids, state) = build(snap);
    assert!(state.is_other("lore"));
    assert!(!state.is_other("parrots"));
}

#[test]
fn archive_old_takes_idle_sessions_of_that_project_only() {
    let mut snap = multi_repo_snapshot();
    let base = snap.all_sessions.iter().find(|s| s.id == "agy-lore-0002").unwrap().clone();
    let mut add = |id: &str, hours: i64, pinned: bool| {
        let mut s = base.clone();
        s.id = id.into();
        s.pinned = pinned;
        s.updated_at = Some(chrono::Utc::now() - chrono::Duration::hours(hours));
        snap.all_sessions.push(s);
    };
    add("old", 30, false);
    add("old-pinned", 30, true);
    add("recent", 20, false);
    let (_ui, _ids, state) = build(snap);
    let ids: Vec<&str> = super::old_sessions_of("lore", &state).iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["old"]);
    assert!(super::old_sessions_of("parrots", &state).is_empty());
}

#[test]
fn the_gallery_picks_its_workspace_and_follows_the_sidebar() {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_gallery_pick.png"));
    let mut other = snap.gallery[0].clone();
    other.repo = "zeta".into();
    other.path = std::env::temp_dir().join("hearth_desktop_test_gallery_other.png");
    snap.gallery.push(other);
    let first = snap.gallery[0].repo.clone();
    let (mut ui, mut ids, mut state) = build(snap);
    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    assert!(ids.gallery_repos.contains(&first) && ids.gallery_repos.contains(&"zeta".to_string()));
    let shown = |state: &RelayUiState, ids: &Ids| state.pickers.selected_label(ids.gallery_repo_choice).unwrap().to_string();
    assert_eq!(shown(&state, &ids), "All workspaces");
    state.set_repo_filter(&mut ui, &mut ids, Some("zeta".into()));
    assert_eq!(shown(&state, &ids), "zeta");
    assert!(ui.nodes[ids.gallery_count].text().starts_with("1 image"));
    state.set_repo_filter(&mut ui, &mut ids, Some("empty".into()));
    assert_eq!(shown(&state, &ids), "empty", "a project without pictures still shows as chosen");
}

#[test]
fn a_pasted_picture_shows_as_a_chip_that_a_click_removes() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.add_attachments(&mut ui, &mut ids, vec!["C:/p/paste-1.png".into(), "C:/p/notes.txt".into()]);
    assert_eq!(ids.composer_thumb_canvases.len(), 1);
    assert_eq!(ids.attachment_remove_buttons.len(), 2);
    state.remove_attachment(&mut ui, &mut ids, 0);
    assert!(ids.composer_thumb_canvases.is_empty());
    assert_eq!(state.pending_attachments, [PathBuf::from("C:/p/notes.txt")]);
}

#[test]
fn a_session_an_agent_started_sits_right_under_its_starter() {
    let mut snap = multi_repo_snapshot();
    let base = snap.all_sessions.iter().find(|s| s.id == "claude-parrots-0003").unwrap().clone();
    for id in ["between", "started"] {
        let mut s = base.clone();
        s.id = id.into();
        snap.all_sessions.push(s);
    }
    let (mut ui, mut ids, mut state) = build(snap);
    let order = |ids: &Ids| ids.thread_rows.iter().map(|(_, _, s)| s.clone()).collect::<Vec<_>>();
    let place = |rows: &[String], id: &str| rows.iter().position(|r| r == id).unwrap();
    let before = order(&ids);
    assert!(place(&before, "started") > place(&before, "claude-parrots-0003") + 1, "{before:?}");
    state.set_started(HashMap::from([("started".to_string(), "claude-parrots-0003".to_string())]));
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    assert_eq!(order(&ids).len(), before.len() - 1, "folded behind its starter's number");
    state.toggle_repo_collapsed(&mut ui, &mut ids, &super::sidebar::agents_key("claude-parrots-0003"));
    let after = order(&ids);
    assert_eq!(place(&after, "started"), place(&after, "claude-parrots-0003") + 1, "{after:?}");
    assert_eq!(after.len(), before.len());
}

#[test]
fn a_hidden_project_leaves_every_list_and_comes_back() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let all = state.filtered_sessions().len();
    let sidebar_has = |ids: &Ids| ids.repo_buttons.iter().any(|(_, r)| r.as_deref() == Some("parrots"));
    assert!(sidebar_has(&ids) && !ui.nodes[ids.btn_hidden_projects].visible);
    state.set_repo_filter(&mut ui, &mut ids, Some("parrots".into()));
    state.set_hidden_projects(&mut ui, &mut ids, ["parrots".to_string()].into());
    assert_eq!(state.selected_repo, None, "nothing stays filtered to a project that is not listed");
    assert!(!sidebar_has(&ids));
    assert!(state.filtered_sessions().iter().all(|s| s.repo != "parrots"));
    assert!(state.filtered_sessions().len() < all);
    assert!(ui.nodes[ids.btn_hidden_projects].visible);
    assert_eq!(ui.nodes[ids.hidden_projects_text].text(), "1 project hidden");
    state.set_hidden_projects(&mut ui, &mut ids, Default::default());
    assert!(sidebar_has(&ids) && !ui.nodes[ids.btn_hidden_projects].visible);
    assert_eq!(state.filtered_sessions().len(), all);
}

#[test]
fn a_question_from_a_hidden_project_shows_one_line_until_it_is_answered() {
    let mut snap = multi_repo_snapshot();
    let question = hearth_core::QuestionPrompt { question: "Which port should it use?".into(), options: Vec::new(), is_multi_select: false };
    let ask = |snap: &mut WorkspaceSnapshot, on: bool| {
        let s = snap.all_sessions.iter_mut().find(|s| s.repo == "parrots").unwrap();
        s.pending_questions = if on { vec![question.clone()] } else { Vec::new() };
    };
    ask(&mut snap, true);
    let (mut ui, mut ids, mut state) = build(snap.clone());
    assert!(!ui.nodes[ids.hidden_ask].visible, "a listed project asks in its own row");
    state.set_hidden_projects(&mut ui, &mut ids, ["parrots".to_string()].into());
    assert!(ui.nodes[ids.hidden_ask].visible);
    assert_eq!(ui.nodes[ids.hidden_ask_title].text(), "A hidden project needs your answer");
    assert!(ui.nodes[ids.hidden_ask_text].text().starts_with("parrots: "));
    assert_eq!(state.hidden_asking()[0].repo, "parrots");
    ask(&mut snap, false);
    state.apply_snapshot(&mut ui, &mut ids, snap);
    assert!(!ui.nodes[ids.hidden_ask].visible);
}

#[test]
fn composer_quick_actions_use_quiet_button_chrome_in_both_states() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let p = state.palette;
    let assert_quiet_button = |ui: &Ui, id: Id, label: &str| {
        match &ui.nodes[id].kind {
            Kind::Button(b) => {
                assert_eq!(b.hover_fill, p.surface_hover, "{label} hover_fill");
                assert_eq!(b.press_fill, p.selection, "{label} press_fill");
                assert_eq!(b.hover_ink, Some(p.ink), "{label} hover_ink");
                assert!(b.focusable, "{label} focusable");
            }
            _ => panic!("{label} must be Kind::Button"),
        }
        assert_eq!(ui.nodes[id].style.fill, Some(p.surface_alt), "{label} resting fill");
        assert_eq!(ui.nodes[id].style.border, Some((1.0, p.line)), "{label} resting border");
    };

    state.select_session(&mut ui, &mut ids, "agy-parrots-0001".into());
    assert_quiet_button(&ui, ids.btn_race_both, "Ask both (selected)");
    assert_quiet_button(&ui, ids.btn_handoff, "Hand off (selected)");
    assert_eq!(ui.nodes[ids.btn_handoff].text(), "Hand off → Claude");

    state.selected_session_id = None;
    state.refresh_inspector(&mut ui, &mut ids);
    assert_quiet_button(&ui, ids.btn_race_both, "Ask both (new)");
    assert_quiet_button(&ui, ids.btn_handoff, "Hand off (new)");
    assert_eq!(ui.nodes[ids.btn_race_both].text(), "Ask both");
    assert_eq!(ui.nodes[ids.btn_handoff].text(), "Hand off →");
}
