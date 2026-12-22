//! The build queue's cards, the lock's plain words and the mail list.

use super::tests_fixtures::*;
use super::titlebar::{PopAction, TitlebarPopKind};
use super::*;
use chrono::Duration;
use hearth_core::anvil::{Budget, BudgetSummary, DiskLoad, JobKind, Load, Slot, SlotState, Weight};
use hearth_core::serve::{SlotView, StatusView};
use hearth_core::BuildLock;
use hyperpane::skia::render_offscreen;
use hyperpane::widgets::UiEvent;

const COMMAND: &str = "C:/Program Files/Git/bin/bash.exe C:/tools/cargo-in.sh D:/code/hearth D:/logs/all.log test --workspace";

pub(super) fn job(id: u64, holder: &str, state: SlotState, position: Option<usize>) -> SlotView {
    let now = Utc::now();
    let started_at = (state == SlotState::Running).then(|| now - Duration::seconds(80));
    let slot = Slot {
        id,
        holder: holder.into(),
        provider: Some(Provider::Anthropic),
        repo: "hearth".into(),
        command: COMMAND.into(),
        kind: JobKind::Test,
        weight: Weight::new(4, 6144, DiskLoad::Heavy),
        pid: 1,
        expected_secs: Some(200),
        state,
        lease_expires_at: now + Duration::minutes(5),
        created_at: now - Duration::seconds(95),
        started_at,
        ended_at: None,
        night_only: false,
        night_skip: false,
        failed: None,
        session: None,
    };
    SlotView { slot, position, deferred: None, waits_for: None }
}

