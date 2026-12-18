use super::format::{format_message, format_outbox, weight_label};
use super::*;
use chrono::TimeZone;
use hearth_core::anvil::{Budget, Load, Slot};
use hearth_core::serve::{HoldAge, StatusView};
use hearth_core::NeedsAction;

fn slot(id: u64, state: SlotState, holder: &str, w: Weight) -> Slot {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
    Slot {
        id,
        holder: holder.into(),
        provider: None,
        repo: "hearth".into(),
        command: "cargo test -p hearth-core".into(),
        kind: JobKind::Test,
        weight: w,
        pid: 1,
        expected_secs: Some(900),
        state,
        lease_expires_at: t0,
        created_at: t0,
        started_at: (state == SlotState::Running).then_some(t0),
        ended_at: None,
    }
}

#[test]
fn weights_read_as_cores_ram_and_disk_or_alone() {
    assert_eq!(weight_label(&Weight::new(4, 4096, DiskLoad::Heavy)), "4c 4.0G disk");
    assert_eq!(weight_label(&Weight::new(1, 512, DiskLoad::Light)), "1c 0.5G");
    assert_eq!(weight_label(&Weight::exclusive()), "alone");
}

#[test]
fn the_queue_prints_a_summary_and_a_table_in_status_style() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 1,
            free_cores: 0,
            free_ram_mb: 9 * 1024,
        },
        slots: vec![
            SlotView { slot: slot(12, SlotState::Running, "hearth", w), position: None },
            SlotView { slot: slot(13, SlotState::Queued, "props", w), position: Some(1) },
        ],
        unread: vec![("neon-1".into(), 2)],
        holds: vec![],
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 12, 5).unwrap();
    let text = format_status(&status, now);
    assert!(text.starts_with(
        "ANVIL · 4 cores, 13.0 GB for jobs · in use 4 cores, 4.0 GB · 1 running · 1 queued\n"
    ));
    assert!(text.contains("MAILBOX · 2 unread for 1 sessions"));
    assert!(text.contains("RUNNING"));
    assert!(text.contains("QUEUED #1"));
    assert!(text.contains("4c 4.0G disk"));
    assert!(text.contains("cargo test -p hearth-core"));
    assert!(text.contains("HELD"), "each hold's age has its column");
    assert!(!text.contains("keep limit"), "12 min is within a 15 min job's 30 min keep");
}

#[test]
fn a_hold_past_its_keep_limit_is_flagged_with_its_age() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let status = StatusView {
        summary: hearth_core::anvil::BudgetSummary {
            budget: Budget { cores: 4, ram_mb: 13 * 1024 },
            in_use: Load { cores: 4, ram_mb: 4096, disk_heavy: 1, exclusive: false, running: 1 },
            queued: 0,
            free_cores: 0,
            free_ram_mb: 9 * 1024,
        },
        slots: vec![SlotView {
            slot: slot(12, SlotState::Running, "hearth (mcp)", w),
            position: None,
        }],
        unread: vec![],
        holds: vec![],
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 18, 5, 0).unwrap();
    let text = format_status(&status, now);
    assert!(
        text.contains("Slot 12 (hearth (mcp)) has been held 1h 05m, past its 30 min keep limit"),
        "{text}"
    );
    let served = StatusView {
        holds: vec![HoldAge { id: 12, held_secs: 600, past_keep_limit: false }],
        ..status
    };
    assert!(
        !format_status(&served, now).contains("keep limit"),
        "serve's own figure is used when sent"
    );
}

#[test]
fn the_outbox_shows_who_got_what_and_when_it_was_read() {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
    let msg = |id, read: Option<i64>| hearth_core::AgentMessage {
        id,
        from_provider: Some(Provider::Anthropic),
        from_session_id: Some("claude-1".into()),
        to_provider: Some(Provider::Google),
        to_session_id: "neon-1".into(),
        repo: Some("hearth".into()),
        body: "Anvil landed:\nrun hearth anvil".into(),
        created_at: t0,
        read_at: read.map(|s| t0 + chrono::Duration::seconds(s)),
        needs_action: NeedsAction::None,
        depth: 0,
        sender: hearth_core::mailbox::SenderCheck::Checked,
    };
    let flagged = hearth_core::AgentMessage { needs_action: NeedsAction::Build, ..msg(3, None) };
    let one = format_message(&flagged, t0 + chrono::Duration::seconds(90));
    assert!(one.contains(" · hearth\n[Hearth mail #3 from claude-1 (claude) [build], "), "{one}");
    assert!(one.contains(hearth_core::mailbox::NOTICE), "the body comes in its frame: {one}");
    assert!(
        one.ends_with("Anvil landed:\nrun hearth anvil\n>>> end of Hearth message #3\n\n"),
        "the whole body: {one}"
    );
    let text = format_outbox(&[msg(2, None), msg(1, Some(4))]);
    assert!(text.starts_with("ID     TO"));
    assert!(text.contains("unread"));
    assert!(text.contains("Anvil landed: run hearth anvil"), "newlines folded: {text}");
    assert!(format_outbox(&[]).starts_with("Nothing sent yet"));
}

#[test]
fn run_flags_set_a_weight_only_when_given() {
    let base = RunArgs {
        kind: KindArg::Test,
        cores: None,
        ram_mb: None,
        disk: None,
        exclusive: false,
        repo: Some("hearth".into()),
        holder: None,
        provider: None,
        minutes: Some(15),
        max_minutes: None,
        build_lock: false,
        command: vec!["cargo".into(), "test".into()],
    };
    assert_eq!(base.weight(), None);
    let ask = base.ask(7);
    assert_eq!(
        (ask.holder.as_str(), ask.command.as_str(), ask.expected_secs, ask.pid),
        ("hearth", "cargo test", Some(900), 7)
    );
    let two = RunArgs { cores: Some(2), ..base.clone() };
    assert_eq!(two.weight(), Some(Weight::new(2, 4096, DiskLoad::Heavy)));
    assert!(RunArgs { exclusive: true, ..base }.weight().unwrap().exclusive);
}

#[test]
fn the_build_lock_is_written_only_for_allowed_repos_and_a_known_file() {
    let lock = PathBuf::from(r"D:\tools\parrots\build.lock");
    let mut s = AnvilSettings::default();
    assert!(build_lock_path(&s, "hearth").unwrap_err().contains("needs the lock file"));
    s.external_lock = Some(lock.clone());
    assert!(
        build_lock_path(&s, "hearth").unwrap_err().contains("not allowed for hearth"),
        "empty list: never"
    );
    s.write_lock_for = vec!["hearth".into()];
    assert_eq!(build_lock_path(&s, "hearth"), Ok(lock));
    assert!(build_lock_path(&s, "parrots").is_err(), "the pilot is Hearth's builds only");
}

#[test]
fn a_build_lock_run_never_waits_in_the_queue_but_a_plain_run_does() {
    let w = Weight::new(4, 4096, DiskLoad::Heavy);
    let queued = SlotView { slot: slot(14, SlotState::Queued, "hearth", w), position: Some(1) };
    let running = SlotView { slot: slot(15, SlotState::Running, "hearth", w), position: None };
    let why = may_start(true, &queued).unwrap_err();
    assert!(why.starts_with("MACHINE BUSY: slot 14 would wait #1"), "{why}");
    assert_eq!(may_start(true, &running), Ok(()));
    assert_eq!(may_start(false, &queued), Ok(()), "without the lock, waiting is the point");
}
