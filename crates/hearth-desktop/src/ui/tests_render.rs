use super::*;
use super::tests_fixtures::*;
use crate::logos::draw_google_g;
use chrono::Duration;
use hearth_core::format_quota_summary;
use hyperpane::skia::render_offscreen;

#[test]
fn focus_view_builds_and_renders_offscreen() {
    let png = std::env::temp_dir().join("hearth_desktop_test_focus.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    ui.size = (1420.0, 860.0);

    // Startup view is Focus with Right Auxiliary Pane open
    assert_eq!(state.view, ViewMode::Focus);
    assert!(state.show_aux_pane);
    assert!(ui.nodes[ids.view_focus].visible);
    assert!(ui.nodes[ids.aux_pane].visible);
    assert!(ui.nodes[ids.sidebar_threads_section].visible);
    assert_eq!(ids.thread_rows.len(), 2);

    let (_ms, pm_open) = render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!((pm_open.width(), pm_open.height()), (1420, 860));

    // Collapse Right Auxiliary Pane via Ctrl+B toggle and render again
    state.toggle_aux_pane(&mut ui, &ids);
    assert!(!state.show_aux_pane);
    assert!(!ui.nodes[ids.aux_pane].visible);
    assert!(!ui.nodes[ids.aux_divider].visible);
    let (_ms, pm_collapsed) = render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_ne!(pm_open.data(), pm_collapsed.data());

    // Re-open aux pane + verify live streaming card at bottom of Focus feed
    state.toggle_aux_pane(&mut ui, &ids);
    assert!(state.show_aux_pane);
    let mut run = ActiveRun::new(
        Provider::Google,
        "parrots".into(),
        Some("agy-1111-2222-3333".into()),
        hearth_core::RunControl::new(),
    );
    run.push_text("Streaming response chunk…");
    let (_run_tx, run_rx) = mpsc::channel();
    state.runs.start(run, run_rx);
    state.refresh_banner(&mut ui, &ids);
    state.refresh_inspector(&mut ui, &mut ids);
    let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
    let _ = std::fs::remove_file(png);
}

#[test]
fn open_session_in_focus_jumps_from_another_view() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    assert_eq!(state.view, ViewMode::Anvil);

    state.open_session_in_focus(&mut ui, &mut ids, "claude-parrots-0003".into());
    assert_eq!(state.view, ViewMode::Focus);
    assert!(ui.nodes[ids.view_focus].visible);
    assert_eq!(
        state.selected_session_id.as_deref(),
        Some("claude-parrots-0003")
    );
    assert_eq!(ui.nodes[ids.insp_model].text(), "Fix wind shader");
    assert!(ui.nodes[ids.btn_handoff].text().contains("Hand off → Gemini"));
}

/// In the smallest window the title keeps room and the badges stay inside the header.
#[test]
fn a_narrow_header_keeps_its_title_and_badges_inside() {
    let mut snap = multi_repo_snapshot();
    for s in snap.all_sessions.iter_mut() {
        s.branch = Some("worktree-bridge-cse_01EY8MSapmDNZRETk1r5qkWE".into());
    }
    let (mut ui, mut ids, mut state) = build(snap);
    state.show_aux_pane = true;
    state.select_session(&mut ui, &mut ids, "claude-parrots-0003".into());
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.size = (1020.0, 640.0);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    ui.layout();
    let right = ui.nodes[ids.insp_messages_list].rect.right();
    for id in [ids.insp_repo_badge, ids.insp_status_badge] {
        assert!(ui.nodes[id].rect.right() <= right, "{:?} past {right}", ui.nodes[id].rect);
    }
    assert!(ui.nodes[ids.insp_model].rect.w >= 150.0, "{:?}", ui.nodes[ids.insp_model].rect);
}

#[test]
fn the_only_sessions_there_are_never_fold_away() {
    let mut snap = multi_repo_snapshot();
    snap.repos.retain(|r| r.name == "scratch-tmp");
    snap.all_sessions.retain(|s| s.repo == "scratch-tmp");
    assert!(!snap.all_sessions.is_empty() && !snap.repos.is_empty());
    let shown = snap.all_sessions.len();
    let (ui, ids, state) = build(snap);
    assert!(state.is_other("scratch-tmp") && !state.show_other_repos);
    assert!(!ui.nodes[ids.btn_toggle_other_repos].visible);
    assert_eq!(ids.thread_rows.len(), shown);
}

#[test]
fn only_the_providers_set_up_here_are_offered() {
    let (mut ui, ids, mut state) = build(multi_repo_snapshot());
    state.selected_session_id = None;
    state.show_set_up(&mut ui, &ids, vec![Provider::Anthropic, Provider::Google]);
    assert!(ui.nodes[ids.btn_race_both].visible && !ui.nodes[ids.btn_handoff].visible);
    state.show_set_up(&mut ui, &ids, vec![Provider::Anthropic, Provider::Groq]);
    assert_eq!(state.offered_providers(), [Provider::Anthropic, Provider::Groq]);
    assert!(!ui.nodes[ids.composer_quick_row].visible, "nothing left in it");
}

#[test]
fn select_next_and_prev_session_cycles_filtered_sessions() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    assert_eq!(
        state.selected_session_id.as_deref(),
        Some("agy-parrots-0001")
    );

    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("claude-parrots-0003"),
        "in the order they stand in: what works comes before the projects"
    );
    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("agy-lore-0002")
    );
    // Wraps around to start: a folder that is folded away is no stop
    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("agy-parrots-0001")
    );
    // Prev wraps around to end
    assert_eq!(
        state.select_prev_session(&mut ui, &mut ids).as_deref(),
        Some("agy-lore-0002")
    );

    // Respects active filters (e.g. search)
    state.set_search_query(&mut ui, &mut ids, "nonexistent_xyz".into());
    assert!(state.select_next_session(&mut ui, &mut ids).is_none());
    assert!(state.select_prev_session(&mut ui, &mut ids).is_none());
}

#[test]
fn aux_pane_artifacts_and_coordination_populate_for_selected_session() {
    let png = std::env::temp_dir().join("hearth_desktop_test_aux.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (ui, ids, state) = build(sample_snapshot(png.clone()));

    assert_eq!(ui.nodes[ids.aux_tokens_total].text(), "42.1k tok");
    assert_eq!(ui.nodes[ids.aux_tok_in].text(), "In 18.0k");
    assert_eq!(ui.nodes[ids.aux_tok_out].text(), "Out 3.2k");
    assert_eq!(ui.nodes[ids.aux_tok_think].text(), "Think 4.5k");
    assert_eq!(ui.nodes[ids.aux_tok_cache].text(), "Cache 16.4k");
    assert!(ui.nodes[ids.aux_lock_badge].text().starts_with("locked"));
    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "2 images");
    assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

    let _ = std::fs::remove_file(png);
}

#[test]
fn aux_pane_does_not_attribute_other_session_artifacts_to_empty_session() {
    let png = std::env::temp_dir().join("hearth_desktop_test_aux_empty_session.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));

    // Initially the Google session with its own artifacts is selected.
    assert_eq!(state.selected_session_id.as_deref(), Some("agy-1111-2222-3333"));
    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "2 images");

    // Switching to the Claude session in the same repo (0 images of its own) must show 0 artifacts.
    state.select_session(&mut ui, &mut ids, "claude-9999-8888-7777".into());
    assert_eq!(ui.nodes[ids.aux_artifacts_count].text(), "0 images");
    assert!(ids.aux_thumb_canvases.is_empty());
    let empty_id = ui.nodes[ids.aux_artifacts_grid].children[0];
    assert_eq!(ui.nodes[empty_id].text(), "No artifacts in this session");

    let _ = std::fs::remove_file(png);
}

