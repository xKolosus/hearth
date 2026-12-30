use super::status::cmd_usage_inner;
use super::tests::{run_cli, seed_dual_provider_fixture, test_engine};
use super::{Cli, Cmd};
use chrono::{Duration, Utc};
use clap::Parser;
use hearth_core::{HearthConfig, HearthEngine, Provider, QuotaBucket, Snapshot};
use std::fs;
use tempfile::TempDir;

#[test]
fn cli_status_demo_human_and_json_output() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);

    let human = run_cli(&engine, &["hearth", "--demo", "status"]).unwrap();
    assert!(human.contains("HEARTH · 4 sessions (Anthropic: 2, Google: 2)"));
    assert!(human.contains("Anvil Lock : FREE"));
    assert!(human.contains("Google Mana:"));
    assert!(human.contains("5h=66%"));
    assert!(human.contains("weekly=93%"));
    assert!(human.contains("harbour"));
    assert!(human.contains("meadow"));

    let filtered =
        run_cli(&engine, &["hearth", "--demo", "status", "--repo", "meadow"]).unwrap();
    assert!(filtered.contains("meadow"));
    assert!(!filtered.contains("harbour"));

    let json_out = run_cli(&engine, &["hearth", "--demo", "status", "--json"]).unwrap();
    let snap: Snapshot = serde_json::from_str(&json_out).expect("valid snapshot json");
    assert_eq!(snap.sessions.len(), 4);
    assert_eq!(snap.stats.anthropic_sessions, 2);
    assert_eq!(snap.stats.google_sessions, 2);
    assert_eq!(snap.google_quota.buckets.len(), 3);
}

#[test]
fn cli_status_and_gallery_against_tempdir_fixture() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_dual_provider_fixture(&tmp);

    // Seed cached quota and active build lock inside TempDir state
    engine
        .ledger()
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour Limit".into(),
            window: "5h".into(),
            remaining_fraction: 0.72,
            reset_time: Some(Utc::now() + Duration::minutes(40)),
            description: None,
        }])
        .unwrap();
    engine
        .acquire_lock("parrots", Provider::Anthropic, "cargo test -p world")
        .unwrap();

    let human = run_cli(&engine, &["hearth", "status"]).unwrap();
    assert!(human.contains("HEARTH · 2 sessions (Anthropic: 1, Google: 1)"));
    assert!(human.contains("Anvil Lock : HELD by ANTHROPIC on parrots"));
    assert!(human.contains("Google Mana:"));
    assert!(human.contains("5h=72%"));
    assert!(human.contains("CLAUDE"));
    assert!(human.contains("AGY"));
    assert!(human.contains("TOOL:Edit"));

    let json_out = run_cli(&engine, &["hearth", "status", "--json"]).unwrap();
    let snap: Snapshot = serde_json::from_str(&json_out).expect("parse status json");
    assert_eq!(snap.stats.total_sessions, 2);
    assert_eq!(snap.stats.total_images, 1);
    assert!(snap.build_lock.is_some());

    // Gallery lists discovered PNG artifact and filters cleanly by repo
    let gal_all = run_cli(&engine, &["hearth", "gallery"]).unwrap();
    assert!(gal_all.contains("p1_tree.png"));
    assert!(gal_all.contains("parrots"));
    assert!(gal_all.contains("4 KB"));

    let gal_match =
        run_cli(&engine, &["hearth", "gallery", "--repo", "parrots"]).unwrap();
    assert!(gal_match.contains("p1_tree.png"));

    let gal_empty =
        run_cli(&engine, &["hearth", "gallery", "--repo", "nonexistent"]).unwrap();
    assert!(gal_empty.contains("No image artifacts found."));
}

#[test]
fn cli_claim_overlap_and_release_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);

    let out = run_cli(
        &engine,
        &[
            "hearth",
            "claim",
            "parrots",
            "crates/world",
            "-p",
            "claude",
            "-m",
            "foliage",
        ],
    )
    .unwrap();
    assert!(out.contains("Claimed parrots:crates/world for ANTHROPIC (foliage)"));

    // Nested path overlap is rejected fail-closed
    let err = run_cli(
        &engine,
        &[
            "hearth",
            "claim",
            "parrots",
            "crates/world/src/trees.rs",
            "-p",
            "agy",
            "-m",
            "trees",
        ],
    )
    .unwrap_err();
    assert!(err.contains("Overlap with CLAUDE claim on parrots:crates/world"));

    // Release clears the claim so the nested path can now be claimed
    let rel = run_cli(
        &engine,
        &["hearth", "claim", "parrots", "crates/world", "--release"],
    )
    .unwrap();
    assert!(rel.contains("Released 1 claim(s) on parrots:crates/world"));

    let retry = run_cli(
        &engine,
        &[
            "hearth",
            "claim",
            "parrots",
            "crates/world/src/trees.rs",
            "-p",
            "agy",
            "-m",
            "trees",
        ],
    )
    .unwrap();
    assert!(retry.contains("Claimed parrots:crates/world/src/trees.rs for GOOGLE"));
}

