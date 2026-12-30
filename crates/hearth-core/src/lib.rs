//! # Hearth Core — Hexagonal / DDD Workspace Architecture
//!
//! Organized into four explicit layers so humans and agents can locate any rule or
//! integration boundary immediately (top-level modules remain re-exported for
//! backwards compatibility):
//!
//! - [`domain`] — Pure domain entities, value objects, and policies (`model`, `quota_policy`,
//!   `run_mode`, `run_control`, `model_catalog`, `keymap`, `anvil`, `mailbox`, `ledger`).
//! - [`ports`] — Hexagonal abstractions & contracts (`providers` — `ProviderAdapter`,
//!   `ProviderRegistry`, `Capabilities`, `ProviderId`).
//! - [`application`] — Orchestrated use cases & projections (`engine`, `snapshot`, `refresh`,
//!   `gallery`, `history`, `session_prefs`).
//! - [`adapters`] — Concrete infrastructure & provider integrations (`agy`, `claude`, `acp`,
//!   `runner`, `db`, `serve`, `git`, `lore`, `os`, `config`, `paths`, `repo`).

mod acp;
pub mod agy;
pub mod agy_box;
pub mod anvil;
pub mod artifact_bundle;
pub mod artifact_index;
pub mod artifact_scan;
pub mod claude;
pub mod config;
pub mod copy_links;
pub mod db;
pub mod delegation;
pub mod desktop_request;
pub mod desktop_window;
pub mod dev_pages;
pub mod engine;
pub mod gallery;
pub mod gateway;
pub mod git;
pub mod hand_over;
mod harness_notice;
pub mod history;
pub mod holder;
pub mod key_store;
pub mod key_vault;
pub mod keymap;
pub mod ledger;
mod loopback;
#[cfg(test)]
mod tests_hostile;
pub mod lore;
pub mod machine;
pub mod mailbox;
pub mod model;
pub mod model_catalog;
pub mod model_lists;
pub mod openai_compat;
pub mod opencode;
pub mod opencode_store;
pub mod os;
pub mod path_key;
pub mod paths;
pub mod phone_dev;
pub mod platforms;
pub mod provider_limits;
pub mod providers;
pub mod quota_policy;
pub mod refresh;
pub mod repo;
pub mod run_control;
pub mod run_mode;
pub mod route;
pub mod runner;
pub mod serve;
pub mod session_guard;
pub mod install;
pub mod sign_in;
pub mod session_prefs;
pub mod snapshot;
pub mod stderr_tail;
pub mod tasks;
pub mod updates;
pub mod work;

/// Pure domain entities, value objects, and scheduling/coordination policies.
pub mod domain {
    pub use crate::{anvil, keymap, ledger, mailbox, model, model_catalog, quota_policy, run_control, run_mode};
}

/// Hexagonal port traits & capability registries separating core rules from provider CLIs.
pub mod ports {
    pub use crate::providers;
}

/// Application use cases, workspace snapshot aggregation, and transcript paging.
pub mod application {
    pub use crate::{engine, gallery, history, refresh, session_prefs, snapshot};
}

/// Infrastructure & provider adapters (CLI parsers, ACP JSON-RPC, SQLite, daemon IPC, Git, OS).
pub mod adapters {
    pub use crate::{
        agy, claude, config, db, desktop_request, git, key_store, lore, openai_compat, opencode, opencode_store, os, paths,
        repo, runner, serve, session_guard, stderr_tail, tasks,
    };
}

