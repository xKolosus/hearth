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
        name: None,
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

pub(super) fn texts(ui: &Ui, id: Id) -> String {
    let own = ui.nodes[id].text().to_string();
    let below = ui.nodes[id].children.iter().map(|&k| texts(ui, k));
    std::iter::once(own).chain(below).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// To look at it: set HEARTH_JOB_PICTURES to a folder.
pub(crate) fn picture(ui: &mut Ui, name: &str) {
    if let Some(dir) = std::env::var_os("HEARTH_JOB_PICTURES") {
        let (_, picture) = render_offscreen(ui, ui.size.0 as u32 * 2, 1720, 2.0);
        let file = Path::new(&dir).join(format!("{name}.png"));
        crate::platform_os::write_png(&file, picture.width(), picture.height(), picture.data()).unwrap();
    }
    render_offscreen(ui, ui.size.0 as u32, 860, 1.0);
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
    assert!(ui.nodes[ids.builds.jobs].visible);
    picture(&mut ui, "claims");
}

/// `job` once it ended, `minutes` ago, with why it failed.
fn ended(id: u64, minutes: i64, failed: Option<&str>) -> SlotView {
    let mut v = job(id, "s2", SlotState::Done, None);
    let end = Utc::now() - Duration::minutes(minutes);
    (v.slot.started_at, v.slot.ended_at) = (Some(end - Duration::minutes(4)), Some(end));
    v.slot.failed = failed.map(str::to_string);
    v
}

#[test]
fn anvils_page_says_what_runs_what_waits_and_why() {
    let (mut ui, mut ids, mut state) = start();
    let status = state.anvil_status.as_mut().unwrap();
    status.slots[1].waits_for = Some("waits for the disk: another job is using it heavily".into());
    status.slots[2].slot.weight = Weight::exclusive();
    status.slots[2].slot.name = Some("Measure the search page".into());
    status.slots.extend([ended(6, 0, Some("exit code 1")), ended(5, 0, None)]);
    state.snapshot.overlaps.clear();
    let chip = ids.titlebar.anvil_chip;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    assert_eq!(state.view, ViewMode::Anvil);
    ui.layout();
    let body = ids.anvil.body;
    let said = texts(&ui, body);
    for want in [
        "Running now | Tests: the whole project | hearth | 6 GB | 2 min left",
        "hearth-lead holds the build lock",
        "Waiting, in this order | 1 | Tests: the whole project | hearth | 6 GB | starts ",
        "2 | Measure the search page | hearth | Whole PC | starts ",
        "Finished today · 2 | 1 didn't end well",
        "Tests: the whole project | hearth | 6 GB | failed · ",
        "Tests: the whole project | hearth | 6 GB | 4m · ",
    ] {
        assert!(said.contains(want), "{want} is missing: {said}");
    }
    assert!(!said.contains("not known"), "the lengths are known: {said}");
    let page = texts(&ui, ids.anvil.view);
    for want in ["1 job running, 2 waiting", "Up to 3 jobs at once, while 2 GB of memory stays free for you.", "1 of 3 jobs", "Job memory | 6 of 12 GB", "Disk | busy"] {
        assert!(page.contains(want), "{want} is missing: {page}");
    }
    assert!(ui.nodes[ids.anvil.help].visible, "it says how it works beside the queue");
    picture(&mut ui, "anvil");

    // Once at the width it got, then the same status is not drawn again; a click shows the whole command.
    state.sync_anvil_width(&mut ui, &mut ids);
    let drawn = ui.nodes[body].children.clone();
    state.refresh_anvil_view(&mut ui, &mut ids);
    assert_eq!(ui.nodes[body].children, drawn);
    assert!(!said.contains(COMMAND));
    state.toggle_job(&mut ui, &mut ids, 10);
    let said = texts(&ui, body);
    assert_eq!(said.matches(COMMAND).count(), 1);
    for want in [
        "Started by | someone-else, in Claude",
        "Needs | Whole PC",
        "Waited | 1m, then takes about 3m",
        "Because | Runs alone, so the jobs before it have to end first",
    ] {
        assert!(said.contains(want), "{want} is missing: {said}");
    }
    assert_eq!(ids.anvil.acts.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), [JobAct::CopyCommand(COMMAND.into())], "nobody knows its session");
    // This one did not say which assistant asked: its session does.
    state.anvil_status.as_mut().unwrap().slots.iter_mut().find(|v| v.slot.id == 7).unwrap().slot.provider = None;
    state.toggle_job(&mut ui, &mut ids, 7);
    state.toggle_job(&mut ui, &mut ids, 6);
    let said = texts(&ui, body);
    for want in ["Started by | Fix the borders, in Claude", "Running | 1m of about 3m", "Needs | 4 cores, 6 GB and the disk", "Result | failed: exit code 1", "Ran | 4m, from "] {
        assert!(said.contains(want), "{want} is missing: {said}");
    }
    assert_eq!(ids.anvil.acts[0].1, JobAct::OpenSession("s1".into()));
    picture(&mut ui, "anvil-open");
    for job in [6, 7, 10] {
        state.toggle_job(&mut ui, &mut ids, job);
    }
    assert!(ids.anvil.acts.is_empty() && !texts(&ui, body).contains("Started by"), "closed again");

    // More ended today than the service lists.
    let count = hearth_core::anvil::FinishedCount { ended: 24, failed: 3 };
    state.ended_today = Some(EndedToday { day: chrono::Local::now().date_naive(), last: Some(6), count });
    state.refresh_anvil_view(&mut ui, &mut ids);
    let said = texts(&ui, body);
    assert!(said.contains("Finished today · 24 | 3 didn't end well") && said.contains("These are the last 2."), "{said}");
}

