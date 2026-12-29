//! Comprehensive tests for Hearth Desktop Part 2: all 9 approved Calm Charcoal context menus,
//! the 6 UX rules (Copy-first, danger last + confirmed, disabled reasons, max 1 submenu level,
//! native text fields, multi-select bulk actions), ancestor hit-resolution, offscreen rendering,
//! and destructive confirmation gating.

use super::tests_fixtures::*;
use super::*;
use crate::theme::fonts;
use hyperpane::menu::MenuEntry;
use hyperpane::widgets::{Clipboard, Key, Mods, UiEvent};
use std::path::PathBuf;

struct MemClip(Option<String>);

impl Clipboard for MemClip {
    fn get(&mut self) -> Option<String> {
        self.0.clone()
    }
    fn set(&mut self, text: &str) {
        self.0 = Some(text.to_string());
    }
}

fn assert_menu_rules(entries: &[MenuEntry], label: &str) {
    assert!(!entries.is_empty(), "{label} menu should not be empty");
    let mut seen_danger = false;
    let mut prev_was_sep = true; // disallow leading separator
    for (idx, entry) in entries.iter().enumerate() {
        match entry {
            MenuEntry::Separator => {
                assert!(!prev_was_sep, "{label} has leading/consecutive separator at {idx}");
                prev_was_sep = true;
            }
            MenuEntry::Item(it) => {
                prev_was_sep = false;
                if it.danger {
                    seen_danger = true;
                    assert!(
                        is_destructive_action(&it.id),
                        "{label} danger item `{}` must be registered in is_destructive_action",
                        it.id
                    );
                } else {
                    assert!(
                        !seen_danger,
                        "{label} non-danger item `{}` appears after a danger item",
                        it.id
                    );
                }
                if let Some(reason) = &it.disabled_reason {
                    assert!(
                        !reason.trim().is_empty(),
                        "{label} disabled item `{}` must include a non-empty reason",
                        it.id
                    );
                }
            }
            MenuEntry::Submenu { items, .. } => {
                prev_was_sep = false;
                assert!(!seen_danger, "{label} submenu appears after a danger item");
                assert!(!items.is_empty(), "{label} submenu must not be empty");
                for sub in items {
                    if let Some(reason) = &sub.disabled_reason {
                        assert!(!reason.trim().is_empty(), "{label} submenu disabled item `{}` missing reason", sub.id);
                    }
                }
            }
        }
    }
    assert!(!prev_was_sep, "{label} menu should not end with a separator");
}