#[test]
fn cli_lock_status_acquire_conflict_and_release() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);

    let free = run_cli(&engine, &["hearth", "lock", "status"]).unwrap();
    assert_eq!(free.trim(), "FREE");

    let acq = run_cli(
        &engine,
        &[
            "hearth",
            "lock",
            "acquire",
            "parrots",
            "-p",
            "google",
            "cargo test",
        ],
    )
    .unwrap();
    assert!(acq.contains("Acquired Anvil lock for parrots (GOOGLE): cargo test"));

    // Second acquire fails while held
    let conflict = run_cli(
        &engine,
        &[
            "hearth",
            "lock",
            "acquire",
            "lore",
            "-p",
            "claude",
            "mvn test",
        ],
    )
    .unwrap_err();
    assert!(conflict.contains("Anvil lock already held"));

    let held = run_cli(&engine, &["hearth", "lock", "status"]).unwrap();
    assert!(held.contains("HELD by GOOGLE on parrots"));
    assert!(held.contains("cargo test"));

    let rel1 = run_cli(&engine, &["hearth", "lock", "release"]).unwrap();
    assert!(rel1.contains("Released Anvil lock."));

    let rel2 = run_cli(&engine, &["hearth", "lock", "release"]).unwrap();
    assert!(rel2.contains("Anvil lock was already free."));
}

#[test]
fn lock_status_shows_the_machines_lock_and_acquire_refuses_while_it_is_held() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);
    let file = tmp.path().join("build.lock");
    hearth_core::serve::AnvilSettings { external_lock: Some(file.clone()), ..Default::default() }
        .save(&engine.paths.raw)
        .unwrap();
    fs::write(&file, "parrots-characters slot_head: gaits, cap 55 min 19:32:26\n").unwrap();

    let st = run_cli(&engine, &["hearth", "lock", "status"]).unwrap();
    assert!(st.starts_with("Machine lock: HELD ("), "{st}");
    assert!(st.contains("parrots-characters slot_head"), "{st}");
    assert!(st.contains("Hearth's own lock: FREE"), "{st}");

    let refused = run_cli(
        &engine,
        &["hearth", "lock", "acquire", "hearth", "-p", "claude", "cargo test"],
    )
    .unwrap_err();
    assert!(refused.contains("queue heavy work with `hearth run`"), "{refused}");
    assert!(engine.current_lock().is_none(), "nothing was written to Hearth's own lock");

    fs::remove_file(&file).unwrap();
    let st = run_cli(&engine, &["hearth", "lock", "status"]).unwrap();
    assert!(st.starts_with("Machine lock: FREE ("), "{st}");
}

#[test]
fn cli_usage_formats_cached_quota_and_repo_breakdown() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_dual_provider_fixture(&tmp);

    // Without cached quota, prints unavailable notice + repo breakdown
    let mut out_empty = Vec::new();
    cmd_usage_inner(&engine, false, &mut out_empty).unwrap();
    let text_empty = String::from_utf8(out_empty).unwrap();
    assert!(text_empty.contains("Google Antigravity Quota"));
    assert!(text_empty.contains("unavailable"));
    assert!(text_empty.contains("parrots"));
    assert!(text_empty.contains("1/1"));

    // With cached quota, formats percentages and reset times
    engine
        .ledger()
        .write_cached_quota(&[
            QuotaBucket {
                provider: Provider::Google,
                group: "Gemini Models".into(),
                id: "gemini-5h".into(),
                name: "Five Hour Limit".into(),
                window: "5h".into(),
                remaining_fraction: 0.66,
                reset_time: Some(Utc::now() + Duration::minutes(45)),
                description: None,
            },
            QuotaBucket {
                provider: Provider::Google,
                group: "Gemini Models".into(),
                id: "gemini-weekly".into(),
                name: "Weekly Limit".into(),
                window: "weekly".into(),
                remaining_fraction: 0.93,
                reset_time: None,
                description: None,
            },
        ])
        .unwrap();

    let mut out_cached = Vec::new();
    cmd_usage_inner(&engine, false, &mut out_cached).unwrap();
    let text_cached = String::from_utf8(out_cached).unwrap();
    assert!(text_cached.contains("66.0%"));
    assert!(text_cached.contains("93.0%"));
    assert!(text_cached.contains("Gemini Models"));
    assert!(text_cached.contains("17.8k")); // Anthropic tokens in fixture
    assert!(text_cached.contains("1.9k")); // Google tokens in fixture
}

