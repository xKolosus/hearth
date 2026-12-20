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
fn fleet_view_builds_and_renders_offscreen() {
    let png = std::env::temp_dir().join("hearth_desktop_test_fleet.png");
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png.clone()));
    ui.size = (1420.0, 860.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
    assert_eq!(state.view, ViewMode::Fleet);
    assert!(ui.nodes[ids.view_fleet].visible);
    assert!(!ui.nodes[ids.view_focus].visible);
    // Unified sidebar stays visible across Workspace, Board, and Settings
    assert!(ui.nodes[ids.sidebar_threads_section].visible);
    assert!(!ui.nodes[ids.btn_toggle_aux].visible);
    assert_eq!(ids.session_cards.len(), 2);

    let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!((pm.width(), pm.height()), (1420, 860));

    // Provider filters cleanly switch split columns in Fleet view
    state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Google);
    let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
    state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Anthropic);
    let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
    state.set_provider_filter(&mut ui, &mut ids, ProviderFilter::Both);
    let (_ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
    let _ = std::fs::remove_file(png);
}

#[test]
fn open_session_in_focus_jumps_from_fleet_to_focus() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    state.switch_view(&mut ui, &mut ids, ViewMode::Fleet);
    assert_eq!(state.view, ViewMode::Fleet);
    assert_eq!(ids.session_cards.len(), 4);

    state.open_session_in_focus(&mut ui, &mut ids, "claude-parrots-0003".into());
    assert_eq!(state.view, ViewMode::Focus);
    assert!(ui.nodes[ids.view_focus].visible);
    assert!(!ui.nodes[ids.view_fleet].visible);
    assert_eq!(
        state.selected_session_id.as_deref(),
        Some("claude-parrots-0003")
    );
    assert_eq!(ui.nodes[ids.insp_model].text(), "Fix wind shader");
    assert!(ui.nodes[ids.btn_handoff].text().contains("Hand off → Gemini"));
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
        Some("agy-lore-0002")
    );
    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("claude-parrots-0003")
    );
    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("claude-scratch-0004")
    );
    // Wraps around to start
    assert_eq!(
        state.select_next_session(&mut ui, &mut ids).as_deref(),
        Some("agy-parrots-0001")
    );
    // Prev wraps around to end
    assert_eq!(
        state.select_prev_session(&mut ui, &mut ids).as_deref(),
        Some("claude-scratch-0004")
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
fn format_chart_tokens_compacts_billions_and_preserves_millions() {
    assert_eq!(charts::format_chart_tokens(1_066_800_000), "1.1B");
    assert_eq!(charts::format_chart_tokens(1_500_000_000), "1.5B");
    assert_eq!(charts::format_chart_tokens(636_900_000), "636.9M");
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
    ui.custom(ui.root, Rc::new(move |c, r| draw_quota_gauges(c, r, &b_ref, now, &p)), Style::new().size(900.0, 210.0));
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
    ui_n.custom(ui_n.root, Rc::new(move |c, r| draw_quota_gauges(c, r, &g_only, now, &p)), Style::new().size(540.0, 210.0));
    let (_ms, pm_n) = render_offscreen(&mut ui_n, 540, 210, 1.0);
    assert!(pm_n.data().iter().any(|&b| b != 0));

    // All 7 Provider::ALL variants appear in provider_rows with expected mode tags and counts.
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
        ("draw_hearth_emblem", Rc::new(move |c, r| draw_hearth_emblem(c, r, &p))),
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
    assert!(s5.starts_with("5h 72% ("), "got {s5}");

    let sw = format_quota_summary(std::slice::from_ref(&bw), now);
    assert_eq!(sw, "Wk 88%");

    let both = format_quota_summary(&[b5.clone(), bw.clone()], now);
    assert!(both.contains("5h 72% (") && both.contains(" · Wk 88%"), "got {both}");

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
    assert!(txt.contains("AGY live 2m ago"), "got {txt}");
    assert!(txt.contains("Claude live 1m ago"), "got {txt}");

    let (txt, stale) = charts::format_quota_freshness(
        Some(now - Duration::hours(3) - Duration::minutes(40)),
        None,
        true,
        now,
    );
    assert!(stale);
    assert!(txt.contains("AGY stale (3h 40m ago)"), "got {txt}");
    assert!(txt.contains("Claude est."), "got {txt}");

    let (txt, stale) = charts::format_quota_freshness(
        None,
        Some(now - Duration::minutes(45)),
        false,
        now,
    );
    assert!(stale);
    assert!(txt.contains("AGY uncached"), "got {txt}");
    assert!(txt.contains("Claude cached (45m ago)"), "got {txt}");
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
    let all_inks: Vec<Color> = Provider::ALL
        .iter()
        .map(|&pr| provider_colors(pr, &p).0)
        .collect();
    for i in 0..all_inks.len() {
        for j in (i + 1)..all_inks.len() {
            assert_ne!(all_inks[i], all_inks[j], "duplicate provider accent color");
        }
    }

    assert_eq!(status_colors(&SessionStatus::Answering, &p), (p.green, p.green_bg));
    assert_eq!(
        status_colors(&SessionStatus::ToolUse("Bash".into()), &p),
        (p.amber, p.amber_bg)
    );
    assert_eq!(
        status_colors(&SessionStatus::Waiting, &p),
        (p.ember_bright, p.ember_soft)
    );
    assert_eq!(status_colors(&SessionStatus::Idle, &p), (p.muted, p.idle_bg));
    assert_eq!(
        status_colors(&SessionStatus::Error("boom".into()), &p),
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
        ViewMode::Fleet,
        ViewMode::Gallery,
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
    cfg.default_view = DefaultView::Focus;
    cfg.max_sessions_per_provider = 150;
    cfg.terminal = TerminalPreference::WezTerm;

    let diag = SystemDiagnostics {
        google: hearth_core::ProviderHealth {
            provider_name: "Google (Antigravity)".into(),
            binary_found: true,
            resolved_binary: Some(r"D:\tools\agy\agy.exe".into()),
            version_line: Some("agy 2.4.0".into()),
            data_dir_exists: true,
            data_dir: PathBuf::from(r"C:\Users\dev\.gemini\antigravity\brain"),
            mcp_registered: Some(true),
        },
        anthropic: hearth_core::ProviderHealth {
            provider_name: "Anthropic (Claude Code)".into(),
            binary_found: true,
            resolved_binary: Some(r"C:\Users\dev\.local\bin\claude.exe".into()),
            version_line: Some("2.1.40 (Claude Code)".into()),
            data_dir_exists: true,
            data_dir: PathBuf::from(r"C:\Users\dev\.claude\projects"),
            mcp_registered: None,
        },
        opencode: hearth_core::ProviderHealth {
            provider_name: "OpenCode".into(),
            binary_found: true,
            resolved_binary: Some(r"C:\Users\dev\.local\bin\opencode.exe".into()),
            version_line: Some("opencode 0.5.0".into()),
            ..hearth_core::ProviderHealth::default()
        },
        key_statuses: vec![
            hearth_core::KeyFileStatus {
                provider: Provider::OpenRouter,
                env_file: "openrouter.env".into(),
                path: PathBuf::from(r"D:\tools\keys\openrouter.env"),
                found: true,
                env_var_hint: "OPENROUTER_API_KEY".into(),
            },
            hearth_core::KeyFileStatus {
                provider: Provider::Groq,
                env_file: "groq.env".into(),
                path: PathBuf::from(r"D:\tools\keys\groq.env"),
                found: false,
                env_var_hint: "GROQ_API_KEY".into(),
            },
        ],
        lore_status: hearth_core::LoreStatus {
            binary_path: Some(PathBuf::from("lore.exe")),
            claude_mcp_linked: true,
            skills_installed: 3,
            ..hearth_core::LoreStatus::default()
        },
        wezterm_found: true,
        hearth_mcp_bin: Some(PathBuf::from(r"D:\tools\hearth\bin\hearth-mcp.exe")),
        config_path: PathBuf::from(r"C:\Users\dev\.hearth\config.json"),
        config_exists: true,
    };

    let (mut ui, mut ids, mut state) =
        build_with_config(multi_repo_snapshot(), cfg, diag, true);
    ui.size = (1420.0, 860.0);

    state.switch_view(&mut ui, &mut ids, ViewMode::Settings);
    assert_eq!(state.view, ViewMode::Settings);
    assert!(ui.nodes[ids.view_settings].visible);
    assert!(!ui.nodes[ids.view_focus].visible);
    assert!(ui.nodes[ids.sidebar_threads_section].visible);

    // Verify diagnostics badges and form roundtrip
    assert_eq!(ui.nodes[ids.set_g_status_badge].text(), "CONNECTED");
    assert_eq!(ui.nodes[ids.set_g_mcp_badge].text(), "MCP: LINKED");
    assert_eq!(ui.nodes[ids.set_a_status_badge].text(), "CONNECTED");
    assert_eq!(ui.nodes[ids.set_wezterm_badge].text(), "FOUND");
    assert_eq!(ui.nodes[ids.set_opencode_status_badge].text(), "FOUND");
    assert_eq!(ui.nodes[ids.set_lore_status_badge].text(), "LORE: LINKED");
    assert!(ui.nodes[ids.set_lore_detail_info].text().contains("Claude MCP"));
    assert!(ui.nodes[ids.set_lore_detail_info].text().contains("3 skill(s)"));
    let hooks_badge = ui.nodes[ids.set_hooks_status_badge].text();
    assert!(
        matches!(hooks_badge, "HOOKS: ACTIVE" | "AGY ONLY" | "CLAUDE ONLY" | "NOT SET"),
        "unexpected hooks badge: {hooks_badge}"
    );
    let hooks_detail = ui.nodes[ids.set_hooks_detail_info].text();
    assert!(hooks_detail.contains("hooks.json") && hooks_detail.contains("settings.json"));
    let or_row = ids
        .set_api_provider_rows
        .iter()
        .find(|(pr, _, _, _)| *pr == Provider::OpenRouter)
        .expect("OpenRouter row");
    assert_eq!(ui.nodes[or_row.2].text(), "openrouter.env");
    assert_eq!(ui.nodes[or_row.3].text(), "KEY FOUND");
    let groq_row = ids
        .set_api_provider_rows
        .iter()
        .find(|(pr, _, _, _)| *pr == Provider::Groq)
        .expect("Groq row");
    assert_eq!(ui.nodes[groq_row.3].text(), "MISSING");

    let parsed = state.read_settings_form(&ui, &ids);
    assert_eq!(parsed.google.default_model, "gemini-4-neon-high");
    assert_eq!(parsed.google.default_effort, "xhigh");
    assert_eq!(parsed.anthropic.default_model, "claude-opus-5-5");
    assert!(parsed.anthropic.skip_permissions_headless);
    assert_eq!(parsed.code_roots, vec![r"D:\code", r"D:\projects"]);
    assert_eq!(parsed.poll_interval_secs, 5);
    assert_eq!(parsed.max_sessions_per_provider, 150);
    assert_eq!(parsed.terminal, TerminalPreference::WezTerm);

    let (_ms, pm) = render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!((pm.width(), pm.height()), (1420, 860));
    assert!(pm.data().iter().any(|&b| b != 0));
}