pub(super) fn start() -> (Ui, Ids, RelayUiState) {
    let mut snap = sample_snapshot(std::env::temp_dir().join("hearth_desktop_test_jobs.png"));
    snap.all_sessions = vec![
        make_session("s1", Provider::Anthropic, "hearth", "Claude Opus", "Fix the borders", "hello", SessionStatus::Idle, 5),
        make_session("s2", Provider::Google, "lore", "Gemini", "Write the notes", "hello", SessionStatus::Idle, 9),
    ];
    snap.build_lock = Some(BuildLock {
        holder: "hearth-lead (build.lock)".into(),
        provider: None,
        repo: "hearth-lead".into(),
        command: "cargo build --release".into(),
        pid: 0,
        acquired_at: Utc::now() - Duration::minutes(2),
    });
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    state.selected_session_id = Some("s1".into());
    // Named by hand, but it says which session asked.
    let mut named = job(8, "hearth-cosmin", SlotState::Queued, Some(1));
    named.slot.session = Some("s1".into());
    state.anvil_status = Some(StatusView {
        summary: BudgetSummary {
            budget: Budget { cores: 6, ram_mb: 12288 },
            in_use: Load { cores: 4, ram_mb: 6144, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 2,
            free_cores: 2,
            free_ram_mb: 6144,
        },
        slots: vec![
            job(7, "s1", SlotState::Running, None),
            named,
            job(10, "someone-else", SlotState::Queued, Some(2)),
            job(9, "hearth-lead (build.lock)", SlotState::Running, None),
        ],
        unread: vec![("s2".into(), 2), ("gone-0000-1111".into(), 5), ("s1".into(), 3)],
        holds: Vec::new(),
    });
    state.refresh_kpis(&mut ui, &ids);
    state.refresh_aux_pane(&mut ui, &mut ids);
    ui.layout();
    (ui, ids, state)
}

fn texts(ui: &Ui, id: Id) -> String {
    let own = ui.nodes[id].text().to_string();
    let below = ui.nodes[id].children.iter().map(|&k| texts(ui, k));
    std::iter::once(own).chain(below).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// To look at it: set HEARTH_JOB_PICTURES to a folder.
fn picture(ui: &mut Ui, name: &str) {
    if let Some(dir) = std::env::var_os("HEARTH_JOB_PICTURES") {
        let (_, picture) = render_offscreen(ui, 2840, 1720, 2.0);
        let file = Path::new(&dir).join(format!("{name}.png"));
        crate::platform_os::write_png(&file, picture.width(), picture.height(), picture.data()).unwrap();
    }
    render_offscreen(ui, 1420, 860, 1.0);
}

#[test]
fn a_job_opens_to_say_who_runs_it_and_the_whole_command() {
    let (mut ui, mut ids, mut state) = start();
    let list = ids.bg_tasks_list;
    // The lock file's own entry is not a job, and someone else's job in the same project is not this session's.
    assert_eq!(ids.job_cards.iter().map(|c| c.1).collect::<Vec<_>>(), [7, 8]);
    let shut = texts(&ui, list);
    assert!(shut.contains("Running tests") && shut.contains("cargo-in.sh hearth all.log test --workspace"), "{shut}");
    assert!(shut.contains("Tests, waiting") && !shut.contains("Program Files"), "{shut}");

    state.toggle_job(&mut ui, &mut ids, 7);
    state.toggle_job(&mut ui, &mut ids, 8);
    let open = texts(&ui, list);
    for want in ["Started by | Fix the borders", "Usually takes | about 3m 20s", "about 2m left", "4 cores, 6.0 GB", COMMAND, "number 1 in line"] {
        assert!(open.contains(want), "{want} is missing: {open}");
    }
    assert_eq!(open.matches("Started by | Fix the borders").count(), 2, "{open}");
    picture(&mut ui, "tasks");

    state.toggle_job(&mut ui, &mut ids, 7);
    state.toggle_job(&mut ui, &mut ids, 8);
    assert_eq!(texts(&ui, list).matches("Started by").count(), 0);
}

#[test]
fn the_inspector_is_drawn_again_only_for_its_own_sessions_jobs() {
    let (_ui, _ids, mut state) = start();
    let before = state.inspector_queue_key();
    let slots = |s: &mut RelayUiState, i: usize| s.anvil_status.as_mut().unwrap().slots[i].position = Some(9);
    slots(&mut state, 2);
    assert_eq!(state.inspector_queue_key(), before, "someone else's job moved");
    slots(&mut state, 1);
    assert_ne!(state.inspector_queue_key(), before, "its own job moved");
}

#[test]
fn times_on_screen_move_on_without_anything_new() {
    let (mut ui, mut ids, mut state) = start();
    let list = ids.bg_tasks_list;
    ui.layout();
    let now = Utc::now();
    assert!(texts(&ui, list).contains("1m 20s") && texts(&ui, list).contains("about 2m left"), "{}", texts(&ui, list));
    clocks::tick(&mut ui, now + Duration::seconds(90));
    let later = texts(&ui, list);
    assert!(later.contains("2m 50s") && later.contains("under a minute left"), "{later}");
    clocks::tick(&mut ui, now + Duration::seconds(270));
    assert!(texts(&ui, list).contains("2m longer than usual"), "{}", texts(&ui, list));
    // A closed section waits until it is opened.
    assert!(texts(&ui, ids.aux_coord_body).contains("Build lock | hearth-lead · 2m ago"));
    let head = ids.aux_sections.iter().find(|s| s.kind == AuxSection::Coordination).unwrap().header;
    assert!(state.handle_team_click(&mut ui, &mut ids, head));
    ui.layout();
    clocks::tick(&mut ui, now + Duration::seconds(270));
    let coordination = texts(&ui, ids.aux_coord_body);
    assert!(coordination.contains("Build lock | hearth-lead · 6m ago"), "{coordination}");

    // A label that is not shown waits; one that says something else now is left alone, as its number is used again.
    ui.set_visible(list, false);
    clocks::tick(&mut ui, now + Duration::seconds(900));
    assert!(texts(&ui, list).contains("2m longer than usual"));
    ui.set_visible(list, true);
    let before = clocks::count();
    ui.clear(list);
    let other = ui.text(list, Label::new("a name", fonts().sans, 12.0, state.palette.ink), Style::new());
    ui.layout();
    clocks::tick(&mut ui, now + Duration::seconds(1800));
    assert_eq!(ui.nodes[other].text(), "a name");
    assert!(clocks::count() < before, "the clocks of cleared labels are gone");
}

#[test]
fn the_lock_and_the_claims_are_said_plainly() {
    let (mut ui, mut ids, mut state) = start();
    let coordination = texts(&ui, ids.aux_coord_body);
    assert!(coordination.contains("Build lock | hearth-lead · 2m"), "{coordination}");
    assert!(coordination.contains("Agent chat | 3 unread"), "{coordination}");
    assert_eq!(ui.nodes[ids.aux_lock_badge].text(), "locked · hearth-lead");

    state.snapshot.claims.iter_mut().for_each(|c| c.created_at = Utc::now() - Duration::days(3));
    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    let line = ui.nodes[ids.lock_detail_text].text().to_string();
    assert!(line.starts_with("Held by hearth-lead, taken 2m") && !line.contains("build.lock"), "{line}");
    assert!(ui.nodes[ids.claims_count].text().ends_with("over a day old"));
    ui.layout();
    state.toggle_job(&mut ui, &mut ids, 7);
    assert!(texts(&ui, ids.lock_jobs_list).contains(COMMAND));
    // Everyone's jobs are here.
    assert!(ids.job_cards.iter().any(|c| c.1 == 10));
    picture(&mut ui, "claims");
}

#[test]
fn the_mail_chip_lists_who_has_mail_and_opens_them() {
    let (mut ui, mut ids, mut state) = start();
    let chip = ids.titlebar.mail_chip;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    assert_eq!(ids.titlebar.open_kind(), Some(TitlebarPopKind::Mail));
    let said = texts(&ui, ids.titlebar.open_overlay().unwrap());
    assert!(said.contains("10 unread") && said.contains("(not in the list)"), "{said}");
    picture(&mut ui, "mail");
    let rows = ids.titlebar.open_actions();
    assert_eq!(rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>(), [PopAction::OpenChat(Some("s1".into())), PopAction::OpenChat(Some("s2".into())), PopAction::OpenChat(None)]);
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(rows[1].0));
    assert_eq!((state.view, ids.titlebar.open_kind()), (ViewMode::Chat, None));

    // All read: the icon stays, without a number, and still opens.
    state.anvil_status.as_mut().unwrap().unread.clear();
    state.refresh_kpis(&mut ui, &ids);
    assert!(ui.nodes[chip].visible && !ui.nodes[ids.titlebar.mail_text].visible);
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    let said = texts(&ui, ids.titlebar.open_overlay().unwrap());
    assert!(said.contains("0 unread") && said.contains("Every message has been read."), "{said}");

    // With no service nobody knows, and it does not claim that all is read.
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    state.anvil_status = None;
    if ids.titlebar.open_kind().is_none() {
        state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    }
    let said = texts(&ui, ids.titlebar.open_overlay().unwrap());
    assert!(said.contains("not answering") && !said.contains("has been read"), "{said}");
}