#[test]
fn cli_open_error_paths() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_dual_provider_fixture(&tmp);

    // `open` fails cleanly without spawning external binaries when prefix unknown or bin unset
    let err_missing = run_cli(&engine, &["hearth", "open", "no-such-id"]).unwrap_err();
    assert!(err_missing.contains("No session matching prefix 'no-such-id'"));

    let err_agy = run_cli(&engine, &["hearth", "open", "conv-1111"]).unwrap_err();
    assert!(err_agy.contains("agy binary not found"));

    let err_claude = run_cli(&engine, &["hearth", "open", "cl-9999"]).unwrap_err();
    assert!(err_claude.contains("claude binary not found"));
}

/// Has the check look for programs that are not there, so that this PC's own assistants are not asked anything.
fn no_real_assistants(engine: &HearthEngine) {
    let nowhere = |name: &str| engine.paths.raw.hearth_state_dir.join("nowhere").join(name).display().to_string();
    let mut cfg = HearthConfig::default();
    cfg.google.binary_path = nowhere("agy.exe");
    cfg.anthropic.binary_path = nowhere("claude.exe");
    cfg.save(&engine.paths.raw).unwrap();
}

#[test]
fn doctor_finds_nothing_wrong_with_one_assistant() {
    let tmp = TempDir::new().unwrap();
    let mut engine = seed_dual_provider_fixture(&tmp);
    no_real_assistants(&engine);
    let stub = tmp.path().join("stub.exe");
    fs::write(&stub, b"stub").unwrap();

    engine.paths.claude_bin = Some(stub.clone());
    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains("[INFO] agy binary     : not found"), "{human}");
    assert!(human.contains("[INFO] claude sign-in : Claude Code does not say"), "{human}");
    assert!(human.contains("[INFO] google quota   : not checked"), "{human}");
    assert!(human.contains("Summary: all checks healthy"), "{human}");
    let v: serde_json::Value = serde_json::from_str(&run_cli(&engine, &["hearth", "doctor", "--json"]).unwrap()).unwrap();
    assert_eq!((&v["healthy"], &v["google_quota"]["checked"]), (&true.into(), &false.into()));
    assert!(v["binaries"]["claude"]["signed_in"].is_null() && v["update"].is_null());

    // Antigravity alone: now its quota counts, unless it is turned off in Hearth (while Claude is still available).
    (engine.paths.agy_bin, engine.paths.claude_bin) = (Some(stub.clone()), None);
    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains("[INFO] claude binary  : not found") && !human.contains("claude sign-in"), "{human}");
    assert!(human.contains("[WARN] google quota   : not cached") && human.contains("Summary: 1 warning(s)"), "{human}");
    engine.paths.claude_bin = Some(stub);
    let mut cfg = HearthConfig::load(&engine.paths.raw);
    cfg.google.enabled = false;
    cfg.save(&engine.paths.raw).unwrap();
    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains("Summary: all checks healthy"), "{human}");
}