pub use harness_notice::harness_notice;
pub use agy::{fetch_agy_usage, parse_agy_usage_json, scan_agy_sessions};
pub use artifact_index::{
    artifacts_json, list_artifacts, reindex as reindex_artifacts, session_artifacts, ArtifactListing, PassReport,
};
pub use artifact_bundle::{
    bundle_html_artifact, bundle_html_str, bundle_html_str_strict, BundleReport,
};
pub use artifact_scan::{
    is_excluded_artifact_path, scan_session_artifacts, scan_session_artifacts_with_messages,
    ArtifactKind, SessionArtifact,
};
pub use claude::{compute_claude_usage_buckets, scan_claude_sessions};
pub use config::{
    launch_provider_login, probe_diagnostics, register_hearth_mcp_in_agy,
    CliLogin, HearthConfig, NoticeConfig, ProviderConfig, ProviderHealth, SystemDiagnostics, TerminalPreference,
};
pub use db::{ArtifactQuery, DelegationSource, HearthDb, IndexedArtifact, ProjectRow, SessionFiles, SessionSyncMeta, SessionUserPrefs, TrackedWorktree, WorktreeStatus};
pub use engine::{
    fmt_bytes, fmt_duration, fmt_relative, fmt_tokens, fmt_turn_secs, ActiveBuildLock, ActiveClaim,
    Artifact, EnginePaths, HandoffRequest, HearthEngine, QuotaEntry, QuotaInfo, RepoSummary,
    SendOutcome, SendRequest, Session, Snapshot, SnapshotStats,
};
pub use gallery::collect_gallery;
pub use history::{read_history_after, read_history_before, HistoryMessage, HistoryPage};
pub use key_store::{scan_key_statuses, KeyFileStatus};
pub use ledger::{areas_overlap, detect_overlaps, Ledger};
pub use lore::{lore_handoff_hint, probe_lore_status, LoreStatus};
pub use mailbox::{AgentMessage, MailError, NeedsAction, NewMessage};
pub use model::*;
pub use model_catalog::{
    by_effort, is_model_id, parse_agy_models, split_effort, with_effort, transcript_model_id, Effort, ModelOption,
};
pub use model_lists::{fetch_models, models_are_old, name_to_follow, newest_model, save_models, saved_models};
pub use openai_compat::preset_for;
pub use paths::{pasted_dir, HearthPaths};
pub use quota_policy::{
    counting_windows, format_quota_summary, is_estimated_bucket, provider_floor_percent, reset_passed, summarize_provider_quota,
    tightest_window, used_up, used_up_words, window_name, ProviderQuotaSummary,
};
pub use repo::{discover_repos, resolve_repo_name, KnownRepo};
pub use run_control::{RunControl, RunOutcome};
pub use run_mode::RunMode;
pub use runner::{
    build_handoff_prompt, classify_run_error, execute_run, execute_run_with_control,
    format_prompt_with_attachments, launch_interactive_terminal, sample_ask, Ask, AskKind, AskQuestion, AskReply, RunEvent,
    RunRequest, RunResult,
};
pub use session_prefs::RunChoice;
pub use snapshot::{build_snapshot, load_fast_snapshot};
pub use tasks::{scan_session_background_tasks, BackgroundTaskInfo};
pub use work::{PlanStep, StepState, Work};