/// A busy afternoon: (project, name or command, kind, cores, MB, minutes from now it starts, minutes it takes).
fn afternoon() -> Vec<SlotView> {
    use JobKind::{Build, Other, Test};
    use SlotState::{Done, Queued, Running};
    let rows = [
        ("shop", "Tests: Java, all modules", Test, 2, 2660, -3.0, 9.6, Running),
        ("shop", "Tests: the basket", Test, 1, 1640, -2.4, 7.3, Running),
        ("parrots", "Build the garage doors", Other, 2, 920, 0.0, 4.1, Queued),
        ("hearth", "cargo test -p hearth-core --lib", Test, 1, 1540, 0.0, 4.4, Queued),
        ("hearth", "cargo build --release --workspace", Build, 4, 6144, 0.0, 2.0, Queued),
        ("hearth", "cargo build --release -p hearth-desktop", Build, 2, 1950, -8.3, 5.9, Done),
        ("shop", "Tests: the basket", Test, 1, 1640, -8.9, 3.3, Done),
        ("hearth", "Measure how fast each section opens", Test, 4, 4096, -14.0, 5.1, Done),
        ("shop", "Tests: placing things on the map", Test, 2, 2760, -16.6, 2.6, Done),
        ("hearth", "cargo test -p hearth-desktop", Test, 1, 2150, -30.3, 13.7, Done),
    ];
    let now = Utc::now();
    let secs = |minutes: f64| Duration::seconds((minutes * 60.0) as i64);
    let mut line = 0;
    let made = rows.iter().enumerate().map(|(i, &(repo, what, kind, cores, mb, from, takes, state))| {
        let mut v = job(100 - i as u64, "s1", state, None);
        let s = &mut v.slot;
        (s.repo, s.kind, s.weight) = (repo.into(), kind, Weight::new(cores, mb, DiskLoad::Light));
        s.expected_secs = Some(secs(takes).num_seconds() as u32);
        match what.starts_with("cargo") {
            true => s.command = what.into(),
            false => s.name = Some(what.into()),
        }
        (s.started_at, s.ended_at) = match state {
            Queued => (None, None),
            Running => (Some(now + secs(from)), None),
            _ => (Some(now + secs(from)), Some(now + secs(from + takes))),
        };
        if state == Queued {
            line += 1;
            v.position = Some(line);
        }
        v
    });
    let mut all: Vec<SlotView> = made.collect();
    all[2].waits_for = Some("waits for a place: 3 jobs at once".into());
    all[6].slot.failed = Some("exit code 101".into());
    all
}