#[test]
fn doctor_tells_of_a_newer_hearth_and_stays_healthy() {
    let tmp = TempDir::new().unwrap();
    let mut engine = seed_dual_provider_fixture(&tmp);
    no_real_assistants(&engine);
    let stub = tmp.path().join("claude.exe");
    fs::write(&stub, b"stub").unwrap();
    engine.paths.claude_bin = Some(stub);
    let file = engine.paths.raw.hearth_state_dir.join("update-check.json");
    // Days old: doctor reads it and does not look again.
    let known = r#"{"tried_at": "2026-01-01T00:00:00Z", "latest": "v999.0.1"}"#;
    fs::write(&file, known).unwrap();

    // Off by default: doctor hides cached update notices too.
    assert!(!run_cli(&engine, &["hearth", "doctor"]).unwrap().contains("is out"));

    let mut cfg = HearthConfig::load(&engine.paths.raw);
    cfg.check_updates = true;
    cfg.save(&engine.paths.raw).unwrap();

    let url = "https://github.com/xKolosus/hearth/releases/tag/v999.0.1";
    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains(&format!("[INFO] update         : Hearth 999.0.1 is out: {url}")), "{human}");
    assert!(human.contains("Summary: all checks healthy"), "{human}");
    let v: serde_json::Value = serde_json::from_str(&run_cli(&engine, &["hearth", "doctor", "--json"]).unwrap()).unwrap();
    assert_eq!((&v["healthy"], &v["update"]["url"]), (&true.into(), &url.into()));
    assert_eq!(fs::read_to_string(&file).unwrap(), known);

    fs::write(&file, known.replace("v999.0.1", "v0.0.1")).unwrap();
    assert!(!run_cli(&engine, &["hearth", "doctor"]).unwrap().contains("is out"));
}

#[test]
fn cli_doctor_human_and_json_against_tempdir_fixture() {
    let tmp = TempDir::new().unwrap();
    let mut engine = seed_dual_provider_fixture(&tmp);

    // Create fake agy/claude binaries inside TempDir
    let fake_agy = tmp.path().join("agy.exe");
    let fake_claude = tmp.path().join("claude.exe");
    fs::write(&fake_agy, b"stub").unwrap();
    fs::write(&fake_claude, b"stub").unwrap();
    engine.paths.agy_bin = Some(fake_agy);
    engine.paths.claude_bin = Some(fake_claude);
    no_real_assistants(&engine);

    // Seed fresh cached quota, active build lock, and overlapping claims directly in ledger
    engine
        .ledger()
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour Limit".into(),
            window: "5h".into(),
            remaining_fraction: 0.80,
            reset_time: Some(Utc::now() + Duration::minutes(40)),
            description: None,
        }])
        .unwrap();
    engine
        .acquire_lock("parrots", Provider::Anthropic, "cargo test")
        .unwrap();
    engine
        .ledger()
        .add_claim("parrots", "crates/world", Provider::Anthropic, None, "wind")
        .unwrap();
    engine
        .ledger()
        .add_claim(
            "parrots",
            "crates/world/trees.rs",
            Provider::Google,
            None,
            "trees",
        )
        .unwrap();

    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains("HEARTH DOCTOR (0 tokens)"));
    assert!(human.contains("[OK]   agy binary"));
    assert!(human.contains("[OK]   claude binary"));
    assert!(human.contains("1 discovered"));
    assert!(human.contains("HELD by ANTHROPIC on parrots"));
    assert!(human.contains("2 claim(s), 1 overlap warning(s)"));
    assert!(human.contains("OVERLAP parrots"));
    assert!(human.contains("1 cached bucket(s)"));
    assert!(human.contains("fresh"));
    assert!(human.contains("2 warning(s)"));

    let json_out = run_cli(&engine, &["hearth", "doctor", "--json"]).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json_out).expect("valid doctor json");
    assert_eq!(v["healthy"], false);
    assert_eq!(v["binaries"]["agy"]["available"], true);
    assert_eq!(v["binaries"]["claude"]["available"], true);
    assert_eq!(v["repos"]["discovered_count"], 1);
    assert_eq!(v["claims"]["count"], 2);
    assert_eq!(v["claims"]["overlaps"].as_array().unwrap().len(), 1);
    assert_eq!(v["google_quota"]["cached_buckets"], 1);
    assert_eq!(v["google_quota"]["fresh"], true);
    assert!(v["build_lock"].is_object());

    // Clear lock + claims -> doctor reports healthy!
    engine.release_lock().unwrap();
    engine.ledger().clear_repo_claims("parrots").unwrap();
    let healthy_json = run_cli(&engine, &["hearth", "doctor", "--json"]).unwrap();
    let hv: serde_json::Value = serde_json::from_str(&healthy_json).unwrap();
    assert_eq!(hv["healthy"], true);
    assert!(hv["warnings"].as_array().unwrap().is_empty());

    // One group of models with nothing left: said, with when it comes back.
    let window = |group: &str, window: &str, left| QuotaBucket {
        provider: Provider::Google,
        group: group.into(),
        id: window.into(),
        name: window.into(),
        window: window.into(),
        remaining_fraction: left,
        reset_time: Some(Utc::now() + Duration::minutes(130)),
        description: None,
    };
    let quota = [window("Claude and GPT models", "weekly", 0.0), window("Claude and GPT models", "5h", 1.0), window("Gemini Models", "weekly", 0.6)];
    engine.ledger().write_cached_quota(&quota).unwrap();
    let human = run_cli(&engine, &["hearth", "doctor"]).unwrap();
    assert!(human.contains("[WARN] google quota   : Claude and GPT models: week limit used up, resets in 2h"), "{human}");
    assert!(human.contains("1 warning(s)") && !human.contains("Gemini Models"), "{human}");
    let v: serde_json::Value = serde_json::from_str(&run_cli(&engine, &["hearth", "doctor", "--json"]).unwrap()).unwrap();
    assert_eq!((&v["healthy"], &v["google_quota"]["used_up"][0]["group"]), (&false.into(), &"Claude and GPT models".into()));
}

