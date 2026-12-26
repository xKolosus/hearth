//! What the window's thread pays for the things that happen all the time, with 3,000 sessions in the list. A shared PC is
//! noisy, so nothing here checks a time: the figures are printed, or added to the file that `SPEED_OUT` names.

use super::tests_fixtures::*;
use super::*;
use std::io::Write;
use std::time::{Duration, Instant};

/// The median, the quickest and the slowest of `ms`.
fn say(what: &str, ms: &mut [f64]) {
    ms.sort_by(f64::total_cmp);
    let line = format!("{what}: {:.2} ms ({:.2} to {:.2}, {} times)", ms[ms.len() / 2], ms[0], ms[ms.len() - 1], ms.len());
    println!("MEASURED {line}");
    let Some(file) = std::env::var_os("SPEED_OUT") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let build = if cfg!(debug_assertions) { "test build" } else { "release" };
        let _ = writeln!(f, "[{build}] {line}");
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn crowd(n: usize, projects: usize) -> WorkspaceSnapshot {
    let mut snap = multi_repo_snapshot();
    let group = snap.repos[0].clone();
    snap.repos = (0..projects).map(|i| hearth_core::RepoGroup { name: format!("project-{i:03}"), path: None, ..group.clone() }).collect();
    snap.all_sessions = (0..n)
        .map(|i| {
            let said = format!("Number {i} is done: the change is in, and its tests pass. ").repeat(4);
            let title = format!("Session number {i} with a title of a usual length");
            make_session(&format!("s-{i:05}"), Provider::Anthropic, &format!("project-{:03}", i % projects), "Some Model 4", &title, &said, SessionStatus::Idle, 60 + i as i64 * 30)
        })
        .collect();
    (snap.claims, snap.overlaps, snap.gallery) = (Vec::new(), Vec::new(), Vec::new());
    snap
}

#[test]
fn speed_of_the_list_with_three_thousand_sessions() {
    let mut snap = crowd(3000, 40);
    snap.all_sessions[0].status = SessionStatus::Answering;
    let (mut ui, mut ids, mut state) = build(snap.clone());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let word = "session number 12";
    let mut keys = Vec::new();
    for _ in 0..3 {
        for end in 1..=word.len() {
            let t = Instant::now();
            state.set_search_query(&mut ui, &mut ids, word[..end].into());
            ui.layout();
            keys.push(ms(t));
        }
        state.set_search_query(&mut ui, &mut ids, String::new());
    }
    say("a letter in the search over 3,000 sessions, laid out", &mut keys);
    let mut kept = Vec::new();
    let mut news = Vec::new();
    for i in 0..15 {
        let t = Instant::now();
        state.refresh_sidebar_threads(&mut ui, &mut ids);
        ui.layout();
        kept.push(ms(t));
        snap.all_sessions[0].tokens.output += 100;
        snap.all_sessions[0].updated_at = Some(Utc::now() + chrono::Duration::seconds(i));
        let next = snap.clone();
        let t = Instant::now();
        state.apply_snapshot(&mut ui, &mut ids, next);
        ui.layout();
        news.push(ms(t));
    }
    say("the list looked at again, nothing new", &mut kept);
    say("news of one working session that is not open, laid out", &mut news);
}

/// The open conversation goes on: what the window's thread does for each new line, from the news of it until it is laid out.
#[test]
fn speed_of_a_new_line_in_the_open_conversation() {
    let dir = std::env::temp_dir().join(format!("hearth-speed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("open.jsonl");
    let prose = "A paragraph about the work, `with code` in it and **some weight**, as long as most are in an answer. ".repeat(6);
    let line = |n: usize| {
        let role = if n % 2 == 0 { "user" } else { "assistant" };
        let text = format!("Message {n}.\n\n{prose}\n\n- one point\n- another point\n\n```rust\nfn main() {{ println!(\"{n}\"); }}\n```\n\n{prose}");
        let content = serde_json::json!([{"type": "text", "text": text}]);
        serde_json::json!({"type": role, "sessionId": "open", "timestamp": Utc::now(), "message": {"role": role, "content": content}}).to_string() + "\n"
    };
    std::fs::write(&path, (0..200).map(line).collect::<String>()).unwrap();
    let mut snap = crowd(400, 20);
    snap.all_sessions[0].source_path = Some(path.clone());
    snap.all_sessions[0].status = SessionStatus::Answering;
    let (mut ui, mut ids, mut state) = build_with_config(snap.clone(), HearthConfig::default(), SystemDiagnostics::default(), true);
    ui.size = (1420.0, 860.0);
    ui.layout();
    state.select_session(&mut ui, &mut ids, "s-00000".into());
    let arrives = |state: &mut RelayUiState, ui: &mut Ui, ids: &mut Ids| {
        let from = Instant::now();
        loop {
            let t = Instant::now();
            if state.drain_history(ui, ids) {
                ui.layout();
                return ms(t);
            }
            assert!(from.elapsed() < Duration::from_secs(20), "the page never came");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    arrives(&mut state, &mut ui, &mut ids);
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    ui.layout();
    let (mut spent, mut builds) = (Vec::new(), 0);
    for n in 200..215 {
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(line(n).as_bytes()).unwrap();
        snap.all_sessions[0].updated_at = Some(Utc::now() + chrono::Duration::seconds(n as i64));
        snap.all_sessions[0].tokens.output += 100;
        let (next, before) = (snap.clone(), state.feed_builds);
        let t = Instant::now();
        state.apply_snapshot(&mut ui, &mut ids, next);
        ui.layout();
        let first = ms(t);
        spent.push(first + arrives(&mut state, &mut ui, &mut ids));
        builds = state.feed_builds - before;
        let last = state.active_history.as_ref().unwrap().messages.last().unwrap().text.clone();
        assert!(last.contains(&format!("Message {n}.")), "{last}");
    }
    assert_eq!(builds, 1, "drawn once, with the new line in it");
    say(&format!("a new line in the open conversation, {builds} feed builds, laid out"), &mut spent);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The open session works in another app: what the quick timer costs each second, though nobody may see the window.
#[test]
fn speed_of_a_second_beside_a_session_at_work() {
    let mut snap = crowd(400, 20);
    snap.all_sessions[0].status = SessionStatus::Answering;
    let (mut ui, mut ids, mut state) = build(snap);
    let (w, h) = (1420u32, 860u32);
    ui.size = (w as f32, h as f32);
    state.select_session(&mut ui, &mut ids, "s-00000".into());
    ui.layout();
    assert!(state.working_elsewhere().is_some());
    let (mut dib, mut scratch) = (vec![0u8; (w * h * 4) as usize], Vec::new());
    hyperpane::skia::render_rects(&ui, &mut dib, w, h, &[(0, 0, w as i32, h as i32)], 1.0, true, &mut scratch);
    ui.take_damage();
    let mut seconds = Vec::new();
    for _ in 0..9 {
        let t = Instant::now();
        for tick in 0..33 {
            state.tick_live_dots(&mut ui, &ids);
            if tick % 7 == 0 {
                state.tick_live_animation(&mut ui, &ids);
            }
            ui.layout();
            let damage: Vec<_> = ui.take_damage().iter().map(|r| (r.x as i32, r.y as i32, r.right() as i32 + 1, r.bottom() as i32 + 1)).collect();
            if !damage.is_empty() {
                hyperpane::skia::render_rects(&ui, &mut dib, w, h, &damage, 1.0, true, &mut scratch);
            }
        }
        seconds.push(ms(t));
    }
    say("a second of the quick timer, 33 ticks laid out and painted", &mut seconds);
}

/// The list is built anew for what its lines show, not for every number that moves.
#[test]
fn the_list_is_built_again_only_for_what_its_lines_say() {
    let mut snap = crowd(6, 2);
    snap.all_sessions[0].status = SessionStatus::Answering;
    let (mut ui, mut ids, mut state) = build(snap.clone());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let mut rebuilt = |snap: &WorkspaceSnapshot| {
        let before = state.threads_sig;
        state.apply_snapshot(&mut ui, &mut ids, snap.clone());
        state.threads_sig != before
    };
    rebuilt(&snap);
    snap.all_sessions[0].tokens.output += 500;
    snap.all_sessions[0].updated_at = Some(Utc::now());
    snap.all_sessions[0].status = SessionStatus::ToolUse("Bash".into());
    assert!(!rebuilt(&snap), "it still only works");
    snap.all_sessions[1].updated_at = Some(Utc::now());
    assert!(rebuilt(&snap), "a quiet one says when it last did something");
    snap.all_sessions[1].custom_title = Some("Another name".into());
    // Only news of some session leads here at all.
    snap.all_sessions[0].updated_at = Some(Utc::now() + chrono::Duration::seconds(5));
    assert!(rebuilt(&snap));
    snap.all_sessions[0].status = SessionStatus::Idle;
    assert!(rebuilt(&snap), "it is done");
}