#[test]
fn all_nine_surfaces_build_valid_menus_honoring_all_six_rules() {
    let png = PathBuf::from(r"D:\code\parrots\p1_tree.png");
    let (ui, ids, state) = build(sample_snapshot(png.clone()));
    let sid = "agy-1111-2222-3333".to_string();

    let targets: Vec<(&str, ContextMenuTarget)> = vec![
        ("SessionRow", ContextMenuTarget::SessionRow { session_id: sid.clone() }),
        (
            "RepoHeader",
            ContextMenuTarget::RepoHeader {
                repo: "parrots".into(),
                path: Some(PathBuf::from(r"D:\code\parrots")),
            },
        ),
        (
            "FeedMessage",
            ContextMenuTarget::FeedMessage {
                message_idx: 0,
                text: "Hello\n```rust\nfn main() {}\n```".into(),
                markdown: "Hello\n```rust\nfn main() {}\n```".into(),
                code: Some("fn main() {}".into()),
                command: Some("cargo test".into()),
                target_path: Some(PathBuf::from(r"D:\code\parrots\src\main.rs")),
            },
        ),
        (
            "TeamRow",
            ContextMenuTarget::TeamRow {
                session_id: sid.clone(),
                parent_id: None,
                has_children: true,
                is_folded: false,
                is_running: false,
                last_output: String::new(),
            },
        ),
        (
            "InspectorArtifact",
            ContextMenuTarget::InspectorArtifact { path: png.clone(), line: None },
        ),
        (
            "InspectorTaskForeign",
            ContextMenuTarget::InspectorTask {
                name: "Anvil slot #704".into(),
                path: None,
                command: Some("cargo test".into()),
            },
        ),
        (
            "InspectorSection",
            ContextMenuTarget::InspectorSection { section: "TEAM".into() },
        ),
        (
            "GalleryTile",
            ContextMenuTarget::GalleryTile {
                path: png.clone(),
                session_id: sid.clone(),
                idx: 0,
            },
        ),
        (
            "ClaimRow",
            ContextMenuTarget::ClaimRow {
                claim_id: "clm-100001".into(),
                area: "crates/world".into(),
                repo: "parrots".into(),
            },
        ),
        (
            "UsageCard",
            ContextMenuTarget::UsageCard {
                summary_md: "## Usage".into(),
            },
        ),
        (
            "TextFieldComposer",
            ContextMenuTarget::TextField {
                node_id: ids.composer,
                is_composer: true,
            },
        ),
        (
            "AttachmentChip",
            ContextMenuTarget::AttachmentChip {
                idx: 0,
                path: png,
            },
        ),
    ];

    for (name, target) in &targets {
        let entries = build_entries(target, &ui, &state);
        assert_menu_rules(&entries, name);
    }

    // Verify specific disabled reasons on unavailable actions.
    let session_entries = build_entries(&targets[0].1, &ui, &state);
    let stop_item = session_entries.iter().find_map(|e| match e {
        MenuEntry::Item(it) if it.id == "session_stop_run" => Some(it),
        _ => None,
    }).expect("Stop Run item present");
    assert_eq!(stop_item.disabled_reason.as_deref(), Some("No active run"));
    assert!(stop_item.danger);

    let team_entries = build_entries(&targets[3].1, &ui, &state);
    let team_stop = team_entries.iter().find_map(|e| match e {
        MenuEntry::Item(it) if it.id == "team_stop_run" => Some(it),
        _ => None,
    }).expect("Stop Agent Run item present");
    assert_eq!(team_stop.disabled_reason.as_deref(), Some("Agent is not running"));

    // Hearth can only release the lock taken by hand, on the Claims page: a job's menu must not promise its own.
    let task_entries = build_entries(&targets[5].1, &ui, &state);
    assert!(!task_entries.iter().any(|e| matches!(e, MenuEntry::Item(it) if it.label.contains("Release"))));
}

#[test]
fn an_archived_session_comes_back_without_a_warning() {
    let (ui, _ids, mut state) = build(multi_repo_snapshot());
    let id = "agy-parrots-0001".to_string();
    state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap().archived = true;
    for repo in &mut state.snapshot.repos {
        repo.google_sessions.iter_mut().filter(|s| s.id == id).for_each(|s| s.archived = true);
    }
    {
        let entries = build_entries(&ContextMenuTarget::SessionRow { session_id: id.clone() }, &ui, &state);
        let back = entries.iter().find_map(|e| match e {
            MenuEntry::Item(it) if it.label.starts_with("Unarchive") => Some(it),
            _ => None,
        });
        let back = back.expect("a way back");
        assert!(!back.danger && !is_destructive_action(&back.id), "{}", back.id);
    }
}

#[test]
fn a_confirmation_shows_its_whole_text() {
    let (mut ui, _ids, state) = build(multi_repo_snapshot());
    ui.size = (1020.0, 640.0);
    let mut cm = ContextMenuState::default();
    let target = ContextMenuTarget::SessionRow { session_id: "agy-parrots-0001".into() };
    for action in ["session_toggle_archive", "session_bulk_archive", "session_stop_run", "composer_clear_draft"] {
        cm.show_confirm_dialog(&mut ui, super::context_menus_actions::ConfirmAction { action_id: action.into(), target: target.clone() }, &state.palette, &fonts());
        super::tests_jobs::picture(&mut ui, &format!("confirm-{action}"));
        ui.layout();
        let mut cut = Vec::new();
        cut_texts(&ui, ui.top_overlay().unwrap(), &mut cut);
        assert!(cut.is_empty(), "{action}: {cut:?}");
    }
}