#[test]
fn cli_triage_human_and_json_covers_attention_overlaps_lock_and_clear() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_dual_provider_fixture(&tmp);

    // Seed overlapping claims + held build lock
    engine
        .acquire_lock("parrots", Provider::Anthropic, "cargo test -p world")
        .unwrap();
    engine
        .ledger()
        .add_claim("parrots", "crates/world", Provider::Anthropic, None, "wind")
        .unwrap();
    engine
        .ledger()
        .add_claim(
            "parrots",
            "crates/world/trees.rs",
            Provider::Google,
            None,
            "trees",
        )
        .unwrap();

    let human = run_cli(&engine, &["hearth", "triage"]).unwrap();
    assert!(human.contains("HEARTH TRIAGE"));
    // cl-9999-bbbb is ToolUse(Edit), so it works and needs nobody; conv-1111-aaaa is Idle.
    assert!(human.contains("0 attention session(s) · 1 working"), "{human}");
    assert!(human.contains("1 claim overlap(s)"));
    assert!(human.contains("lock HELD"));
    assert!(human.contains("BUILD LOCK HELD"));
    assert!(human.contains("CLAIM OVERLAPS (1)"));
    assert!(!human.contains("TOOL:Edit"), "{human}");
    assert!(!human.contains("conv-1111")); // idle session excluded

    let json_out = run_cli(&engine, &["hearth", "triage", "--json"]).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json_out).expect("valid triage json");
    assert_eq!(v["needs_attention"], true);
    assert_eq!((v["sessions"].as_array().unwrap().len(), v["working"].as_u64()), (0, Some(1)));
    assert_eq!(v["claim_overlaps"].as_array().unwrap().len(), 1);
    assert!(v["build_lock"].is_object());

    // Empty fixture reports all clear cleanly
    let empty_tmp = TempDir::new().unwrap();
    let empty_eng = test_engine(&empty_tmp);
    let clear_human = run_cli(&empty_eng, &["hearth", "triage"]).unwrap();
    assert!(clear_human.contains("All clear"));
    let clear_json = run_cli(&empty_eng, &["hearth", "triage", "--json"]).unwrap();
    let cv: serde_json::Value = serde_json::from_str(&clear_json).unwrap();
    assert_eq!(cv["needs_attention"], false);
    assert!(cv["sessions"].as_array().unwrap().is_empty());
    assert!(cv["claim_overlaps"].as_array().unwrap().is_empty());
    assert!(cv["build_lock"].is_null());
}

#[test]
fn cli_parses_doctor_and_triage_and_runs_demo_triage() {
    let doc = Cli::try_parse_from(["hearth", "doctor", "--json"]).unwrap();
    assert!(matches!(doc.command, Some(Cmd::Doctor { json: true })));

    let tri = Cli::try_parse_from(["hearth", "triage"]).unwrap();
    assert!(matches!(tri.command, Some(Cmd::Triage { json: false })));

    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);
    let demo_human = run_cli(&engine, &["hearth", "--demo", "triage"]).unwrap();
    assert!(demo_human.contains("HEARTH TRIAGE"));
    let demo_json = run_cli(&engine, &["hearth", "--demo", "triage", "--json"]).unwrap();
    let dv: serde_json::Value = serde_json::from_str(&demo_json).unwrap();
    // The demo's sessions work or rest: nobody has to look.
    assert!(dv["sessions"].as_array().unwrap().is_empty() && dv["working"].as_u64().unwrap() > 0, "{dv}");
}