#[test]
fn claims_view_builds_and_renders_offscreen() {
    let png = std::env::temp_dir().join("hearth_desktop_test_claims.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    ui.size = (1366.0, 820.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    assert!(ui.nodes[ids.view_claims].visible);
    assert!(ui.nodes[ids.claims_overlap_banner].visible);
    assert_eq!(ids.claim_release_buttons.len(), 2);

    let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
    assert_eq!(pm.width(), 1366);
    let _ = std::fs::remove_file(png);
}

#[test]
fn gallery_view_builds_and_renders_offscreen() {
    let png = std::env::temp_dir().join("hearth_desktop_test_gallery.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    ui.size = (1366.0, 820.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    assert!(ui.nodes[ids.view_gallery].visible);
    assert_eq!(ids.gallery_open_buttons.len(), 2);
    assert!(state.thumbs.get(&png).and_then(|o| o.as_ref()).is_some());

    let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
    assert_eq!(pm.width(), 1366);
    let _ = std::fs::remove_file(png);
}

#[test]
fn charts_view_builds_and_renders_offscreen() {
    let png = std::env::temp_dir().join("hearth_desktop_test_charts.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    ui.size = (1366.0, 820.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
    assert!(ui.nodes[ids.view_charts].visible);

    let (_ms, pm) = render_offscreen(&mut ui, 1366, 820, 1.0);
    assert_eq!(pm.width(), 1366);
    let _ = std::fs::remove_file(png);
}

#[test]
fn quota_gauges_render_both_columns_and_all_seven_provider_rows() {
    let now = Utc::now();
    let mk = |provider, group: &str, id: &str, name: &str, window: &str, frac: f64| QuotaBucket {
        provider,
        group: group.into(),
        id: id.into(),
        name: name.into(),
        window: window.into(),
        remaining_fraction: frac,
        reset_time: Some(now + Duration::hours(3)),
        description: None,
    };
    let buckets = vec![
        mk(Provider::Google, "Gemini Models", "g-5h", "Five Hour Limit Remaining", "5h", 0.85),
        mk(Provider::Google, "Gemini Models", "g-wk", "Weekly Limit Remaining", "weekly", 0.62),
        mk(Provider::Google, "Claude & GPT", "3p-5h", "Five Hour Limit Remaining", "5h", 0.40),
        mk(Provider::Google, "Claude & GPT", "3p-wk", "Weekly Limit Remaining", "weekly", 0.15),
        mk(Provider::Anthropic, "Claude Models", "c-5h", "Claude 5h Rolling", "5h", 0.91),
        mk(Provider::Anthropic, "Claude Models", "c-7d", "Claude 7d Rolling", "weekly", 0.74),
    ];

    let (p, bg) = (DARK, DARK.surface);
    let mut th = theme_for(&p);
    th.bg = bg;
    let mut ui = Ui::new(th);
    let b_ref = buckets.clone();
    ui.custom(ui.root, Rc::new(move |c, r| draw_quota_gauges(c, r, &b_ref, &b_ref, now, &p)), Style::new().size(900.0, 210.0));
    let (_ms, pm) = render_offscreen(&mut ui, 900, 210, 1.0);
    let (pm_w, pm_h, pm_data) = (pm.width(), pm.height(), pm.data());
    let non_bg = |x0: u32, x1: u32| -> usize {
        (0..pm_h)
            .flat_map(|y| (x0..x1).map(move |x| ((y * pm_w + x) * 4) as usize))
            .filter(|&i| pm_data[i] != bg.r || pm_data[i + 1] != bg.g || pm_data[i + 2] != bg.b)
            .count()
    };
    assert!(non_bg(0, 440) > 500 && non_bg(460, 900) > 500, "both Google and Claude columns must render");

    // Single-column narrow width with empty Claude buckets renders without panic.
    let mut th_n = theme_for(&p);
    th_n.bg = bg;
    let mut ui_n = Ui::new(th_n);
    let g_only: Vec<_> = buckets.into_iter().filter(|b| b.provider == Provider::Google).collect();
    ui_n.custom(ui_n.root, Rc::new(move |c, r| draw_quota_gauges(c, r, &g_only, &g_only, now, &p)), Style::new().size(540.0, 210.0));
    let (_ms, pm_n) = render_offscreen(&mut ui_n, 540, 210, 1.0);
    assert!(pm_n.data().iter().any(|&b| b != 0));

    // All Provider::ALL variants appear in provider_rows with expected mode tags and counts.
    let mut snap = multi_repo_snapshot();
    snap.all_sessions.push(make_session("oc-001", Provider::OpenCode, "parrots", "oc", "CLI", "ok", SessionStatus::Answering, 10));
    let rows = charts::build_provider_rows(&snap);
    assert_eq!(rows.len(), Provider::ALL.len());
    for (row, &exp) in rows.iter().zip(Provider::ALL.iter()) {
        assert_eq!(row.provider, exp);
        let tag = match exp {
            Provider::Google | Provider::Anthropic => "SUB",
            Provider::OpenCode => "CLI",
            _ => "API",
        };
        assert_eq!(row.mode_tag, tag);
    }
    assert_eq!(rows.iter().find(|r| r.provider == Provider::OpenCode).unwrap().active, 1);

    let mut th_b = theme_for(&p);
    th_b.bg = bg;
    let mut ui_b = Ui::new(th_b);
    ui_b.custom(ui_b.root, Rc::new(move |c, r| draw_provider_breakdown(c, r, &rows, &p)), Style::new().size(480.0, 260.0));
    let (_ms, pm_b) = render_offscreen(&mut ui_b, 480, 260, 1.0);
    assert!(pm_b.data().chunks_exact(4).filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b).count() > 500);
}

#[test]
fn usage_view_uses_plain_wording_and_handles_empty_quota() {
    fn texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
        out.push(ui.nodes[id].text().to_string());
        ui.nodes[id].children.iter().for_each(|&c| texts(ui, c, out));
    }
    let mut snap = multi_repo_snapshot();
    snap.quota.clear();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1280.0, 760.0);
    state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
    let mut labels = Vec::new();
    texts(&ui, ids.view_charts, &mut labels);
    for expected in [
        "Tokens by project",
        "Other",
        "Providers · activity and tokens",
    ] {
        assert!(labels.iter().any(|t| t == expected), "missing {expected:?} in {labels:?}");
    }
    for stale in [
        "Tokens by Repository",
        "API/OC",
        "All Providers · Activity & Tokens",
        "What Is Left With Each Provider",
        "What Is Used With Each Provider",
        "Checking freshness…",
    ] {
        assert!(!labels.iter().any(|t| t == stale), "unexpected {stale:?} in {labels:?}");
    }
    let title = ui.nodes[ids.quota_title].text();
    assert!(
        title == "What is left with each provider" || title == "What is used with each provider",
        "unexpected quota title: {title:?}"
    );
    let (_ms, pm) = render_offscreen(&mut ui, 1280, 760, 1.0);
    assert!(pm.data().iter().any(|&b| b != 0));
}

// Minimal valid 1x1 baseline grayscale JPEG (160 bytes)
const TINY_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x01, 0x00,
    0x48, 0x00, 0x48, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
    0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
    0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D,
    0x0E, 0x12, 0x10, 0x0D, 0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
    0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF,
    0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00,
    0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00,
    0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x37, 0xFF, 0xD9,
];