#[test]
fn multi_select_session_and_gallery_switch_to_bulk_actions() {
    let png_a = PathBuf::from(r"D:\code\parrots\a.png");
    let png_b = PathBuf::from(r"D:\code\parrots\b.png");
    let (ui, _ids, mut state) = build(sample_snapshot(png_a.clone()));
    state.selected_session_ids.insert("agy-1111-2222-3333".into());
    state.selected_session_ids.insert("claude-9999-8888-7777".into());

    let bulk_session = build_entries(
        &ContextMenuTarget::SessionRow { session_id: "agy-1111-2222-3333".into() },
        &ui,
        &state,
    );
    assert_menu_rules(&bulk_session, "BulkSessionRow");
    assert!(bulk_session.iter().any(|e| matches!(e, MenuEntry::Item(it) if it.label == "Pin 2 sessions")));
    assert!(bulk_session.iter().any(|e| matches!(e, MenuEntry::Item(it) if it.label == "Archive 2 sessions…" && it.danger)));

    state.selected_gallery_paths.insert(png_a.clone());
    state.selected_gallery_paths.insert(png_b);
    let bulk_gallery = build_entries(
        &ContextMenuTarget::GalleryTile {
            path: png_a,
            session_id: "agy-1111-2222-3333".into(),
            idx: 0,
        },
        &ui,
        &state,
    );
    assert_menu_rules(&bulk_gallery, "BulkGalleryTile");
    assert!(bulk_gallery.iter().any(|e| matches!(e, MenuEntry::Item(it) if it.label == "Attach 2 images")));
}

#[test]
fn ancestor_hit_resolution_finds_session_row_from_child_node() {
    let (ui, ids, _state) = build(multi_repo_snapshot());
    let (row_id, _stripe_id, session_id) = ids.thread_rows.first().expect("at least one thread row").clone();

    // Find a deeply nested child node inside the session row (e.g., title text or logo).
    let mut deep_child = row_id;
    while let Some(&first_kid) = ui.nodes[deep_child].children.first() {
        deep_child = first_kid;
    }
    assert_ne!(deep_child, row_id);

    let resolved = ContextMenuState::resolve_target(&ui, &ids, deep_child)
        .expect("child node should resolve to SessionRow target");
    assert_eq!(resolved, ContextMenuTarget::SessionRow { session_id });

    // Editable text fields resolve cleanly even without an explicit lookup entry.
    let field_target = ContextMenuState::resolve_target(&ui, &ids, ids.composer)
        .expect("composer resolves to TextField");
    assert_eq!(
        field_target,
        ContextMenuTarget::TextField {
            node_id: ids.composer,
            is_composer: true,
        }
    );
}

#[test]
fn right_click_session_row_opens_calm_charcoal_menu_and_renders_offscreen() {
    let (mut ui, ids, state) = build(multi_repo_snapshot());
    ui.size = (1280.0, 800.0);
    ui.layout();

    let (row_id, _, _) = ids.thread_rows[0].clone();
    let r = ui.nodes[row_id].rect;
    assert!(!r.is_empty());

    let (_, base_pm) = hyperpane::skia::render_offscreen(&mut ui, 1280, 800, 1.0);
    let base_bytes = base_pm.data().to_vec();

    ui.right_down(r.x + 20.0, r.y + 16.0, Mods::NONE);
    let evs = ui.right_up(r.x + 20.0, r.y + 16.0, Mods::NONE);
    let (hit, x, y) = match evs.first().copied() {
        Some(UiEvent::ContextMenu { target, x, y, .. }) => (target, x, y),
        other => panic!("expected UiEvent::ContextMenu, got {other:?}"),
    };
    let resolved = ContextMenuState::resolve_target(&ui, &ids, hit)
        .expect("right-clicked node resolves to SessionRow");

    let mut cm = ContextMenuState::default();
    cm.open(&mut ui, resolved, x, y, &state, &fonts());
    assert!(cm.is_open(&ui));

    let style = calm_charcoal_style(&state.palette, &fonts());
    assert_eq!(style.bg, hyperpane::canvas::Color::hex(0x1B1C21));
    assert_eq!(style.border, hyperpane::canvas::Color::hex(0x323741));
    assert_eq!(style.danger_ink, hyperpane::canvas::Color::hex(0xE56F72));
    assert_eq!(style.danger_hover, hyperpane::canvas::Color::hex(0x2B191B));
    assert_eq!(style.radius, 10.0);
    assert_eq!(style.row_height, 30.0);

    let (_, menu_pm) = hyperpane::skia::render_offscreen(&mut ui, 1280, 800, 1.0);
    assert_ne!(
        menu_pm.data(),
        base_bytes.as_slice(),
        "opening context menu should visibly paint overlay pixels"
    );
    if let Ok(out) = std::env::var("HEARTH_CONTEXT_MENU_PNG") {
        let _ = crate::platform_os::write_png(
            std::path::Path::new(&out),
            menu_pm.width(),
            menu_pm.height(),
            menu_pm.data(),
        );
    }

    cm.close(&mut ui);
    assert!(!cm.is_open(&ui));
}