#[test]
fn a_busy_afternoon_is_drawn_quickly_and_now_moves_on_by_itself() {
    let (mut ui, mut ids, mut state) = start();
    let status = state.anvil_status.as_mut().unwrap();
    status.summary.budget = Budget { cores: 4, ram_mb: 13 * 1024 };
    status.summary.in_use = Load { cores: 3, ram_mb: 4300, disk_heavy: 0, exclusive: false, running: 2 };
    status.summary.free_ram_mb = 9012;
    status.slots = afternoon();
    status.summary.queued = 3;
    state.snapshot.build_lock = None;
    state.snapshot.overlaps.clear();
    state.refresh_kpis(&mut ui, &ids);
    state.config.ui_anvil_help = false;
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    ui.layout();
    state.sync_anvil_width(&mut ui, &mut ids);
    picture(&mut ui, "anvil-day");
    let said = texts(&ui, ids.anvil.view);
    assert!(said.contains("2 jobs running, 3 waiting") && said.contains("7 min left") && said.contains("Build: the whole project"), "{said}");

    state.toggle_job(&mut ui, &mut ids, 100);
    picture(&mut ui, "anvil-day-open");
    // Nothing is built again as time goes: the words and the pieces of the time line change where they stand.
    let drawn = ui.nodes[ids.anvil.body].children.clone();
    let now = Utc::now();
    let started = std::time::Instant::now();
    clocks::tick(&mut ui, now + Duration::minutes(2));
    println!("a tick over the page: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0);
    assert!(texts(&ui, ids.anvil.body).contains("5 min left"));
    assert_eq!(ui.nodes[ids.anvil.body].children, drawn);
    let (ms, _) = render_offscreen(&mut ui, 1420, 860, 1.0);
    println!("the whole page drawn: {ms:.1} ms");

    // Half the width: the machine's figures stand over the lines, and nothing reaches past the window.
    ui.size.0 = 760.0;
    ui.layout();
    state.sync_anvil_width(&mut ui, &mut ids);
    picture(&mut ui, "anvil-day-narrow");
    for (id, _, _) in ids.job_cards.iter().filter(|c| c.2 == ids.anvil.body) {
        assert!(ui.nodes[*id].rect.right() <= 760.0 && ui.nodes[*id].rect.w > 300.0);
    }
}

/// Where the one thing under `id` is that shows and that `is` picks.
fn place(ui: &Ui, id: Id, is: &dyn Fn(Id) -> bool) -> Rect {
    fn shown(ui: &Ui, id: Id, all: &mut Vec<Id>) {
        if ui.nodes[id].visible {
            all.push(id);
            ui.nodes[id].children.iter().for_each(|&below| shown(ui, below, all));
        }
    }
    let mut all = Vec::new();
    shown(ui, id, &mut all);
    all.retain(|&id| is(id));
    assert_eq!(all.len(), 1, "one, not more or less");
    ui.nodes[all[0]].rect
}

#[test]
fn the_memory_of_the_jobs_and_the_line_above_it_fit_at_every_width() {
    let (mut ui, mut ids, mut state) = start();
    let summary = &mut state.anvil_status.as_mut().unwrap().summary;
    // Both jobs just started: 3 GB are left of the plan, and the PC has less than that to give.
    summary.budget = Budget { cores: 4, ram_mb: 13 * 1024 + 512 };
    summary.in_use = Load { cores: 4, ram_mb: 10 * 1024 + 512, disk_heavy: 1, exclusive: false, running: 2 };
    summary.free_ram_mb = 1536;
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    let wide = |font, size, words: &str| hyperpane::text::shape(font, size, words).width;
    let line = "1.5 GB is free for another job now. The rest is in use or set aside.";
    // The other line stands in the same place, and can be this long.
    let usual = "Up to 3 jobs at once, while 2.5 GB of memory stays free for you.";
    let mut pass = crate::zoom::ZoomPass::default();
    let at_100 = [(1020.0, true), (1020.0, false), (1120.0, false), (1200.0, false), (1420.0, true), (1420.0, false)];
    // At 150%: the smallest window that gets it (`fit_zoom`), and the smallest window there is.
    let at_150 = [(1530.0, true), (1530.0, false), (1020.0, false)];
    let all = at_100.map(|(w, help)| (w, help, 1.0)).into_iter().chain(at_150.map(|(w, help)| (w, help, 1.5)));
    for (w, help, zoom) in all {
        crate::theme::set_zoom(zoom);
        crate::zoom::apply_text_scale(&mut ui, 1.0);
        ui.size.0 = w;
        state.config.ui_anvil_help = help;
        state.refresh_anvil_view(&mut ui, &mut ids);
        pass.sync(&mut ui);
        ui.layout();
        state.sync_anvil_width(&mut ui, &mut ids);
        pass.sync(&mut ui);
        render_offscreen(&mut ui, w as u32, 860, 1.0);
        let at = format!("{w} at {zoom}, help {help}");
        let label = |words: &str| place(&ui, ids.anvil.view, &|id| ui.nodes[id].text() == words);
        let said = label(line);
        for words in [line, usual] {
            let needs = wide(fonts().sans, TEXT_UI, words);
            assert!(needs <= said.w + 0.5, "{at}: {words:?} needs {needs} and has {said:?}");
        }
        let (name, value) = (label("Job memory"), label("10.5 of 13.5 GB"));
        assert!(name.x + wide(fonts().sans, TEXT_SECONDARY, "Job memory") <= value.x, "{at}: {name:?} {value:?}");
        let bar = place(&ui, ids.anvil.view, &|id| ui.name(id) == Some("Jobs have 10.5 of 13.5 GB set aside"));
        assert!(value.right() <= bar.right() + 0.5 && bar.right() <= w, "{at}: {value:?} {bar:?}");
    }
    crate::theme::set_zoom(1.0);
    hyperpane::text::set_text_scale(1.0);
}

#[test]
fn anvils_page_with_nothing_to_show_says_how_it_works() {
    let (mut ui, mut ids, mut state) = start();
    state.anvil_status.as_mut().unwrap().slots.clear();
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    let said = texts(&ui, ids.anvil.view);
    assert!(said.contains("Nothing is waiting"), "{said}");
    assert!(!ui.nodes[ids.anvil.help].visible, "the steps are in the middle already");
    picture(&mut ui, "anvil-empty");
    state.anvil_status = None;
    state.refresh_anvil_view(&mut ui, &mut ids);
    assert!(texts(&ui, ids.anvil.view).contains("Waiting for Anvil"));
    picture(&mut ui, "anvil-off");
}

#[test]
fn how_anvil_works_closes_and_only_covers_the_page_in_a_narrow_window() {
    let (mut ui, mut ids, mut state) = start();
    state.switch_view(&mut ui, &mut ids, ViewMode::Anvil);
    let shows = |ui: &Ui, ids: &Ids| (ui.nodes[ids.anvil.help].visible, ui.nodes[ids.anvil.btn_open_help].visible);
    assert_eq!(shows(&ui, &ids), (true, false));
    assert!(state.show_anvil_help(&mut ui, &mut ids, false), "remembered");
    assert_eq!((shows(&ui, &ids), state.config.ui_anvil_help), ((false, true), false));

    state.config.ui_anvil_help = true;
    ui.size.0 = 800.0;
    ui.layout();
    state.sync_anvil_width(&mut ui, &mut ids);
    assert_eq!(shows(&ui, &ids), (false, true), "the queue comes first");
    picture(&mut ui, "anvil-narrow");
    assert!(!state.show_anvil_help(&mut ui, &mut ids, true));
    assert_eq!(shows(&ui, &ids), (true, false));
    state.show_anvil_help(&mut ui, &mut ids, false);
    assert_eq!((shows(&ui, &ids), state.config.ui_anvil_help), ((false, true), true));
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
