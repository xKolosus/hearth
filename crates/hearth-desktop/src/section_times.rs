//! How long each section takes to open, on this PC's own sessions. Run it by hand, in a release build:
//! `cargo test --release -p hearth-desktop section_times -- --ignored --nocapture`.

use crate::ui::{build_with_config, ViewMode};
use hearth_core::{build_snapshot, probe_diagnostics, HearthConfig, HearthDb, HearthPaths};
use std::time::Instant;

#[test]
#[ignore = "reads this PC's own sessions"]
fn how_long_each_section_takes_to_open() {
    let paths = HearthPaths::discover();
    let config = HearthConfig::load(&paths);
    let snap = build_snapshot(&paths);
    println!("{} sessions, {} pictures", snap.all_sessions.len(), snap.gallery.len());
    let diag = probe_diagnostics(&config, &paths);
    let (mut ui, mut ids, mut state) = build_with_config(snap, config, diag, true);
    state.chat.db = HearthDb::open_read_only(&paths).ok();
    let size = (1400.0, 848.0);
    ui.size = size;
    ui.layout();
    // The longest conversation of the newest twenty.
    let mut newest: Vec<_> = state.snapshot.all_sessions.iter().filter(|s| !s.is_subagent).collect();
    newest.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    let longest = newest.iter().take(20).max_by_key(|s| s.turn_count).map(|s| s.id.clone());
    state.selected_session_id = longest;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    state.preload_history_sync(&mut ui, &mut ids);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    use ViewMode::*;
    for round in 1..=3 {
        println!("round {round}: build + layout + draw, ms");
        for view in [Fleet, Focus, Gallery, Focus, Anvil, Focus, Claims, Focus, Charts, Focus, Chat, Focus, Settings, Focus] {
            let t = Instant::now();
            state.switch_view(&mut ui, &mut ids, view);
            let built = t.elapsed();
            let t = Instant::now();
            ui.layout();
            state.sync_feed_width_if_resized(&mut ui, &mut ids);
            state.sync_anvil_width(&mut ui, &mut ids);
            ui.layout();
            let laid = t.elapsed();
            let (drawn, _) = hyperpane::skia::render_offscreen(&mut ui, size.0 as u32, size.1 as u32, 1.0);
            println!("  {view:?}: {:.1} + {:.1} + {drawn:.1}, {} nodes", built.as_secs_f64() * 1e3, laid.as_secs_f64() * 1e3, ui.live_nodes());
        }
    }
}