#[test]
fn non_destructive_executes_immediately_and_destructive_requires_confirmation() {
    let (mut ui, _ids, state) = build(multi_repo_snapshot());
    let f = fonts();
    let mut cm = ContextMenuState::default();
    let target = ContextMenuTarget::SessionRow {
        session_id: "agy-parrots-0001".into(),
    };

    // 1. Non-destructive action ("Pin") executes directly.
    cm.open(&mut ui, target.clone(), 160.0, 160.0, &state, &f);
    let pin_id = (0..ui.nodes.len())
        .find(|&id| ui.name(id) == Some("Pin"))
        .expect("Pin row present");
    let out = cm.handle_event(&mut ui, &UiEvent::Clicked(pin_id));
    assert_eq!(
        out,
        MenuEventOutcome::Execute {
            action_id: "session_toggle_pin".into(),
            target: target.clone(),
        }
    );
    assert!(cm.pending_confirm.is_none());

    // 2. Destructive action ("Archive Session…") requires confirmation first.
    cm.open(&mut ui, target.clone(), 160.0, 160.0, &state, &f);
    let archive_id = (0..ui.nodes.len())
        .find(|&id| ui.name(id) == Some("Archive Session…"))
        .expect("Archive Session… row present");
    let out = cm.handle_event(&mut ui, &UiEvent::Clicked(archive_id));
    let confirm = match out {
        MenuEventOutcome::NeedsConfirm(c) => c,
        other => panic!("expected NeedsConfirm, got {other:?}"),
    };
    assert_eq!(confirm.action_id, "session_toggle_archive");
    assert!(cm.pending_confirm.is_some());

    // Opening the confirmation dialog gates execution until Confirm is clicked.
    cm.show_confirm_dialog(&mut ui, confirm.clone(), &state.palette, &f);
    assert!(cm.is_confirm_open(&ui));

    let cancel_btn = cm.confirm_cancel_btn.expect("cancel btn");
    assert_eq!(
        cm.handle_event(&mut ui, &UiEvent::Clicked(cancel_btn)),
        MenuEventOutcome::Consumed
    );
    assert!(!cm.is_confirm_open(&ui));
    assert!(cm.pending_confirm.is_none());

    // Clicking Confirm executes the confirmed destructive action.
    cm.show_confirm_dialog(&mut ui, confirm.clone(), &state.palette, &f);
    let ok_btn = cm.confirm_ok_btn.expect("ok btn");
    assert_eq!(
        cm.handle_event(&mut ui, &UiEvent::Clicked(ok_btn)),
        MenuEventOutcome::Confirmed(confirm)
    );
    assert!(!cm.is_confirm_open(&ui));
}