#[cfg(test)]
mod speed_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn parses_real_agy_usage_json() {
        let sample = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.93,"reset_time":"2026-12-18T16:10:14Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.66,"reset_time":"2026-12-11T21:10:14Z"}]}]}}}"#;
        let buckets = parse_agy_usage_json(sample).expect("parse usage");
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].id, "gemini-weekly");
        assert!((buckets[1].remaining_fraction - 0.66).abs() < 1e-6);
        assert!(buckets[1].reset_time.is_some());
    }

    #[test]
    fn scans_both_providers_groups_by_repo_and_detects_claims_and_gallery() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // Fake repo under code root
        let parrots = root.join("code").join("parrots");
        fs::create_dir_all(parrots.join(".git")).unwrap();
        let img = parrots.join("p1_tree.png");
        fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();

        // Fake agy transcript
        let agy_conv = root.join("agy").join("conv-1111-aaaa");
        let agy_logs = agy_conv.join(".system_generated").join("logs");
        fs::create_dir_all(&agy_logs).unwrap();
        let now = Utc::now();
        let t0 = (now - chrono::Duration::seconds(30)).to_rfc3339();
        let t1 = (now - chrono::Duration::seconds(5)).to_rfc3339();
        let img_escaped = img.to_string_lossy().replace('\\', "\\\\");
        let agy_lines = format!(
            "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nGenerate p1_tree for parrots in Moncada\\n</USER_REQUEST>\"}}\n\
             {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1200,\"cache_read_tokens\":400,\"output_tokens\":300,\"content\":\"Saved {img_escaped}\"}}\n"
        );
        fs::write(agy_logs.join("transcript.jsonl"), agy_lines).unwrap();

        // Fake claude transcript
        let claude_proj = root.join("claude").join("D--code-parrots");
        fs::create_dir_all(&claude_proj).unwrap();
        let cwd_escaped = parrots.to_string_lossy().replace('\\', "\\\\");
        let claude_lines = format!(
            "{{\"type\":\"user\",\"sessionId\":\"cl-9999\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"master\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire foliage wind shader\"}}}}\n\
             {{\"type\":\"assistant\",\"sessionId\":\"cl-9999\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"master\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":5000,\"output_tokens\":800,\"cache_read_input_tokens\":12000}}}}}}\n"
        );
        fs::write(claude_proj.join("cl-9999.jsonl"), claude_lines).unwrap();

        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("relay"),
            code_roots: vec![root.join("code")],
        };

        // Add overlapping claims + build lock
        let ledger = Ledger::new(paths.clone());
        let (_, ov1) = ledger
            .add_claim("parrots", "crates/world", Provider::Anthropic, Some("cl-9999".into()), "foliage")
            .unwrap();
        assert!(ov1.is_empty());
        let (_, ov2) = ledger
            .add_claim("parrots", "crates/world/src/trees.rs", Provider::Google, Some("conv-1111-aaaa".into()), "trees")
            .unwrap();
        assert_eq!(ov2.len(), 1);

        ledger
            .acquire_build_lock("relay-test", Some(Provider::Anthropic), "parrots", "cargo test", std::process::id())
            .unwrap();

        let snap = build_snapshot(&paths);
        assert_eq!(snap.all_sessions.len(), 2);
        assert_eq!(snap.total_count(Provider::Google), 1);
        assert_eq!(snap.total_count(Provider::Anthropic), 1);
        assert_eq!(snap.active_count(Provider::Anthropic), 1); // fresh tool_use
        assert_eq!(snap.overlaps.len(), 1);
        assert!(snap.build_lock.is_some());
        assert_eq!(snap.gallery.len(), 1);
        assert_eq!(snap.gallery[0].name, "p1_tree.png");

        let parrots_group = snap.repos.iter().find(|r| r.name == "parrots").unwrap();
        assert_eq!(parrots_group.google_sessions.len(), 1);
        assert_eq!(parrots_group.anthropic_sessions.len(), 1);
        assert_eq!(parrots_group.google_tokens.total(), 1900);
        assert_eq!(parrots_group.anthropic_tokens.total(), 17800);

        // Verify handoff prompt builder carries full Session ID, resume hint, notes, output + PNG path
        let mut handoff_src = parrots_group.google_sessions[0].clone();
        handoff_src.notes = "Keep cel shading warm on pine needles".into();
        let handoff = build_handoff_prompt(&handoff_src, "Use this lookdev ref");
        assert!(handoff.contains("Google (Antigravity)"));
        assert!(handoff.contains("Session ID: conv-1111-aaaa"));
        assert!(handoff.contains("agy -r conv-1111-aaaa"));
        assert!(handoff.contains("Keep cel shading warm on pine needles"));
        assert!(handoff.contains("p1_tree.png"));
        assert!(handoff.contains("Use this lookdev ref"));

        // Verify SQLite fast snapshot + user prefs survive subsequent scans
        let db = HearthDb::open(&paths).expect("open hearth.db");
        db.set_session_pinned("conv-1111-aaaa", true).unwrap();
        db.set_session_notes("conv-1111-aaaa", "Pinned lookdev thread")
            .unwrap();
        db.set_session_archived("cl-9999", true).unwrap();
        drop(db);

        let fast = load_fast_snapshot(&paths).expect("load_fast_snapshot");
        assert_eq!(fast.all_sessions.len(), 2);
        let fast_agy = fast.find_session("conv-1111-aaaa").unwrap();
        assert!(fast_agy.pinned);
        assert_eq!(fast_agy.notes, "Pinned lookdev thread");
        assert!(fast.find_session("cl-9999").unwrap().archived);

        let snap2 = build_snapshot(&paths);
        assert_eq!(snap2.all_sessions[0].id, "conv-1111-aaaa");
        assert!(snap2.all_sessions[0].pinned);
        assert_eq!(snap2.all_sessions[0].notes, "Pinned lookdev thread");
        assert!(snap2.find_session("cl-9999").unwrap().archived);
    }

    #[test]
    fn area_overlap_handles_wildcards_and_nested_paths() {
        assert!(areas_overlap("*", "src/main.rs"));
        assert!(areas_overlap("crates/hp-3d", "crates/hp-3d/src/sky.rs"));
        assert!(!areas_overlap("crates/hp-3d", "crates/hp-3d-extra"));
        assert!(!areas_overlap("crates/hp-2d", "crates/hp-3d"));
    }
}
