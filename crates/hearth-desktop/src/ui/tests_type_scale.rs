//! The type scale, the 11 px floor and the smallest window, over every view.

use super::tests_fixtures::*;
use super::*;
use crate::theme::{CONTROL_H, CONTROL_H_SM, LINE_PROSE, LINE_UI, ROW_H, TEXT_DISPLAY, TEXT_MIN, TEXT_SCALE};
use hyperpane::skia::render_offscreen;

const VIEWS: [ViewMode; 7] = [
    ViewMode::Focus,
    ViewMode::Fleet,
    ViewMode::Gallery,
    ViewMode::Anvil,
    ViewMode::Claims,
    ViewMode::Charts,
    ViewMode::Settings,
];

fn sample_ui(tag: &str) -> (Ui, Ids, RelayUiState, PathBuf) {
    let png = std::env::temp_dir().join(format!("hearth_desktop_test_type_{tag}.png"));
    std::fs::write(&png, TINY_PNG).expect("write test png");
    let (ui, ids, state) = build(sample_snapshot(png.clone()));
    (ui, ids, state, png)
}

/// The text size of a node that draws text, if it does.
fn text_size(ui: &Ui, id: Id) -> Option<f32> {
    match &ui.nodes[id].kind {
        Kind::Text(l) => Some(l.size),
        Kind::Button(b) => Some(b.label.size),
        Kind::Field(f) => Some(f.size),
        Kind::Paragraph(p) => Some(p.size),
        Kind::Choice(c) => Some(c.size),
        _ => None,
    }
}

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

#[test]
fn every_text_in_every_view_is_on_the_type_scale_and_none_is_below_11px() {
    let (mut ui, mut ids, mut state, png) = sample_ui("scale");
    ui.size = (1420.0, 860.0);
    let allowed = [TEXT_DISPLAY, TEXT_PROSE, TEXT_UI, TEXT_SECONDARY, TEXT_HEADER];
    let mut off_scale = Vec::new();
    for mode in VIEWS {
        state.switch_view(&mut ui, &mut ids, mode);
        render_offscreen(&mut ui, 1420, 860, 1.0);
        for id in 0..ui.nodes.len() {
            let Some(size) = text_size(&ui, id) else { continue };
            assert!(size >= TEXT_MIN, "{mode:?}: {:?} is {size} px, below the {TEXT_MIN} px floor", ui.nodes[id].text());
            if !allowed.contains(&size) {
                off_scale.push(format!("{mode:?}: {:?} at {size}", ui.nodes[id].text()));
            }
        }
    }
    assert!(off_scale.is_empty(), "text off the type scale: {off_scale:#?}");
    // The tokens themselves: prose 15, UI 13, secondary 12, headers 11.
    assert_eq!(TEXT_SCALE, [15.0, 13.0, 12.0, 11.0]);
    assert_eq!(TEXT_MIN, 11.0);
    let _ = std::fs::remove_file(png);
}

#[test]
fn transcript_prose_and_the_composer_use_the_prose_size() {
    let (mut ui, mut ids, mut state, png) = sample_ui("prose");
    ui.size = (1420.0, 860.0);
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    render_offscreen(&mut ui, 1420, 860, 1.0);
    assert_eq!(text_size(&ui, ids.composer), Some(TEXT_PROSE));
    let prose = (0..ui.nodes.len())
        .filter(|&id| shown(&ui, id))
        .filter_map(|id| match &ui.nodes[id].kind {
            Kind::Paragraph(p) => Some(p.size),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(prose.contains(&TEXT_PROSE), "the transcript's paragraphs are prose-sized: {prose:?}");
    let _ = std::fs::remove_file(png);
}

#[test]
fn every_view_fits_a_1020x640_window_with_no_control_off_the_side() {
    let (w, h) = (1020u32, 640u32);
    let (mut ui, mut ids, mut state, png) = sample_ui("fit");
    ui.size = (w as f32, h as f32);
    for mode in VIEWS {
        state.switch_view(&mut ui, &mut ids, mode);
        render_offscreen(&mut ui, w, h, 1.0);
        let mut outside = Vec::new();
        for id in 0..ui.nodes.len() {
            let interactive = matches!(ui.nodes[id].kind, Kind::Button(_) | Kind::Field(_) | Kind::Choice(_) | Kind::Toggle(_));
            let vis = ui.nodes[id].vis;
            if !interactive || !shown(&ui, id) || vis.w <= 0.5 || vis.h <= 0.5 {
                continue;
            }
            let r = ui.nodes[id].rect;
            if r.x < -0.5 || r.x + r.w > w as f32 + 0.5 {
                outside.push(format!("{:?} {:?} x {:.1}..{:.1}", ui.name(id), ui.nodes[id].text(), r.x, r.x + r.w));
            }
        }
        assert!(outside.is_empty(), "{mode:?} at {w}x{h}: controls past the window's sides: {outside:#?}");
    }
    // The composer stays whole on the smallest window.
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    render_offscreen(&mut ui, w, h, 1.0);
    let c = ui.nodes[ids.composer].rect;
    assert!(c.h > 0.0 && c.y >= 0.0 && c.y + c.h <= h as f32 + 0.5, "composer at {c:?}");
    // The status line keeps room beside the shortcut hints.
    assert!(ui.nodes[ids.status_banner].rect.w >= 150.0, "status line {:?}", ui.nodes[ids.status_banner].rect);
    let _ = std::fs::remove_file(png);
}

#[test]
fn rows_and_controls_keep_todays_density() {
    // Cosmin, 20 Dec: bigger type, not a roomier layout. Rows about 28-30 px, controls about 28 px.
    assert!((28.0..=30.0).contains(&ROW_H), "row height {ROW_H}");
    assert_eq!(CONTROL_H, 28.0);
    assert!(CONTROL_H_SM >= TEXT_UI * LINE_UI, "a small control still holds a line of UI text");
    assert!((1.25..=1.3).contains(&LINE_UI) && (LINE_PROSE - 1.4).abs() < 0.01);
}