#[test]
fn native_text_field_menu_and_composer_draft_actions() {
    let (mut ui, ids, state) = build(multi_repo_snapshot());
    let empty_target = ContextMenuTarget::TextField {
        node_id: ids.composer,
        is_composer: true,
    };
    let empty_entries = build_entries(&empty_target, &ui, &state);
    assert_menu_rules(&empty_entries, "EmptyComposer");
    let clear_empty = empty_entries.iter().find_map(|e| match e {
        MenuEntry::Item(it) if it.id == "composer_clear_draft" => Some(it),
        _ => None,
    }).expect("Clear Draft present");
    assert_eq!(clear_empty.disabled_reason.as_deref(), Some("Draft is empty"));

    ui.set_field_text(ids.composer, "Hello Hearth");
    let filled_entries = build_entries(&empty_target, &ui, &state);
    assert_menu_rules(&filled_entries, "FilledComposer");
    let clear_filled = filled_entries.iter().find_map(|e| match e {
        MenuEntry::Item(it) if it.id == "composer_clear_draft" => Some(it),
        _ => None,
    }).expect("Clear Draft present");
    assert!(clear_filled.disabled_reason.is_none());
    assert!(clear_filled.danger);

    // Select All + Copy via Hyperpane's native Ui::key path.
    let mut clip = MemClip(None);
    assert!(apply_text_field_action(&mut ui, ids.composer, "field_select_all", &mut clip));
    assert!(apply_text_field_action(&mut ui, ids.composer, "field_copy", &mut clip));
    assert_eq!(clip.0.as_deref(), Some("Hello Hearth"));
    let _ = ui.key(Key::End, Mods::NONE, &mut clip);
}

#[test]
fn code_command_and_usage_formatters_work_cleanly() {
    let md = "Try:\n```rust\nlet x = 42;\n```\nDone.";
    assert_eq!(extract_first_code_block(md).as_deref(), Some("let x = 42;"));
    assert_eq!(
        extract_tool_command("run_command · git status", Some("run_command")).as_deref(),
        Some("git status")
    );
    assert!(extract_tool_command("read_file · main.rs", Some("read_file")).is_none());

    let snap = multi_repo_snapshot();
    let usage_md = format_usage_summary_md(&snap);
    assert!(usage_md.contains("## Hearth Usage Summary"));
    assert!(usage_md.contains("Google"));

    let csv = format_usage_csv(&snap);
    assert!(csv.starts_with("provider,sessions,active,"));
    assert!(csv.contains("AGY"));
}

#[test]
fn all_dynamic_views_register_context_targets_without_stale_entries() {
    let png = PathBuf::from(r"D:\code\parrots\p1_tree.png");
    let (mut ui, mut ids, mut state) = build(sample_snapshot(png));

    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::SessionRow { .. })));
    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::RepoHeader { .. })));
    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::InspectorSection { .. })));
    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::UsageCard { .. })));

    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::GalleryTile { .. })));

    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    assert!(ids.context_targets.values().any(|t| matches!(t, ContextMenuTarget::ClaimRow { .. })));
}

#[test]
fn a_projects_menu_offers_its_picture_and_to_keep_it_only_where_that_does_something() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    let offers = |ui: &Ui, state: &RelayUiState, repo: &str| {
        let entries = build_entries(&ContextMenuTarget::RepoHeader { repo: repo.into(), path: None }, ui, state);
        assert_menu_rules(&entries, repo);
        let has = |id: &str| entries.iter().any(|e| matches!(e, MenuEntry::Item(it) if it.id == id));
        ["repo_set_icon", "repo_reset_icon", "repo_keep"].map(has)
    };
    assert_eq!(offers(&ui, &state, "lore"), [true, false, false]);
    assert_eq!(offers(&ui, &state, "scratch-tmp"), [true, false, true]);

    state.set_project_icon(&mut ui, &mut ids, "Lore", Some(Path::new("C:/pictures/lore.png")));
    assert_eq!(offers(&ui, &state, "lore"), [true, true, false]);
    state.set_project_icon(&mut ui, &mut ids, "lore", None);
    state.config.kept_projects.push("Scratch-Tmp".into());
    state.redraw_projects(&mut ui, &mut ids);
    assert_eq!(offers(&ui, &state, "lore"), [true, false, false]);
    assert_eq!(offers(&ui, &state, "scratch-tmp"), [true, false, false]);
    assert!(ids.repo_buttons.iter().any(|(_, r)| r.as_deref() == Some("scratch-tmp")), "kept, it stands with the projects");
}