#[test]
fn all_five_vector_logos_render_non_background_pixels() {
    let bg = Color::hex(0x050608);
    let p = DARK;
    let logos: Vec<(&str, Rc<dyn Fn(&mut dyn Canvas, Rect)>)> = vec![
        ("draw_hearth_emblem", Rc::new(move |c, r| draw_hearth_emblem(c, r))),
        ("draw_antigravity_logo", Rc::new(|c, r| draw_antigravity_logo(c, r))),
        ("draw_claude_logo", Rc::new(|c, r| draw_claude_logo(c, r))),
        ("draw_google_g", Rc::new(|c, r| draw_google_g(c, r))),
        ("draw_gemini_spark", Rc::new(|c, r| draw_gemini_spark(c, r))),
        ("draw_claude_burst", Rc::new(|c, r| draw_claude_burst(c, r))),
        ("draw_opencode_logo", Rc::new(|c, r| draw_opencode_logo(c, r))),
        ("draw_openrouter_logo", Rc::new(|c, r| draw_openrouter_logo(c, r))),
        ("draw_mistral_logo", Rc::new(|c, r| draw_mistral_logo(c, r))),
        ("draw_groq_logo", Rc::new(|c, r| draw_groq_logo(c, r))),
        ("draw_google_api_logo", Rc::new(|c, r| draw_google_api_logo(c, r))),
        ("draw_vercel_logo", Rc::new(|c, r| crate::logos::draw_vercel_logo(c, r))),
    ];

    for (name, draw_fn) in logos {
        let mut th = theme_for(&p);
        th.bg = bg;
        let mut ui = Ui::new(th);
        ui.custom(ui.root, draw_fn, Style::new().size(48.0, 48.0));
        let (_ms, pm) = render_offscreen(&mut ui, 48, 48, 1.0);
        let non_bg = pm
            .data()
            .chunks_exact(4)
            .filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b)
            .count();
        assert!(
            non_bg >= 120,
            "{name} expected >=120 drawn pixels on 48x48 canvas, got {non_bg}"
        );
    }
}

#[test]
fn all_seven_provider_logos_render_distinct_at_16px_and_32px() {
    let bg = Color::hex(0x050608);
    let p = DARK;

    for (dim, min_px) in [(16u32, 24usize), (32u32, 80usize)] {
        let mut rendered: Vec<(Provider, Vec<u8>)> = Vec::new();
        for &provider in Provider::ALL.iter() {
            let mut th = theme_for(&p);
            th.bg = bg;
            let mut ui = Ui::new(th);
            ui.custom(
                ui.root,
                Rc::new(move |c, r| crate::logos::draw_provider_logo(c, r, provider)),
                Style::new().size(dim as f32, dim as f32),
            );
            let (_ms, pm) = render_offscreen(&mut ui, dim, dim, 1.0);
            let non_bg = pm
                .data()
                .chunks_exact(4)
                .filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b)
                .count();
            assert!(
                non_bg >= min_px,
                "{provider:?} expected >= {min_px} non-background pixels at {dim}x{dim}, got {non_bg}"
            );
            rendered.push((provider, pm.data().to_vec()));
        }
        for i in 0..rendered.len() {
            for j in (i + 1)..rendered.len() {
                assert_ne!(
                    rendered[i].1, rendered[j].1,
                    "{:?} and {:?} rendered identically at {dim}x{dim}",
                    rendered[i].0, rendered[j].0
                );
            }
        }
    }
}

#[test]

fn decode_image_any_handles_png_jpeg_and_corrupt_fallback() {
    let png_img = decode_image_any(Path::new("sprite.png"), TINY_PNG).expect("valid 1x1 PNG");
    assert_eq!((png_img.width, png_img.height), (1, 1));

    let jpg_img =
        decode_image_any(Path::new("photo.jpg"), TINY_JPEG).expect("valid 1x1 baseline JPEG");
    assert_eq!((jpg_img.width, jpg_img.height), (1, 1));
    assert_eq!(jpg_img.rgba.len(), 4);

    assert!(decode_image_any(Path::new("broken.png"), b"not a png").is_none());
    assert!(decode_image_any(Path::new("broken.jpeg"), b"not a jpeg").is_none());

    let (mut _ui, _ids, mut state) = build(empty_snapshot());
    let missing = PathBuf::from(r"D:\code\definitely_missing_hearth_test_image.png");
    state.load_thumbnail(&missing);
    assert!(state.thumbs.get(&missing).is_some_and(|v| v.is_none()));
}

#[test]
fn gallery_deduplication_prefers_canonical_non_brain_path() {
    let base = std::env::temp_dir().join(format!("hearth_dedup_{}", std::process::id()));
    let brain_dir = base.join("brain").join("session-123");
    let nano_dir = base.join("nano");
    std::fs::create_dir_all(&brain_dir).expect("mkdir brain");
    std::fs::create_dir_all(&nano_dir).expect("mkdir nano");

    let brain_copy = brain_dir.join("roof_tile_1760000000000.png");
    let canon_copy = nano_dir.join("roof_tile.png");
    std::fs::write(&brain_copy, TINY_PNG).expect("write brain copy");
    std::fs::write(&canon_copy, TINY_PNG).expect("write canon copy");

    assert_eq!(canonical_gallery_stem(&brain_copy), "roof_tile");
    assert_eq!(canonical_gallery_stem(&canon_copy), "roof_tile");

    let now = Utc::now();
    let make_img = |path: PathBuf, name: &str| GalleryImage {
        path,
        name: name.into(),
        repo: "parrots".into(),
        provider: Provider::Google,
        session_id: "agy-1".into(),
        prompt: "Roof texture".into(),
        modified_at: Some(now),
    };

    let res1 = deduplicate_gallery(vec![
        make_img(brain_copy.clone(), "roof_tile_1760000000000.png"),
        make_img(canon_copy.clone(), "roof_tile.png"),
    ]);
    assert_eq!(res1.len(), 1);
    assert_eq!(res1[0].path, canon_copy);

    let res2 = deduplicate_gallery(vec![
        make_img(canon_copy.clone(), "roof_tile.png"),
        make_img(brain_copy.clone(), "roof_tile_1760000000000.png"),
    ]);
    assert_eq!(res2.len(), 1);
    assert_eq!(res2[0].path, canon_copy);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn format_quota_summary_and_compact_variants() {
    let now = Utc::now();
    assert_eq!(
        format_quota_summary(&[], now),
        "Quota: click Quota to refresh"
    );
    assert_eq!(format_quota_compact(&[]), "Quota --");

    let b5 = QuotaBucket {
        provider: Provider::Google,
        group: "Gemini".into(),
        id: "gemini-5h".into(),
        name: "Five Hour".into(),
        window: "5h".into(),
        remaining_fraction: 0.72,
        reset_time: Some(now + Duration::minutes(45)),
        description: None,
    };
    let bw = QuotaBucket {
        provider: Provider::Google,
        group: "Gemini".into(),
        id: "gemini-weekly".into(),
        name: "Weekly".into(),
        window: "weekly".into(),
        remaining_fraction: 0.88,
        reset_time: Some(now + Duration::days(3)),
        description: None,
    };

    let s5 = format_quota_summary(std::slice::from_ref(&b5), now);
    assert!(s5.starts_with("5h 72% left ("), "got {s5}");

    let sw = format_quota_summary(std::slice::from_ref(&bw), now);
    assert_eq!(sw, "Wk 88% left");

    let both = format_quota_summary(&[b5.clone(), bw.clone()], now);
    assert!(both.contains("5h 72% left (") && both.contains(" · Wk 88% left"), "got {both}");

    assert_eq!(format_quota_compact(&[b5, bw]), "5h 72% · Wk 88%");
}

#[test]
fn quota_freshness_formats_live_stale_and_uncached_states() {
    let now = Utc::now();

    let (txt, stale) = charts::format_quota_freshness(
        Some(now - Duration::minutes(2)),
        Some(now - Duration::minutes(1)),
        false,
        now,
    );
    assert!(!stale);
    assert!(txt.contains("Antigravity read 2m ago"), "got {txt}");
    assert!(txt.contains("Claude read 1m ago"), "got {txt}");

    let (txt, stale) = charts::format_quota_freshness(
        Some(now - Duration::hours(3) - Duration::minutes(40)),
        None,
        true,
        now,
    );
    assert!(stale);
    assert!(txt.contains("Antigravity read 3h 40m ago"), "got {txt}");
    assert!(txt.contains("Claude estimated"), "got {txt}");

    let (txt, stale) = charts::format_quota_freshness(
        None,
        Some(now - Duration::minutes(45)),
        false,
        now,
    );
    assert!(stale);
    assert!(txt.contains("Antigravity not read yet"), "got {txt}");
    assert!(txt.contains("Claude read 45m ago"), "got {txt}");
}

#[test]
fn theme_provider_and_status_colors_all_variants() {
    let p = DARK;
    let (g_ink, g_bg, g_hov) = provider_colors(Provider::Google, &p);
    let (a_ink, a_bg, a_hov) = provider_colors(Provider::Anthropic, &p);
    assert_eq!(g_ink, p.google);
    assert_eq!(g_bg, p.google_soft);
    assert_eq!(g_hov, p.google_hover);
    assert_eq!(a_ink, p.anthropic);
    assert_eq!(a_bg, p.anthropic_soft);
    assert_eq!(a_hov, p.anthropic_hover);
    assert_ne!(g_ink, a_ink);
    assert_eq!(provider_colors(Provider::OpenCode, &p).0, p.opencode);
    assert_eq!(provider_colors(Provider::OpenRouter, &p).0, p.openrouter);
    assert_eq!(provider_colors(Provider::Mistral, &p).0, p.mistral);
    assert_eq!(provider_colors(Provider::Groq, &p).0, p.groq);
    assert_eq!(provider_colors(Provider::GoogleApi, &p).0, p.google_api);
    assert_eq!(provider_colors(Provider::Vercel, &p).0, p.vercel);
    let all_inks: Vec<Color> = Provider::ALL
        .iter()
        .map(|&pr| provider_colors(pr, &p).0)
        .collect();
    for i in 0..all_inks.len() {
        for j in (i + 1)..all_inks.len() {
            assert_ne!(all_inks[i], all_inks[j], "duplicate provider accent color");
        }
    }

    assert_eq!(calm_status_colors(&SessionStatus::Answering, &p), (p.green, p.green_bg));
    assert_eq!(
        calm_status_colors(&SessionStatus::ToolUse("Bash".into()), &p),
        (p.body, p.surface_alt)
    );
    assert_eq!(
        calm_status_colors(&SessionStatus::Waiting, &p),
        (p.ember_bright, p.ember_soft)
    );
    assert_eq!(calm_status_colors(&SessionStatus::Idle, &p), (p.muted, p.idle_bg));
    assert_eq!(
        calm_status_colors(&SessionStatus::Error("boom".into()), &p),
        (p.red, p.red_bg)
    );
}

#[test]
fn hidpi_all_views_and_partial_repaint_equals_full_repaint() {
    let png = std::env::temp_dir().join("hearth_desktop_test_hidpi.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));

    let (w, h, scale) = (1024u32, 640u32, 1.5f32);
    ui.size = (w as f32 / scale, h as f32 / scale);

    for mode in [
        ViewMode::Focus,
        ViewMode::Gallery,
        ViewMode::Anvil,
        ViewMode::Claims,
        ViewMode::Charts,
        ViewMode::Settings,
    ] {
        state.switch_view(&mut ui, &mut ids, mode);
        let (_ms, pm) = render_offscreen(&mut ui, w, h, scale);
        assert_eq!((pm.width(), pm.height()), (w, h));
        assert!(pm.data().iter().any(|&b| b != 0));
    }

    // Verify partial repaint (repaint_damage) matches full repaint after localized update
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.damage_all();
    let (_ms, mut partial_pm) = render_offscreen(&mut ui, w, h, scale);
    ui.layout();
    let _ = ui.take_damage();

    state.toast = Some("Partial repaint verified".into());
    state.refresh_banner(&mut ui, &ids);
    let (rects, px) = hyperpane::skia::repaint_damage(&mut ui, &mut partial_pm, scale);
    assert!(rects > 0 && px > 0, "expected non-empty damage: rects={rects}, px={px}");

    let (_ms, full_pm) = render_offscreen(&mut ui, w, h, scale);
    assert_eq!(
        partial_pm.data(),
        full_pm.data(),
        "partial repaint pixels must match full repaint at 1.5x HiDPI"
    );

    let _ = std::fs::remove_file(png);
}

#[test]
fn settings_view_builds_and_renders_offscreen() {
    let mut cfg = HearthConfig::default();
    cfg.google.default_model = "gemini-4-neon-high".into();
    cfg.google.default_effort = "xhigh".into();
    cfg.anthropic.default_model = "claude-opus-5-5".into();
    cfg.anthropic.skip_permissions_headless = true;
    cfg.code_roots = vec![r"D:\code".into(), r"D:\projects".into()];
    cfg.poll_interval_secs = 5;
    cfg.terminal = hearth_core::TerminalPreference::WezTerm;

    let diag = sample_diagnostics();

    let (mut ui, mut ids, mut state) =
        build_with_config(multi_repo_snapshot(), cfg, diag, true);
    ui.size = (1420.0, 860.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Settings);
    assert_eq!(state.view, ViewMode::Settings);
    assert!(ui.nodes[ids.view_settings].visible);
    assert!(!ui.nodes[ids.view_focus].visible);
    assert!(ui.nodes[ids.sidebar_threads_section].visible);

    // How the assistants, the keys and the tools are doing.
    let said = |id: Id| ui.nodes[id].text().to_string();
    let program = |of| said(ids.set.opt(SetKey::Of(of, SetPart::Program)).help);
    for of in [Provider::Google, Provider::Anthropic, Provider::OpenCode] {
        assert_eq!(said(ids.set.assistant(of).pill), "Ready");
        assert!(!ui.nodes[ids.set.assistant(of).fix].visible, "nothing to put right");
    }
    assert!(program(Provider::Anthropic).contains("claude.exe") && program(Provider::Anthropic).contains("2.1.40"));
    assert_eq!(said(ids.set.mcp_pill), "Connected");
    assert!(!ui.nodes[ids.set.mcp_link].visible);
    assert_eq!(said(ids.set.opt(SetKey::WezTerm).help), "Found on this PC");
    assert_eq!(said(ids.set.lore_pill), "Lore linked");
    assert_eq!(said(ids.set.lore_words), "What your team knows, for Claude, with 3 skills");
    let row = |of| ids.set.key_rows.iter().find(|(p, ..)| *p == of).unwrap();
    assert_eq!((said(row(Provider::OpenRouter).2), said(row(Provider::OpenRouter).3)), (hearth_core::key_vault::NAME.to_string(), "Key found".to_string()));
    assert!(!ui.nodes[row(Provider::Groq).3].visible, "with no key its button says so");
    let keys = ids.set.pages.iter().find(|p| p.page == SetPage::Keys).unwrap();
    assert_eq!(said(keys.count), "1");

    // Every control holds what the config says.
    for opt in &ids.set.opts {
        assert_eq!(state.setting_in_control(&ui, &ids, opt.key), read_setting(opt.key, &state.config), "{:?}", opt.key);
    }
    assert_eq!(read_setting(SetKey::Of(Provider::Google, SetPart::Effort), &state.config), SetVal::Pick(2), "the level in the model's name");
    assert_eq!(read_setting(SetKey::Of(Provider::Anthropic, SetPart::Ask), &state.config), SetVal::Pick(1));
    assert_eq!(read_setting(SetKey::ProjectFolders, &state.config), SetVal::Text(r"D:\code; D:\projects".into()));

    let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!((pm.width(), pm.height()), (1420, 860));
    assert!(pm.data().iter().any(|&b| b != 0));
    if let Some(folder) = std::env::var_os("HEARTH_PICKER_SHOTS") {
        let to = std::path::Path::new(&folder).join("settings.png");
        crate::platform_os::write_png(&to, pm.width(), pm.height(), pm.data()).unwrap();
    }
}

/// The quota gauges' painter places its rows from literal offsets: at 150% (text 150% too) they must sit 1.5×
/// as far down, or the zoomed text runs into the bars.
#[test]
fn quota_gauges_place_their_rows_at_the_zoom() {
    let now = Utc::now();
    let mk = |id: &str, window: &str, frac: f64| QuotaBucket {
        provider: Provider::Google,
        group: "Gemini Models".into(),
        id: id.into(),
        name: format!("{window} limit"),
        window: window.into(),
        remaining_fraction: frac,
        reset_time: Some(now + Duration::hours(3)),
        description: None,
    };
    let buckets = vec![mk("a", "5h", 0.8), mk("b", "weekly", 0.6), mk("c", "5h", 0.4), mk("d", "weekly", 0.2)];
    let (p, bg) = (DARK, DARK.surface);
    // The lowest painted row in the Google column.
    let lowest = |z: f32| -> f32 {
        crate::theme::set_zoom(z);
        hyperpane::text::set_text_scale(z);
        let mut th = theme_for(&p);
        th.bg = bg;
        let mut ui = Ui::new(th);
        let (w, h) = ((900.0 * z).round(), (210.0 * z).round());
        let b = buckets.clone();
        ui.custom(ui.root, Rc::new(move |c, r| draw_quota_gauges(c, r, &b, &b, now, &p)), Style::new().size(w, h));
        let (_ms, pm) = render_offscreen(&mut ui, w as u32, h as u32, 1.0);
        let (pw, ph, d) = (pm.width(), pm.height(), pm.data());
        let painted = |y: u32| (0..pw / 2 - 20).any(|x| {
            let i = ((y * pw + x) * 4) as usize;
            d[i] != bg.r || d[i + 1] != bg.g || d[i + 2] != bg.b
        });
        (0..ph).rev().find(|&y| painted(y)).unwrap_or(0) as f32
    };
    let at_100 = lowest(1.0);
    let at_150 = lowest(1.5);
    crate::theme::set_zoom(1.0);
    hyperpane::text::set_text_scale(1.0);
    assert!(at_100 > 150.0, "four rows reach down the gauge: {at_100}");
    assert!((at_150 - at_100 * 1.5).abs() <= 3.0, "the rows scale with the zoom: {at_150} vs {}", at_100 * 1.5);
}

/// Cosmin: "my prompt looks smaller than the answer". The same sentence as a prompt (in the bubble) and as a
/// reply must come out the same height, width and ink weight on screen.
#[test]
fn a_prompt_reads_at_the_same_size_and_weight_as_a_reply() {
    const SENT: &str = "Hearth keeps every session in one calm window";
    let now = Utc::now();
    let mut snap = multi_repo_snapshot();
    let mut s = make_session("bubble", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Bubble", SENT, SessionStatus::Idle, 5);
    s.recent_messages = ["user", "assistant"]
        .into_iter()
        .map(|role| hearth_core::MessagePreview { role: role.into(), text: SENT.into(), timestamp: Some(now), tool_name: None })
        .collect();
    snap.all_sessions.insert(0, s);
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.open_session_in_focus(&mut ui, &mut ids, "bubble".into());
    ui.layout();
    let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
    let (pw, d) = (pm.width(), pm.data());
    let paras: Vec<Rect> = (0..ui.nodes.len())
        .filter(|&id| ui.nodes[id].visible && matches!(&ui.nodes[id].kind, Kind::Paragraph(p) if p.text() == SENT))
        .map(|id| ui.nodes[id].rect)
        .collect();
    assert_eq!(paras.len(), 2, "one prompt and one reply paragraph");
    // (ink height, ink width, ink weight) of the text in `r`, against its own background.
    let measure = |r: Rect| -> (u32, u32, f32) {
        let lum = |x: u32, y: u32| {
            let i = ((y * pw + x) * 4) as usize;
            0.2126 * d[i] as f32 + 0.7152 * d[i + 1] as f32 + 0.0722 * d[i + 2] as f32
        };
        let (x0, y0, x1, y1) = (r.x.ceil() as u32, r.y.ceil() as u32, r.right().floor() as u32, r.bottom().floor() as u32);
        let bg = lum(x1 - 1, y0);
        let (mut top, mut bot, mut left, mut right, mut weight) = (u32::MAX, 0, u32::MAX, 0, 0.0);
        for y in y0..y1 {
            for x in x0..x1 {
                let dl = (lum(x, y) - bg).abs();
                weight += dl;
                if dl > 40.0 {
                    (top, bot, left, right) = (top.min(y), bot.max(y), left.min(x), right.max(x));
                }
            }
        }
        (bot.saturating_sub(top) + 1, right.saturating_sub(left) + 1, weight)
    };
    // Node ids are reused, so tell them apart by place: the prompt sits inset in its bubble.
    let (prompt, reply) = if paras[0].x > paras[1].x { (paras[0], paras[1]) } else { (paras[1], paras[0]) };
    let (a, b) = (measure(prompt), measure(reply));
    assert!(a.0.abs_diff(b.0) <= 1, "same text height: prompt {a:?} vs reply {b:?}");
    assert!(a.1.abs_diff(b.1) <= 2, "same text width: {a:?} vs {b:?}");
    assert!((a.2 / b.2 - 1.0).abs() < 0.12, "same ink weight: {a:?} vs {b:?}");
}

/// A reply's block is sized from its parts: its last child must end exactly at the block's bottom padding
/// (the head row is 22 px; sizing it as 20 cut 2 px off every reply).
#[test]
fn a_reply_block_is_exactly_as_tall_as_its_contents() {
    const SENT: &str = "One reply paragraph that wraps onto a second line when the feed is narrow enough to need it";
    let mut snap = multi_repo_snapshot();
    let s = make_session("reply", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Reply", SENT, SessionStatus::Idle, 5);
    snap.all_sessions.insert(0, s);
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1020.0, 640.0);
    state.open_session_in_focus(&mut ui, &mut ids, "reply".into());
    ui.layout();
    let para = (0..ui.nodes.len())
        .find(|&id| matches!(&ui.nodes[id].kind, Kind::Paragraph(p) if p.text() == SENT))
        .expect("the reply paragraph");
    let block = ui.nodes[para].parent.expect("its block");
    let last = *ui.nodes[block].children.last().unwrap();
    let want = ui.nodes[last].rect.bottom() + ui.nodes[block].style.pad[3];
    assert!((ui.nodes[block].rect.bottom() - want).abs() < 0.5, "{} vs {want}", ui.nodes[block].rect.bottom());
}

/// A Claude transcript's harness notice (a `<task-notification>` user turn) shows as one quiet line, its whole
/// text kept for Copy; the person's own prompt beside it stays a prompt.
#[test]
fn a_harness_notice_in_a_user_turn_renders_as_one_line_not_a_bubble_of_xml() {
    const NOTE: &str = "<task-notification>\n<task-id>bq1x</task-id>\n<status>completed</status>\n<summary>Claude-plan quota report and pick rule</summary>\n<usage>total_tokens: 41230\nduration_ms: 81234</usage>\n<output-file>C:\\Temp\\bq1x.output</output-file>\n</task-notification>";
    const PROMPT: &str = "Now pick the cheaper plan";
    let now = Utc::now();
    let mut snap = multi_repo_snapshot();
    let mut s = make_session("notes", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Notes", "ok", SessionStatus::Idle, 5);
    s.recent_messages = [("user", NOTE), ("user", PROMPT), ("assistant", "Done.")]
        .into_iter()
        .map(|(role, text)| hearth_core::MessagePreview { role: role.into(), text: text.into(), timestamp: Some(now), tool_name: None })
        .collect();
    snap.all_sessions.insert(0, s);
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.open_session_in_focus(&mut ui, &mut ids, "notes".into());
    ui.layout();
    let notice = (0..ui.nodes.len()).find(|&id| ui.nodes[id].visible && ui.name(id) == Some("Harness notice")).expect("the notice line");
    let texts: Vec<&str> = ui.nodes[notice].children.iter().map(|&c| ui.nodes[c].text()).collect();
    assert!(texts.contains(&"Task finished: Claude-plan quota report and pick rule · completed"), "{texts:?}");
    assert!(ui.nodes[notice].rect.h <= 28.5, "one line, not a bubble");
    let xml_shown = (0..ui.nodes.len()).any(|id| match &ui.nodes[id].kind {
        Kind::Paragraph(p) => p.text().contains("<status>"),
        _ => ui.nodes[id].text().contains("<status>"),
    });
    assert!(!xml_shown, "no raw XML on screen");
    assert!(ids.message_copy_buttons.iter().any(|(_, t)| t == NOTE), "Copy keeps the whole notice");
    let prompt = (0..ui.nodes.len()).any(|id| matches!(&ui.nodes[id].kind, Kind::Paragraph(p) if p.text() == PROMPT));
    assert!(prompt, "the person's own prompt is still a prompt");
    let mut said = Vec::new();
    let mut inside = vec![ids.insp_messages_list];
    while let Some(id) = inside.pop() {
        said.push(ui.nodes[id].text().to_string());
        inside.extend(&ui.nodes[id].children);
    }
    assert!(!said.iter().any(|t| t == "just now" || t.ends_with(" ago")), "no message says its age: {said:?}");
}

#[test]
fn a_message_sent_from_hearth_shows_in_its_conversation_waiting_and_then_read() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let sid = state.selected_session_id.clone().expect("a session is selected");
    let mail = |to: &str, read: bool| hearth_core::AgentMessage {
        id: 7,
        from_provider: None,
        from_session_id: None,
        to_provider: None,
        to_session_id: to.into(),
        repo: None,
        body: "please look at **this**".into(),
        created_at: Utc::now(),
        read_at: read.then(Utc::now),
        needs_action: Default::default(),
        depth: 0,
        sender: Default::default(),
        from_person: false,
    };
    let shown = |ui: &Ui, what: &str| (0..ui.nodes.len()).any(|id| ui.nodes[id].text().contains(what));
    state.set_sent_mail(vec![mail("another-session", false)]);
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(!shown(&ui, "sent from Hearth"), "only in its own conversation");
    state.set_sent_mail(vec![mail(&sid, false)]);
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(shown(&ui, "sent from Hearth, waits for its next turn"));
    state.set_sent_mail(vec![mail(&sid, true)]);
    state.refresh_inspector(&mut ui, &mut ids);
    assert!(shown(&ui, "sent from Hearth, read at "));
}

#[test]
fn cross_agent_mail_shows_inline_in_conversation_with_clickable_peer() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let sid = state.selected_session_id.clone().expect("a session is selected");
    let other = state
        .snapshot
        .all_sessions
        .iter()
        .find(|s| s.id != sid)
        .expect("another session exists")
        .clone();
    let make_msg = |id: i64, from: &str, to: &str, body: &str| hearth_core::AgentMessage {
        id,
        from_provider: Some(Provider::Anthropic),
        from_session_id: Some(from.into()),
        to_provider: Some(Provider::Google),
        to_session_id: to.into(),
        repo: Some(other.repo.clone()),
        body: body.into(),
        created_at: Utc::now(),
        read_at: None,
        needs_action: Default::default(),
        depth: 0,
        sender: Default::default(),
        from_person: false,
    };
    let shown = |ui: &Ui, what: &str| (0..ui.nodes.len()).any(|id| ui.nodes[id].text().contains(what));

    state.set_agent_mail(vec![
        make_msg(10, "unrelated-a", "unrelated-b", "secret unrelated chatter"),
        make_msg(11, &other.id, &sid, "Here is the Hyperpane status update."),
        make_msg(12, &sid, &other.id, "Thanks, picked it up."),
    ]);
    state.refresh_inspector(&mut ui, &mut ids);

    assert!(!shown(&ui, "secret unrelated chatter"), "unrelated mail stays out");
    assert!(shown(&ui, "Here is the Hyperpane status update."));
    assert!(shown(&ui, "Thanks, picked it up."));
    assert!(shown(&ui, "From") && shown(&ui, "Sent to"));
    assert_eq!(
        ids.mail_session_buttons.iter().filter(|(_, target)| *target == other.id).count(),
        2,
        "both incoming and outgoing cards link directly to the peer session"
    );
}

#[test]
fn a_session_open_elsewhere_offers_continue_here_and_asks_before_it_ends_it_there() {
    let mut snap = multi_repo_snapshot();
    let mut s = make_session("else", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Else", "hi", SessionStatus::Idle, 5);
    s.live = Some(hearth_core::model::LiveState { status: hearth_core::model::LiveStatus::Idle, since: None, name: None, asks: false });
    snap.all_sessions.insert(0, s);
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1020.0, 640.0);
    state.open_session_in_focus(&mut ui, &mut ids, "else".into());
    ui.layout();
    let row = ids.elsewhere;
    let card = ui.nodes[ui.nodes[row.go].parent.unwrap()].rect;
    assert!(card.h > 20.0 && ui.nodes[row.go].rect.right() <= card.right() + 0.5, "{card:?}");
    assert_eq!(ui.nodes[row.go].text(), "Continue here");
    assert_eq!(state.handle_elsewhere(&mut ui, &ids, row.go), None, "asks first");
    assert_eq!(ui.nodes[row.go].text(), "End it there");
    assert_eq!(state.handle_elsewhere(&mut ui, &ids, row.cancel), None);
    assert_eq!(state.handle_elsewhere(&mut ui, &ids, row.go), None);
    assert_eq!(state.handle_elsewhere(&mut ui, &ids, row.go).as_deref(), Some("else"));
    state.ended_elsewhere(&mut ui, &ids, "else");
    ui.layout();
    assert!(!ui.nodes[ui.nodes[row.go].parent.unwrap()].visible, "gone once Hearth has it");
}

#[test]
fn an_expired_claude_login_shows_as_a_notice_with_one_sign_in_button() {
    let show = |text: &str| {
        let mut snap = multi_repo_snapshot();
        let mut s = make_session("login", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Login", "ok", SessionStatus::Idle, 5);
        let message = |role: &str, text: &str| hearth_core::MessagePreview { role: role.into(), text: text.into(), timestamp: Some(Utc::now()), tool_name: None };
        s.recent_messages = vec![message("user", "hello"), message("assistant", text)];
        snap.all_sessions.insert(0, s);
        let (mut ui, mut ids, mut state) = build(snap);
        ui.size = (1420.0, 860.0);
        state.open_session_in_focus(&mut ui, &mut ids, "login".into());
        ui.layout();
        ids.login_buttons.len()
    };
    assert_eq!(show("Failed to authenticate: this login reached its time limit. Run `claude auth login` to sign in again."), 1);
    assert_eq!(show("The shader is fixed."), 0);
}

/// A conversation of `said` (role, text) in a session with this status, open in a window `w` wide.
fn talk(said: &[(&str, &str)], status: SessionStatus, w: f32) -> (Ui, Ids, RelayUiState) {
    let mut snap = multi_repo_snapshot();
    let mut s = make_session("talk", Provider::Anthropic, "hearth", "Claude Opus 4.6", "Talk", "ok", status, 5);
    let at = Utc::now() - chrono::Duration::minutes(5);
    let message = |(i, (role, text)): (usize, &(&str, &str))| hearth_core::MessagePreview {
        role: role.to_string(),
        text: text.to_string(),
        timestamp: Some(at + chrono::Duration::seconds(i as i64)),
        tool_name: (*role == "tool").then(|| text.split(" \u{b7} ").next().unwrap().to_string()),
    };
    s.recent_messages = said.iter().enumerate().map(message).collect();
    snap.all_sessions.insert(0, s);
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (w, if w < 1200.0 { 640.0 } else { 860.0 });
    state.open_session_in_focus(&mut ui, &mut ids, "talk".into());
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    ui.layout();
    (ui, ids, state)
}

/// Every text that shows under `id`.
fn shown_texts(ui: &Ui, id: Id) -> Vec<String> {
    let mut out = Vec::new();
    let mut left = vec![id];
    while let Some(id) = left.pop() {
        if ui.nodes[id].visible {
            out.extend(Some(ui.nodes[id].text().to_string()).filter(|t| !t.is_empty()));
            left.extend(ui.nodes[id].children.iter().rev());
        }
    }
    out
}

/// A fold's line stands in a row of its block.
fn block_of(ui: &Ui, line: Id) -> Id {
    ui.nodes[ui.nodes[line].parent.unwrap()].parent.unwrap()
}

#[test]
fn a_thought_is_one_line_until_it_is_opened_and_then_all_of_it_shows() {
    let thought: String = (0..900).map(|i| format!("word{i}{}", if i % 60 == 59 { "\n\n" } else { " " })).collect();
    let (mut ui, mut ids, mut state) = talk(&[("user", "Go on"), ("thinking", &thought), ("assistant", "Done.")], SessionStatus::Idle, 1420.0);
    let line = state.fold_lines()[0];
    assert!(ui.nodes[line].text().starts_with("\u{25b8} Thought \u{b7} word0 word1"), "{}", ui.nodes[line].text());
    assert!(ui.name(line).unwrap().starts_with("Show the thought: word0"));
    let block = block_of(&ui, line);
    assert!((24.0..=26.5).contains(&ui.nodes[block].rect.h), "{:?}", ui.nodes[block].rect);
    assert!(ui.nodes[block].style.border.is_none() && ui.nodes[block].style.fill.is_none(), "a quiet line, no card");

    // With the keyboard on it.
    ui.focus(Some(line), true);
    assert!(state.handle_feed_fold_click(&mut ui, &mut ids, line));
    ui.layout();
    let line = state.fold_lines()[0];
    assert_eq!((ui.nodes[line].text(), ui.name(line)), ("\u{25be} Thought", Some("Fold the thought")));
    assert!(ui.focused == Some(line) && ui.focus_visible, "the keyboard stays on it");
    let block = block_of(&ui, line);
    let texts = ui.selectable_in(block);
    assert_eq!(texts.iter().map(|&t| ui.selectable_text(t)).collect::<Vec<_>>(), [thought.trim()], "whole, and it can be selected");
    let target = ids.context_targets.get(&block);
    assert!(matches!(target, Some(ContextMenuTarget::FeedMessage { text, .. }) if *text == thought), "Copy has all of it");

    assert!(state.handle_feed_fold_click(&mut ui, &mut ids, line));
    ui.layout();
    assert!(ui.nodes[block_of(&ui, state.fold_lines()[0])].rect.h <= 26.5);
    let send = ids.btn_send;
    assert!(!state.handle_feed_fold_click(&mut ui, &mut ids, send), "other buttons are not its business");
}

#[test]
fn an_opened_thought_is_never_cut_at_any_zoom_or_width() {
    let thought = "A thought that goes on over some lines, with a_rather_long_name_in_it. ".repeat(40);
    for zoom in [0.8, 1.0, 1.1, 1.25, 1.5] {
        crate::theme::set_zoom(zoom);
        hyperpane::text::set_text_scale(zoom);
        for w in [1020.0, 1420.0] {
            let (mut ui, mut ids, mut state) = talk(&[("thinking", &thought), ("assistant", "Done.")], SessionStatus::Idle, w);
            let line = state.fold_lines()[0];
            state.handle_feed_fold_click(&mut ui, &mut ids, line);
            let block = block_of(&ui, state.fold_lines()[0]);
            let text = ui.selectable_in(block)[0];
            let (Kind::Paragraph(para), Len::Px(wide), Len::Px(high), Len::Px(all)) = (&ui.nodes[text].kind, ui.nodes[text].style.w, ui.nodes[text].style.h, ui.nodes[block].style.h) else {
                panic!("sizes are given")
            };
            let need = crate::theme::para_height(para, wide);
            assert!(high >= need + 2.0 && all >= 30.0 + high, "{zoom} {w}: {need} in {high} in {all}");
        }
    }
    crate::theme::set_zoom(1.0);
    hyperpane::text::set_text_scale(1.0);
}

#[test]
fn a_thought_past_32_kb_shows_its_beginning_and_says_so() {
    let thought = "Round and round it goes. ".repeat(4_000);
    let (mut ui, mut ids, mut state) = talk(&[("thinking", &thought)], SessionStatus::Idle, 1420.0);
    let line = state.fold_lines()[0];
    state.handle_feed_fold_click(&mut ui, &mut ids, line);
    let texts = shown_texts(&ui, block_of(&ui, state.fold_lines()[0]));
    assert!(texts[1].len() > 32_000 && texts[1].len() <= 32 * 1024, "{}", texts[1].len());
    assert!(texts[2].starts_with("The first 32 KB of 98 KB."), "{}", texts[2]);
}

#[test]
fn a_run_of_tools_is_one_line_that_opens_to_every_call_and_stays_open() {
    let said = [("user", "Go on"), ("tool", "read_file \u{b7} a.rs"), ("tool", "run_command \u{b7} git status")];
    let (mut ui, mut ids, mut state) = talk(&said, SessionStatus::Idle, 1420.0);
    let line = state.fold_lines()[0];
    assert_eq!(ui.nodes[line].text(), "\u{25b8} 2 tools \u{b7} read_file, run_command");
    assert_eq!(ui.name(line), Some("Show 2 tools \u{b7} read_file, run_command"));
    assert_eq!(shown_texts(&ui, block_of(&ui, line)).len(), 1);
    assert!(ui.nodes[block_of(&ui, line)].rect.h <= 26.5);
    state.handle_feed_fold_click(&mut ui, &mut ids, line);
    let open = |ui: &Ui, state: &RelayUiState| shown_texts(ui, block_of(ui, state.fold_lines()[0]));
    assert_eq!(open(&ui, &state), ["\u{25be} 2 tools \u{b7} read_file, run_command", "read_file \u{b7} a.rs", "run_command \u{b7} git status"]);

    // More calls come: it is still open, with them in it.
    let talk = state.snapshot.all_sessions.iter_mut().find(|s| s.id == "talk").unwrap();
    let last = talk.recent_messages.last().unwrap().clone();
    for text in ["read_file \u{b7} b.rs", "read_file \u{b7} c.rs"] {
        talk.recent_messages.push(hearth_core::MessagePreview { text: text.into(), tool_name: Some("read_file".into()), ..last.clone() });
    }
    state.refresh_inspector(&mut ui, &mut ids);
    assert_eq!(open(&ui, &state).len(), 5);
}

#[test]
fn opening_something_keeps_the_reader_where_they_are() {
    let long = "A line of the answer that goes on for a while. ".repeat(30);
    let thought = "I look at it from every side. ".repeat(80);
    let said = ["assistant", "assistant", "thinking", "assistant", "assistant"].map(|role| (role, if role == "thinking" { thought.as_str() } else { long.as_str() }));
    let (mut ui, mut ids, mut state) = talk(&said, SessionStatus::Idle, 1020.0);
    let list = ids.insp_messages_list;
    for start in [120.0, 1e9] {
        set_list_scroll(&mut ui, list, start);
        ui.layout();
        let y = |ui: &Ui, state: &RelayUiState| ui.nodes[state.fold_lines()[0]].rect.y;
        let (scroll, before) = (get_list_scroll(&ui, list), y(&ui, &state));
        // Opened, then folded.
        for _ in 0..2 {
            let line = state.fold_lines()[0];
            ui.focus(Some(line), false);
            set_list_scroll(&mut ui, list, scroll);
            state.handle_feed_fold_click(&mut ui, &mut ids, line);
            ui.layout();
            assert!((y(&ui, &state) - before).abs() < 1.0, "from {start}: {before} then {}", y(&ui, &state));
        }
    }
}

#[test]
fn a_thought_shows_its_last_lines_while_the_agent_has_it_and_folds_when_it_answers() {
    use hearth_core::{RunControl, RunEvent};
    let thought: String = (0..400).map(|i| format!("word{i} ")).collect();
    let said = [("user", "Go on"), ("thinking", thought.as_str())];
    let (mut ui, mut ids, mut state) = talk(&said, SessionStatus::Idle, 1420.0);
    assert!(ui.nodes[state.fold_lines()[0]].text().starts_with("\u{25b8} Thought"), "nobody works: it is over");
    let start = |ui: &mut Ui, ids: &mut Ids, state: &mut RelayUiState| {
        let (tx, rx) = mpsc::channel();
        let mut run = ActiveRun::new(Provider::Anthropic, "hearth".into(), Some("talk".into()), RunControl::new());
        (run.prompt, run.sent_at) = ("Go on".into(), Utc::now() - chrono::Duration::minutes(6));
        state.runs.start(run, rx);
        state.refresh_inspector(ui, ids);
        tx
    };
    let tx = start(&mut ui, &mut ids, &mut state);
    let line = state.fold_lines()[0];
    let texts = shown_texts(&ui, block_of(&ui, line));
    assert_eq!(texts[0], "\u{25be} Thinking");
    assert!(texts[1].starts_with('\u{2026}') && texts[1].ends_with("word399") && !texts[1].contains("word9 "), "{texts:?}");
    let Len::Px(h) = ui.nodes[block_of(&ui, line)].style.h else { panic!("its height is given") };
    assert!(h < 140.0, "a few lines: {h}");

    // The answer begins: it folds where it stands, and nothing above is built again.
    let builds = state.feed_builds;
    tx.send(RunEvent::Delta("The borders are one pixel now.".into())).unwrap();
    state.runs.drain();
    std::thread::sleep(std::time::Duration::from_millis(80));
    state.draw_live_answer(&mut ui, &ids);
    assert_eq!((state.feed_builds, state.fold_lines()[0]), (builds, line));
    assert!(ui.nodes[line].text().starts_with("\u{25b8} Thought \u{b7} word0"), "{}", ui.nodes[line].text());
    assert_eq!(shown_texts(&ui, block_of(&ui, line)).len(), 1);
    // And its line opens it, as any other.
    assert!(state.handle_feed_fold_click(&mut ui, &mut ids, line));
    assert_eq!(shown_texts(&ui, block_of(&ui, state.fold_lines()[0])), ["\u{25be} Thought", thought.trim()]);

    // One that was opened while it was thought stays open.
    let (mut ui, mut ids, mut state) = talk(&said, SessionStatus::Idle, 1420.0);
    let tx = start(&mut ui, &mut ids, &mut state);
    let line = state.fold_lines()[0];
    state.handle_feed_fold_click(&mut ui, &mut ids, line);
    let whole = |ui: &Ui, state: &RelayUiState| shown_texts(ui, block_of(ui, state.fold_lines()[0]));
    assert_eq!(whole(&ui, &state), ["\u{25be} Thinking", thought.trim()]);
    tx.send(RunEvent::Delta("The borders are one pixel now.".into())).unwrap();
    state.runs.drain();
    std::thread::sleep(std::time::Duration::from_millis(80));
    state.draw_live_answer(&mut ui, &ids);
    assert_eq!(whole(&ui, &state), ["\u{25be} Thought", thought.trim()]);
}

#[test]
fn the_header_says_changes_without_its_key_and_what_the_agent_does_shows_once() {
    let (mut ui, mut ids, mut state) = talk(&[("user", "Go on")], SessionStatus::ToolUse("Read".into()), 1420.0);
    assert_eq!(ui.nodes[ids.btn_show_diff].text(), "Changes");
    assert_eq!(ui.name(ids.btn_show_diff), Some("Show this session's changes (key D)"));
    assert!(ui.nodes[ids.live_run_strip].visible && !ui.nodes[ids.insp_status_badge].visible, "above the message box only");
    let hdr = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Session).unwrap().header;
    assert!(state.handle_team_click(&mut ui, &mut ids, hdr));
    assert!(ui.nodes[ids.aux_status_badge].visible, "the Inspector still says it");
    let (ui, ids, _state) = talk(&[("user", "Go on")], SessionStatus::Waiting, 1420.0);
    assert!(!ui.nodes[ids.live_run_strip].visible && ui.nodes[ids.insp_status_badge].visible, "nothing else says that it waits");
}
