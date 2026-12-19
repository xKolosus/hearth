use chrono::{DateTime, Duration, Utc};
use hearth_core::agy::{extract_user_request, parse_agy_transcript};
use hearth_core::claude::parse_claude_jsonl;
use hearth_core::ledger::normalize_area;
use hearth_core::repo::{decode_claude_project_dir, normalize_path_key};
use hearth_core::{
    build_handoff_prompt, discover_repos, extract_png_paths, fmt_bytes, fmt_duration, fmt_relative,
    fmt_tokens, fmt_turn_secs, format_ago, format_duration, format_tokens, format_until,
    normalize_model_name, parse_agy_usage_json, resolve_repo_name, safe_prefix, scan_agy_sessions,
    scan_claude_sessions, truncate_clean, HearthEngine, HearthPaths, KnownRepo, Ledger, Provider,
    QuotaBucket, RepoGroup, SessionRecord, SessionStatus, TokenUsage, WorkspaceSnapshot,
    SUITE_NAME,
};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn escape_json_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\")
}

fn known_repo(name: &str, path: &str) -> KnownRepo {
    KnownRepo {
        name: name.to_string(),
        path: PathBuf::from(path),
        remote: None,
    }
}

fn make_session(provider: Provider, id: &str, repo: &str) -> SessionRecord {
    SessionRecord {
        id: id.to_string(),
        provider,
        model: match provider {
            Provider::Google => "Gemini 4 Neon".to_string(),
            Provider::Anthropic => "claude-opus-4-6".to_string(),
            Provider::OpenCode => "big-pickle".to_string(),
            Provider::OpenRouter => "anthropic/claude-sonnet-4".to_string(),
            Provider::Mistral => "mistral-large-latest".to_string(),
            Provider::Groq => "llama-3.3-70b-versatile".to_string(),
            Provider::GoogleApi => "gemini-2.5-flash".to_string(),
        },
        title: "Test session".to_string(),
        repo: repo.to_string(),
        cwd: None,
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".to_string(),
        last_message: String::new(),
        recent_messages: Vec::new(),
        started_at: None,
        updated_at: None,
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

// ============================================================================
// 1. model.rs coverage
// ============================================================================

#[test]
fn safe_prefix_respects_utf8_boundaries_across_multibyte_scripts() {
    // Regression test for mid-character byte-400 slicing panic:
    // mix 2-byte Spanish (`autónomos`), 3-byte arrows (`→`) and CJK (`日本語`), and 4-byte emoji (`🚀🔥`).
    let unit = "Factura para autónomos → revisión 日本語 🚀🔥 ";
    let long = unit.repeat(12);
    assert!(long.len() > 650);

    // Every possible byte offset (including 0, 1, 399, 400, 401, 600, and past end) must never panic
    for max_bytes in 0..=(long.len() + 4) {
        let prefix = safe_prefix(&long, max_bytes);
        assert!(prefix.len() <= max_bytes);
        assert!(long.starts_with(prefix));
        // If truncated, the next byte beyond prefix must be a valid char boundary of a multi-byte char
        // that didn't fit completely within max_bytes.
        if prefix.len() < long.len() && max_bytes < long.len() {
            let next_ch = long[prefix.len()..].chars().next().unwrap();
            assert!(prefix.len() + next_ch.len_utf8() > max_bytes);
        }
    }

    // Targeted checks at exact mid-character splits
    assert_eq!(safe_prefix("→", 0), "");
    assert_eq!(safe_prefix("→", 1), "");
    assert_eq!(safe_prefix("→", 2), "");
    assert_eq!(safe_prefix("→", 3), "→");
    assert_eq!(safe_prefix("a🚀b", 2), "a");
    assert_eq!(safe_prefix("a🚀b", 4), "a");
    assert_eq!(safe_prefix("a🚀b", 5), "a🚀");
    assert_eq!(safe_prefix("autónomos", 4), "aut");
    assert_eq!(safe_prefix("autónomos", 5), "autó");
    assert_eq!(safe_prefix("日本語", 4), "日");
    assert_eq!(safe_prefix("", 10), "");
}

#[test]
fn truncate_clean_collapses_whitespace_and_adds_ellipsis() {
    assert_eq!(truncate_clean("   hello\n\t  world  \r\n ", 50), "hello world");
    assert_eq!(truncate_clean("abcde", 5), "abcde");
    assert_eq!(truncate_clean("abcdef", 5), "abcde…");
    // Multi-byte characters are counted by char, not byte
    assert_eq!(truncate_clean("autónomos → 日本語", 11), "autónomos →…");
    assert_eq!(truncate_clean("   \n\t  ", 10), "");
    assert_eq!(truncate_clean("hello", 0), "…");
    assert_eq!(truncate_clean("", 0), "");
}

#[test]
fn format_tokens_and_format_duration_cover_all_ranges() {
    // format_tokens
    assert_eq!(format_tokens(0), "0");
    assert_eq!(format_tokens(999), "999");
    assert_eq!(format_tokens(1_000), "1.0k");
    assert_eq!(format_tokens(1_500), "1.5k");
    assert_eq!(format_tokens(12_340), "12.3k");
    assert_eq!(format_tokens(1_000_000), "1.0M");
    assert_eq!(format_tokens(2_500_000), "2.5M");

    // format_duration
    assert_eq!(format_duration(-12.5), "0s");
    assert_eq!(format_duration(-0.001), "0s");
    assert_eq!(format_duration(0.0), "0s");
    assert_eq!(format_duration(4.2), "4.2s");
    assert_eq!(format_duration(9.9), "9.9s");
    assert_eq!(format_duration(10.0), "10s");
    assert_eq!(format_duration(45.0), "45s");
    assert_eq!(format_duration(60.0), "1m 00s");
    assert_eq!(format_duration(125.0), "2m 05s");
    assert_eq!(format_duration(3600.0), "1h 00m");
    assert_eq!(format_duration(7320.0), "2h 02m");
}

#[test]
fn format_ago_and_format_until_cover_all_windows() {
    let now: DateTime<Utc> = "2026-12-11T12:00:00Z".parse().unwrap();

    // format_ago
    assert_eq!(format_ago(None, now), "-");
    assert_eq!(format_ago(Some(now + Duration::seconds(30)), now), "0s ago");
    assert_eq!(format_ago(Some(now), now), "0s ago");
    assert_eq!(format_ago(Some(now - Duration::seconds(42)), now), "42s ago");
    assert_eq!(format_ago(Some(now - Duration::minutes(15)), now), "15m ago");
    assert_eq!(format_ago(Some(now - Duration::hours(5)), now), "5h ago");
    assert_eq!(format_ago(Some(now - Duration::days(3)), now), "3d ago");

    // format_until
    assert_eq!(format_until(None, now), "-");
    assert_eq!(format_until(Some(now - Duration::seconds(10)), now), "now");
    assert_eq!(format_until(Some(now), now), "now");
    assert_eq!(format_until(Some(now + Duration::seconds(45)), now), "0m");
    assert_eq!(format_until(Some(now + Duration::minutes(27)), now), "27m");
    assert_eq!(
        format_until(Some(now + Duration::hours(4) + Duration::minutes(12)), now),
        "4h 12m"
    );
    assert_eq!(
        format_until(Some(now + Duration::days(2) + Duration::hours(7)), now),
        "2d 7h"
    );
}

#[test]
fn normalize_model_name_handles_all_families_and_passthrough() {
    assert_eq!(normalize_model_name(""), "unknown");
    assert_eq!(normalize_model_name("   \t\n "), "unknown");
    assert_eq!(normalize_model_name("nano-banana-pro"), "Nano Banana");
    assert_eq!(normalize_model_name("Image-Generator-v2"), "Nano Banana");
    assert_eq!(normalize_model_name("gemini-4-neon-high"), "Gemini 4 Neon (High)");
    assert_eq!(
        normalize_model_name("models/GEMINI-4-NEON-HIGH-exp"),
        "Gemini 4 Neon (High)"
    );
    assert_eq!(normalize_model_name("gemini-4-neon"), "Gemini 4 Neon");
    assert_eq!(normalize_model_name("gemini-4-carbon-001"), "Gemini 4 Carbon");
    assert_eq!(normalize_model_name("gemini-4-hydrogen"), "Gemini 4 Hydrogen");
    assert_eq!(normalize_model_name("gemini-4-argon"), "Gemini 4 Argon");
    assert_eq!(normalize_model_name("claude-opus-4-6"), "Claude Opus 4.6");
    assert_eq!(normalize_model_name("claude-opus-5-5"), "Claude Opus 5.5");
    assert_eq!(normalize_model_name("  claude-sonnet-4-5  "), "Claude Sonnet 4.5");
    assert_eq!(normalize_model_name("custom-local-model"), "custom-local-model");
}

#[test]
fn extract_png_paths_handles_extensions_escapes_delimiters_dedup_and_non_images() {
    let text = concat!(
        "Saved \"D:\\\\code\\\\parrots\\\\a.png\", ",
        "reviewed 'D:/code/parrots/b.jpg' and (`C:\\renders\\c.jpeg`), ",
        "plus <E:\\shots\\d.WEBP>; ",
        "duplicate `D:\\code\\parrots\\a.png`; ",
        "ignored D:\\code\\lore\\README.md, C:\\tmp\\data.json, D:\\code\\parrots\\mesh.glb; ",
        "relative/file.png"
    );

    let paths = extract_png_paths(text);
    assert_eq!(
        paths,
        vec![
            PathBuf::from(r"D:\code\parrots\a.png"),
            PathBuf::from("D:/code/parrots/b.jpg"),
            PathBuf::from(r"C:\renders\c.jpeg"),
            PathBuf::from(r"E:\shots\d.WEBP"),
        ]
    );

    // Non-image-only text and relative paths without drive letters yield empty Vec
    assert!(extract_png_paths("Check D:\\code\\lore\\src\\main.rs, C:\\notes\\todo.txt, and relative/file.png").is_empty());
}

#[test]
fn provider_metadata_token_usage_and_snapshot_helpers() {
    assert_eq!(Provider::Google.label(), "Google (Antigravity)");
    assert_eq!(Provider::Google.display_name(), "Google (Antigravity)");
    assert_eq!(Provider::Google.short(), "GOOGLE");
    assert_eq!(Provider::Google.short_tag(), "AGY");
    assert_eq!(Provider::Google.cli_name(), "agy");
    assert_eq!(Provider::Google.cli_label(), "Google (agy)");
    assert_eq!(Provider::Google.other(), Provider::Anthropic);
    assert_eq!(format!("{}", Provider::Google), "GOOGLE");

    assert_eq!(Provider::Anthropic.label(), "Anthropic (Claude)");
    assert_eq!(Provider::Anthropic.display_name(), "Anthropic (Claude)");
    assert_eq!(Provider::Anthropic.short(), "ANTHROPIC");
    assert_eq!(Provider::Anthropic.short_tag(), "CLAUDE");
    assert_eq!(Provider::Anthropic.cli_name(), "claude");
    assert_eq!(Provider::Anthropic.cli_label(), "Anthropic (Claude)");
    assert_eq!(Provider::Anthropic.other(), Provider::Google);
    assert_eq!(format!("{}", Provider::Anthropic), "ANTHROPIC");

    // TokenUsage effective_total & saturating add
    let mut t = TokenUsage {
        input: u64::MAX - 5,
        output: 10,
        thinking: 20,
        cache_read: 30,
        cache_creation: 40,
    };
    let mut small = TokenUsage {
        input: 100,
        output: 200,
        thinking: 50,
        cache_read: 300,
        cache_creation: 25,
    };
    assert_eq!(small.total(), 675);
    assert_eq!(small.effective_total(), 675);
    t.add(TokenUsage {
        input: 100,
        ..TokenUsage::default()
    });
    assert_eq!(t.input, u64::MAX);
    small.add(small);
    assert_eq!(small.total(), 1350);

    // SessionRecord::short_id, RepoGroup & WorkspaceSnapshot helpers
    let s_long = make_session(Provider::Google, "abcdef123456", "lore");
    let s_short = make_session(Provider::Anthropic, "abc", "lore");
    assert_eq!(s_long.short_id(), "abcdef12");
    assert_eq!(s_short.short_id(), "abc");

    let rg = RepoGroup {
        name: "lore".into(),
        path: None,
        google_sessions: vec![s_long.clone()],
        anthropic_sessions: vec![s_short.clone()],
        other_sessions: Vec::new(),
        claims: Vec::new(),
        google_tokens: TokenUsage { input: 100, ..TokenUsage::default() },
        anthropic_tokens: TokenUsage { output: 250, ..TokenUsage::default() },
        other_tokens: TokenUsage::default(),
        active_google: 0,
        active_anthropic: 0,
        active_other: 0,
    };
    assert_eq!(rg.total_sessions(), 2);
    assert_eq!(rg.total_tokens(), 350);

    let ws = WorkspaceSnapshot {
        generated_at: Utc::now(),
        repos: vec![rg],
        all_sessions: vec![s_long, s_short],
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    };
    assert_eq!(ws.find_session("abcdef12").unwrap().id, "abcdef123456");
    assert_eq!(ws.find_session("abc").unwrap().id, "abcdef123456");
    assert!(ws.find_session("zzz").is_none());
}

// ============================================================================
// 2. repo.rs coverage
// ============================================================================

#[test]
fn decode_claude_project_dir_valid_and_invalid_inputs() {
    assert_eq!(
        decode_claude_project_dir("D--code-lore"),
        Some(PathBuf::from(r"D:\code\lore"))
    );
    assert_eq!(
        decode_claude_project_dir("C--Users-dev-my-app"),
        Some(PathBuf::from(r"C:\Users\dev\my\app"))
    );
    assert_eq!(
        decode_claude_project_dir("d--"),
        Some(PathBuf::from(r"d:\"))
    );

    // Invalid / short strings return None
    assert_eq!(decode_claude_project_dir(""), None);
    assert_eq!(decode_claude_project_dir("D"), None);
    assert_eq!(decode_claude_project_dir("D-"), None);
    assert_eq!(decode_claude_project_dir("D-code-lore"), None);
    assert_eq!(decode_claude_project_dir("1--code-lore"), None);
    assert_eq!(decode_claude_project_dir("--code-lore"), None);
    assert_eq!(decode_claude_project_dir("DD--code"), None);
}

#[test]
fn resolve_repo_name_longest_prefix_worktrees_and_normalize_path_key() {
    assert_eq!(
        normalize_path_key(Path::new(r"D:\Code\Hyperpane-Engine\\\")),
        "d:/code/hyperpane-engine"
    );

    let known = vec![
        known_repo("hyperpane", r"D:\code\hyperpane"),
        known_repo("hyperpane-engine", r"D:\code\hyperpane-engine"),
        known_repo("parrots", r"D:\code\parrots"),
    ];

    // Longest prefix wins over shorter `hyperpane`
    assert_eq!(
        resolve_repo_name(Some(Path::new(r"D:\code\hyperpane-engine")), None, &known),
        "hyperpane-engine"
    );
    assert_eq!(
        resolve_repo_name(
            Some(Path::new(r"D:\code\hyperpane-engine\crates\hp-3d")),
            None,
            &known
        ),
        "hyperpane-engine"
    );
    // Worktree under code root
    assert_eq!(
        resolve_repo_name(Some(Path::new(r"D:\code\hyperpane-engine-sky")), None, &known),
        "hyperpane-engine"
    );
    // Worktree outside code root resolves via `<repo>-` leaf prefix (longest match)
    assert_eq!(
        resolve_repo_name(Some(Path::new(r"C:\worktrees\hyperpane-engine-sky")), None, &known),
        "hyperpane-engine"
    );
    // Unknown cwd falls back to its directory leaf name
    assert_eq!(
        resolve_repo_name(Some(Path::new(r"C:\scratch\sandbox")), None, &known),
        "sandbox"
    );
}

#[test]
fn resolve_repo_name_hint_paths_parrots_assets_and_unassigned_fallback() {
    let known = vec![
        known_repo("lore", r"D:\code\lore"),
        known_repo("parrots", r"D:\code\parrots"),
        known_repo("api", r"D:\code\api"), // < 4 chars: should not match bare substring
    ];

    // Explicit path hints
    assert_eq!(
        resolve_repo_name(None, Some(r"Edit D:\code\lore\server\pom.xml"), &known),
        "lore"
    );
    assert_eq!(
        resolve_repo_name(None, Some("Check tools/lore and build"), &known),
        "lore"
    );
    assert_eq!(
        resolve_repo_name(None, Some("Inspect /api/routes.rs"), &known),
        "api"
    );
    // Short (<4 char) repo name is NOT matched as a bare word to avoid false positives
    assert_eq!(
        resolve_repo_name(None, Some("Explain REST api conventions"), &known),
        "(unassigned)"
    );

    // Parrots asset hints resolve to `parrots` when `parrots` is a known repo
    for hint in [
        "Seamless panot pavement texture",
        "Street corner in Moncada",
        "k3_alley evening lookdev",
        "Chelva valley fog",
        "p1_tree bark normals",
        "p2_street curb detail",
        "v1_parked sedan scale",
        "k5_evening sky light",
        "u1_title screen layout",
        "c2-cloth banner sway",
    ] {
        assert_eq!(
            resolve_repo_name(None, Some(hint), &known),
            "parrots",
            "expected parrots for hint: {hint}"
        );
    }

    // Without `parrots` in `known`, parrots hints fall back to `(unassigned)`
    let known_no_parrots = vec![known_repo("lore", r"D:\code\lore")];
    assert_eq!(
        resolve_repo_name(None, Some("Render panot in Moncada for k3_alley"), &known_no_parrots),
        "(unassigned)"
    );

    // Completely unrelated / missing inputs
    assert_eq!(resolve_repo_name(None, None, &known), "(unassigned)");
    assert_eq!(
        resolve_repo_name(None, Some("Just chatting about coffee"), &known),
        "(unassigned)"
    );
}

#[test]
fn discover_repos_handles_missing_roots_and_missing_origin_remote() {
    let tmp = TempDir::new().unwrap();
    let nonexistent = tmp.path().join("does-not-exist");
    assert!(discover_repos(&[nonexistent.clone()]).is_empty());

    let code = tmp.path().join("code");
    let no_cfg = code.join("alpha");
    fs::create_dir_all(no_cfg.join(".git")).unwrap();

    let other_remote = code.join("beta");
    fs::create_dir_all(other_remote.join(".git")).unwrap();
    fs::write(
        other_remote.join(".git").join("config"),
        "[remote \"upstream\"]\n\turl = https://example.com/upstream.git\n",
    )
    .unwrap();

    let repos = discover_repos(&[nonexistent, code]);
    assert_eq!(repos.len(), 2);
    assert_eq!(repos[0].name, "alpha");
    assert_eq!(repos[0].remote, None);
    assert_eq!(repos[1].name, "beta");
    assert_eq!(repos[1].remote, None);
}

// ============================================================================
// 3. agy.rs & claude.rs coverage
// ============================================================================

#[test]
fn agy_large_transcript_head_tail_fast_path_excludes_middle_gap_duration() {
    let tmp = TempDir::new().unwrap();
    let conv_dir = tmp.path().join("agy-huge");
    let logs_dir = conv_dir.join(".system_generated").join("logs");
    fs::create_dir_all(&logs_dir).unwrap();
    let transcript = logs_dir.join("transcript.jsonl");

    let t0: DateTime<Utc> = "2026-12-11T10:00:00Z".parse().unwrap();
    // 45-minute gap (2700s <= 3600s cap): ONLY `__HEARTH_GAP__` resetting `turn_start`
    // prevents a bogus 2700s turn duration!
    let t_after_gap = t0 + Duration::minutes(45);
    let t_final_u = t0 + Duration::minutes(46);
    let t_final_a = t_final_u + Duration::milliseconds(8_500);
    let now = t_final_a + Duration::minutes(5);

    {
        let mut f = fs::File::create(&transcript).unwrap();
        // Head (within first 32 KB): opens a turn that is NEVER closed inside the head
        writeln!(
            f,
            r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{}","content":"<USER_REQUEST>Audit huge parrots transcript</USER_REQUEST>"}}"#,
            t0.to_rfc3339()
        )
        .unwrap();

        // > 2.2 MB of filler lines so `file_len > 2 * 1024 * 1024` triggers head+tail fast path
        let pad = "x".repeat(1024);
        let mid_ts = (t0 + Duration::minutes(20)).to_rfc3339();
        for i in 1..2200 {
            writeln!(
                f,
                r#"{{"step_index":{i},"type":"GENERIC","status":"DONE","created_at":"{mid_ts}","content":"{pad}"}}"#
            )
            .unwrap();
        }

        // Tail (inside last 512 KB):
        // 1) An orphan PLANNER_RESPONSE at +45m — must NOT pair with head's USER_INPUT at t0
        writeln!(
            f,
            r#"{{"step_index":3000,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{}","model":"gemini-4-neon","content":"Finished earlier work."}}"#,
            t_after_gap.to_rfc3339()
        )
        .unwrap();
        // 2) One clean 8.5s turn at the very end
        writeln!(
            f,
            r#"{{"step_index":3001,"type":"USER_INPUT","status":"DONE","created_at":"{}","content":"<USER_REQUEST>Final check</USER_REQUEST>"}}"#,
            t_final_u.to_rfc3339()
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"step_index":3002,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{}","model":"gemini-4-neon","input_tokens":500,"output_tokens":100,"content":"All clean."}}"#,
            t_final_a.to_rfc3339()
        )
        .unwrap();
    }

    assert!(fs::metadata(&transcript).unwrap().len() > 2 * 1024 * 1024);

    let known = vec![known_repo("parrots", r"D:\code\parrots")];
    let rec = parse_agy_transcript("agy-huge", &conv_dir, &transcript, &known, now)
        .expect("large agy transcript should parse");

    assert_eq!(rec.title, "Audit huge parrots transcript");
    assert_eq!(rec.repo, "parrots");
    assert_eq!(rec.started_at, Some(t0));
    assert_eq!(rec.updated_at, Some(t_final_a));
    assert!(
        (rec.last_turn_secs.unwrap() - 8.5).abs() < 1e-3,
        "expected ~8.5s last turn, got {:?}",
        rec.last_turn_secs
    );
    assert!(
        (rec.active_secs - 8.5).abs() < 1e-3,
        "gap duration leaked into active_secs: {}",
        rec.active_secs
    );
}

#[test]
fn claude_large_transcript_head_tail_fast_path_excludes_middle_gap_duration() {
    let tmp = TempDir::new().unwrap();
    let transcript = tmp.path().join("cl-huge.jsonl");

    let t0: DateTime<Utc> = "2026-12-11T10:00:00Z".parse().unwrap();
    let t_after_gap = t0 + Duration::minutes(45);
    let t_final_u = t0 + Duration::minutes(46);
    let t_final_a = t_final_u + Duration::milliseconds(6_250);
    let now = t_final_a + Duration::minutes(5);

    {
        let mut f = fs::File::create(&transcript).unwrap();
        // Head: opens a turn that is NOT closed before the gap
        writeln!(
            f,
            r#"{{"type":"user","sessionId":"cl-huge","cwd":"D:\\code\\lore","timestamp":"{}","message":{{"role":"user","content":"Inspect huge claude log"}}}}"#,
            t0.to_rfc3339()
        )
        .unwrap();

        // > 2.2 MB filler
        let pad = "y".repeat(1024);
        let mid_ts = (t0 + Duration::minutes(20)).to_rfc3339();
        for _ in 0..2200 {
            writeln!(
                f,
                r#"{{"type":"progress","timestamp":"{mid_ts}","data":"{pad}"}}"#
            )
            .unwrap();
        }

        // Tail: orphan end_turn at +45m (must NOT produce 2700s duration across the gap)
        writeln!(
            f,
            r#"{{"type":"assistant","sessionId":"cl-huge","timestamp":"{}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"end_turn","content":[{{"type":"text","text":"Middle turn done."}}]}}}}"#,
            t_after_gap.to_rfc3339()
        )
        .unwrap();
        // Clean 6.25s turn at the end
        writeln!(
            f,
            r#"{{"type":"user","sessionId":"cl-huge","timestamp":"{}","message":{{"role":"user","content":"Quick follow-up"}}}}"#,
            t_final_u.to_rfc3339()
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"type":"assistant","sessionId":"cl-huge","timestamp":"{}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"end_turn","content":[{{"type":"text","text":"Done."}}],"usage":{{"input_tokens":300,"output_tokens":50}}}}}}"#,
            t_final_a.to_rfc3339()
        )
        .unwrap();
    }

    assert!(fs::metadata(&transcript).unwrap().len() > 2 * 1024 * 1024);

    let known = vec![known_repo("lore", r"D:\code\lore")];
    let rec = parse_claude_jsonl("cl-huge", &transcript, None, &known, now)
        .expect("large claude transcript should parse");

    assert_eq!(rec.title, "Inspect huge claude log");
    assert_eq!(rec.repo, "lore");
    assert_eq!(rec.started_at, Some(t0));
    assert_eq!(rec.updated_at, Some(t_final_a));
    assert!(
        (rec.last_turn_secs.unwrap() - 6.25).abs() < 1e-3,
        "expected ~6.25s last turn, got {:?}",
        rec.last_turn_secs
    );
    assert!(
        (rec.active_secs - 6.25).abs() < 1e-3,
        "gap duration leaked into active_secs: {}",
        rec.active_secs
    );
}

#[test]
fn claude_strips_system_reminder_tags_and_handles_content_variants() {
    let tmp = TempDir::new().unwrap();
    let now: DateTime<Utc> = "2026-12-11T12:00:00Z".parse().unwrap();
    let t0 = (now - Duration::minutes(5)).to_rfc3339();
    let t1 = (now - Duration::minutes(4)).to_rfc3339();
    let t2 = (now - Duration::minutes(3)).to_rfc3339();

    // Multiple leading <system-reminder> blocks + multi-byte UTF-8 > 400 bytes
    let long_utf8 = "Revisión de autónomos → módulos 日本語 🚀 ".repeat(15);
    let p1 = tmp.path().join("cl-sys.jsonl");
    let lines = format!(
        "{{\"type\":\"user\",\"sessionId\":\"cl-sys\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"<system-reminder>Internal rules 1</system-reminder>\\n<system-reminder>Internal rules 2</system-reminder>\\nFix UTF-8 slicing for autónomos → tests\"}}]}}}}\n\
         {{\"type\":\"assistant\",\"sessionId\":\"cl-sys\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"stop_reason\":\"end_turn\",\"content\":\"Plain string assistant reply\"}}}}\n\
         {{\"type\":\"user\",\"sessionId\":\"cl-sys\",\"timestamp\":\"{t2}\",\"message\":{{\"role\":\"user\",\"content\":\"{long_utf8}\"}}}}\n"
    );
    fs::write(&p1, lines).unwrap();

    let rec = parse_claude_jsonl("fallback", &p1, None, &[], now).unwrap();
    assert_eq!(rec.title, "Fix UTF-8 slicing for autónomos → tests");
    assert_eq!(rec.model, "Claude"); // default when no model field was present
    assert!(rec.last_message.starts_with("Revisión de autónomos →"));

    // Unclosed <system-reminder> tag strips the opening tag and preserves the user text
    let p2 = tmp.path().join("cl-unclosed.jsonl");
    fs::write(
        &p2,
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"cl-unclosed\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"<system-reminder>Unclosed reminder body\"}}}}\n"
        ),
    )
    .unwrap();
    let rec2 = parse_claude_jsonl("cl-unclosed", &p2, None, &[], now).unwrap();
    assert_eq!(rec2.title, "Unclosed reminder body");
}

#[test]
fn agy_extract_user_request_handles_complete_unclosed_and_plain_text() {
    assert_eq!(
        extract_user_request("ignored prefix <USER_REQUEST>\n  Fix shader bug  \n</USER_REQUEST> trailing"),
        "Fix shader bug"
    );
    assert_eq!(
        extract_user_request("<USER_REQUEST>\n  Partial prompt without closing tag"),
        "Partial prompt without closing tag"
    );
    assert_eq!(extract_user_request("  Plain request text  "), "Plain request text");
    assert_eq!(extract_user_request("   \n\t  "), "");
}

#[test]
fn parse_agy_usage_json_covers_errors_empty_and_multi_group_payloads() {
    // Invalid JSON -> Err
    let err = parse_agy_usage_json("{not valid json").unwrap_err();
    assert!(err.contains("invalid usage json"));
    assert!(parse_agy_usage_json("").is_err());

    // Valid JSON without groups pointer -> empty Ok
    assert!(parse_agy_usage_json("{}").unwrap().is_empty());
    assert!(
        parse_agy_usage_json(r#"{"status":"SUCCESS","command":{"data":{"groups":[]}}}"#)
            .unwrap()
            .is_empty()
    );

    // Multi-group payload with missing optional fields and a bucketless group
    let multi = r#"{
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    { "name": "Empty Group Without Buckets" },
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-5h",
                                "name": "5h Limit",
                                "window": "5h",
                                "remaining_fraction": 0.75,
                                "reset_time": "2026-12-11T21:00:00Z",
                                "description": "Rolling 5h window"
                            }
                        ]
                    },
                    {
                        "buckets": [
                            {
                                "id": "3p-weekly",
                                "name": "3P Weekly",
                                "window": "weekly",
                                "remaining_fraction": 1.0
                            }
                        ]
                    }
                ]
            }
        }
    }"#;

    let buckets = parse_agy_usage_json(multi).unwrap();
    assert_eq!(buckets.len(), 2);

    assert_eq!(buckets[0].provider, Provider::Google);
    assert_eq!(buckets[0].group, "Gemini Models");
    assert_eq!(buckets[0].id, "gemini-5h");
    assert_eq!(buckets[0].window, "5h");
    assert!((buckets[0].remaining_fraction - 0.75).abs() < 1e-6);
    assert!(buckets[0].reset_time.is_some());
    assert_eq!(buckets[0].description.as_deref(), Some("Rolling 5h window"));

    assert_eq!(buckets[1].group, "Unknown");
    assert_eq!(buckets[1].id, "3p-weekly");
    assert!(buckets[1].reset_time.is_none());
    assert!(buckets[1].description.is_none());
}

#[test]
fn scanners_return_empty_on_missing_empty_or_non_session_directories() {
    let tmp = TempDir::new().unwrap();
    let now = Utc::now();

    // Nonexistent dirs
    assert!(scan_agy_sessions(&tmp.path().join("no-agy"), &[], now).is_empty());
    assert!(scan_claude_sessions(&tmp.path().join("no-claude"), &[], now).is_empty());

    // Empty dirs and dirs with ignored files/hidden folders
    let agy_dir = tmp.path().join("agy");
    fs::create_dir_all(agy_dir.join(".hidden")).unwrap();
    fs::create_dir_all(agy_dir.join("conv-without-transcript")).unwrap();
    fs::write(agy_dir.join("stray.txt"), "ignore me").unwrap();
    assert!(scan_agy_sessions(&agy_dir, &[], now).is_empty());

    let claude_dir = tmp.path().join("claude");
    let proj = claude_dir.join("D--code-lore");
    fs::create_dir_all(&proj).unwrap();
    fs::write(proj.join("notes.txt"), "not jsonl").unwrap();
    // Summary-only JSONL with zero user/assistant messages yields None
    fs::write(
        proj.join("summary-only.jsonl"),
        "{\"type\":\"summary\",\"summary\":\"No actual messages\"}\n",
    )
    .unwrap();
    assert!(scan_claude_sessions(&claude_dir, &[], now).is_empty());
}

#[test]
fn agy_and_claude_skip_malformed_jsonl_lines_and_handle_multibyte_content() {
    let tmp = TempDir::new().unwrap();
    let now: DateTime<Utc> = "2026-12-11T15:00:00Z".parse().unwrap();
    let t0 = (now - Duration::seconds(40)).to_rfc3339();
    let t1 = (now - Duration::seconds(30)).to_rfc3339();
    let utf8_blob = "autónomos → 日本語 🚀 ".repeat(40); // > 800 bytes

    // AGY with blank lines, broken JSON, and >600B multi-byte UTF-8
    let agy_conv = tmp.path().join("agy-malformed");
    let agy_logs = agy_conv.join(".system_generated").join("logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let agy_file = agy_logs.join("transcript.jsonl");
    let agy_data = format!(
        "\n\
         {{broken json line\n\
         {{\"step_index\":0,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>{utf8_blob}</USER_REQUEST>\"}}\n\
         truncated: [1, 2,\n\
         {{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-carbon\",\"input_tokens\":250,\"output_tokens\":75,\"content\":\"Parsed ok → {utf8_blob}\"}}\n"
    );
    fs::write(&agy_file, agy_data).unwrap();

    let agy_rec = parse_agy_transcript("agy-malformed", &agy_conv, &agy_file, &[], now).unwrap();
    assert_eq!(agy_rec.model, "Gemini 4 Carbon");
    assert_eq!(agy_rec.tokens.input, 250);
    assert_eq!(agy_rec.tokens.output, 75);
    assert!(agy_rec.title.starts_with("autónomos → 日本語"));
    assert_eq!(agy_rec.turn_count, 1);

    // Claude with blank lines, broken JSON, and >400B multi-byte UTF-8
    let cl_file = tmp.path().join("cl-malformed.jsonl");
    let cl_data = format!(
        "\n\
         not-json-at-all\n\
         {{\"type\":\"user\",\"sessionId\":\"cl-malf\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"{utf8_blob}\"}}}}\n\
         {{\"incomplete\":\n\
         {{\"type\":\"assistant\",\"sessionId\":\"cl-malf\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"end_turn\",\"content\":[{{\"type\":\"text\",\"text\":\"Done → {utf8_blob}\"}}],\"usage\":{{\"input_tokens\":400,\"output_tokens\":90}}}}}}\n"
    );
    fs::write(&cl_file, cl_data).unwrap();

    let cl_rec = parse_claude_jsonl("fallback", &cl_file, None, &[], now).unwrap();
    assert_eq!(cl_rec.id, "cl-malf");
    assert_eq!(cl_rec.model, "Claude Opus 4.6");
    assert_eq!(cl_rec.tokens.input, 400);
    assert_eq!(cl_rec.tokens.output, 90);
    assert!(cl_rec.title.starts_with("autónomos → 日本語"));
    assert_eq!(cl_rec.turn_count, 1);
}

#[test]
fn agy_running_pending_failed_statuses_model_fallbacks_and_recent_cap() {
    let tmp = TempDir::new().unwrap();
    let now: DateTime<Utc> = "2026-12-11T16:00:00Z".parse().unwrap();
    let stale = (now - Duration::minutes(10)).to_rfc3339();
    let fresh = (now - Duration::seconds(5)).to_rfc3339();

    let mk = |name: &str, body: &str| {
        let dir = tmp.path().join(name);
        let logs = dir.join(".system_generated").join("logs");
        fs::create_dir_all(&logs).unwrap();
        let file = logs.join("transcript.jsonl");
        fs::write(&file, body).unwrap();
        (dir, file)
    };

    // RUNNING with tool_calls -> ToolUse even if stale timestamp
    let (d1, f1) = mk(
        "running-tool",
        &format!(
            "{{\"type\":\"PLANNER_RESPONSE\",\"status\":\"RUNNING\",\"created_at\":\"{stale}\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"a.rs\"}}}}]}}\n"
        ),
    );
    let r1 = parse_agy_transcript("running-tool", &d1, &f1, &[], now).unwrap();
    assert_eq!(r1.status, SessionStatus::ToolUse("read_file".into()));
    assert_eq!(r1.model, "Antigravity");
    assert_eq!(r1.title, "(untitled)");

    // IN_PROGRESS without tool -> Answering
    let (d2, f2) = mk(
        "in-progress",
        &format!("{{\"type\":\"PLANNER_RESPONSE\",\"status\":\"IN_PROGRESS\",\"created_at\":\"{stale}\"}}\n"),
    );
    assert_eq!(
        parse_agy_transcript("in-progress", &d2, &f2, &[], now)
            .unwrap()
            .status,
        SessionStatus::Answering
    );

    // FAILED -> Error
    let (d3, f3) = mk(
        "failed",
        &format!("{{\"type\":\"PLANNER_RESPONSE\",\"status\":\"FAILED\",\"created_at\":\"{stale}\"}}\n"),
    );
    assert!(matches!(
        parse_agy_transcript("failed", &d3, &f3, &[], now)
            .unwrap()
            .status,
        SessionStatus::Error(_)
    ));

    // Fresh GENERIC -> Answering + Nano Banana fallback model when image-generator invoked with no model field
    let (d4, f4) = mk(
        "nano-only",
        &format!(
            "{{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{stale}\",\"tool_calls\":[{{\"name\":\"invoke_subagent\",\"args\":{{\"TypeName\":\"image-generator\"}}}}]}}\n\
             {{\"type\":\"GENERIC\",\"status\":\"DONE\",\"created_at\":\"{fresh}\",\"content\":\"subagent result\"}}\n"
        ),
    );
    let r4 = parse_agy_transcript("nano-only", &d4, &f4, &[], now).unwrap();
    assert_eq!(r4.status, SessionStatus::Answering);
    assert_eq!(r4.model, "Nano Banana");

    // Recent messages ring buffer caps at 14
    let mut many = String::new();
    for i in 0..20 {
        many.push_str(&format!(
            "{{\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{stale}\",\"content\":\"<USER_REQUEST>msg {i}</USER_REQUEST>\"}}\n"
        ));
    }
    let (d5, f5) = mk("many-msgs", &many);
    let r5 = parse_agy_transcript("many-msgs", &d5, &f5, &[], now).unwrap();
    assert_eq!(r5.recent_messages.len(), 14);
    assert_eq!(r5.recent_messages.first().unwrap().text, "msg 6");
    assert_eq!(r5.recent_messages.last().unwrap().text, "msg 19");
}

// ============================================================================
// 4. engine.rs coverage
// ============================================================================

#[test]
fn engine_snapshot_aggregates_providers_repos_claims_lock_quota_gallery_and_stats() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Repos
    let parrots = root.join("code").join("parrots");
    let lore = root.join("code").join("lore");
    fs::create_dir_all(parrots.join(".git")).unwrap();
    fs::create_dir_all(lore.join(".git")).unwrap();

    // Real PNG artifact on disk
    let png = parrots.join("panot_ref.png");
    let png_bytes = b"\x89PNG\r\n\x1a\n0123456789abcdef";
    fs::write(&png, png_bytes).unwrap();

    let now = Utc::now();
    let t0 = (now - Duration::seconds(20)).to_rfc3339();
    let t1 = (now - Duration::seconds(5)).to_rfc3339();

    // AGY session in parrots referencing PNG (completed 15s turn -> idle)
    let agy_logs = root
        .join("agy")
        .join("agy-11223344-full")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let png_esc = escape_json_path(&png);
    fs::write(
        agy_logs.join("transcript.jsonl"),
        format!(
            "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>Generate panot ref for parrots</USER_REQUEST>\"}}\n\
             {{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1000,\"output_tokens\":250,\"content\":\"Saved {png_esc}\"}}\n"
        ),
    )
    .unwrap();

    // Claude active session in parrots (fresh tool_use)
    let claude_proj = root.join("claude").join("D--code-parrots");
    fs::create_dir_all(&claude_proj).unwrap();
    let cwd_esc = escape_json_path(&parrots);
    fs::write(
        claude_proj.join("cl-99887766.jsonl"),
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"cl-99887766-full\",\"cwd\":\"{cwd_esc}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire shader\"}}}}\n\
             {{\"type\":\"assistant\",\"sessionId\":\"cl-99887766-full\",\"cwd\":\"{cwd_esc}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":3000,\"output_tokens\":400,\"cache_read_input_tokens\":5000}}}}}}\n"
        ),
    )
    .unwrap();

    let paths = HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("state"),
        code_roots: vec![root.join("code")],
    };
    let engine = HearthEngine::from_paths(paths);

    // Seed cached quota, a claim, and a build lock via engine / ledger
    engine
        .ledger()
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour".into(),
            window: "5h".into(),
            remaining_fraction: 0.82,
            reset_time: Some(now + Duration::hours(2)),
            description: None,
        }])
        .unwrap();
    engine
        .claim_area("parrots", "crates/world", Provider::Anthropic, None, None, "wind")
        .unwrap();
    engine
        .acquire_lock("parrots", Provider::Anthropic, "cargo test")
        .unwrap();

    let snap = engine.snapshot(false);

    // Sessions + Session::short_id + artifacts with real file size
    assert_eq!(snap.sessions.len(), 2);
    let agy_s = snap
        .sessions
        .iter()
        .find(|s| s.provider == Provider::Google)
        .unwrap();
    assert_eq!(agy_s.short_id(), "agy-1122");
    assert_eq!(agy_s.artifacts.len(), 1);
    assert_eq!(agy_s.artifacts[0].size_bytes, png_bytes.len() as u64);

    // Repo summaries (parrots first because active)
    assert_eq!(snap.repos.len(), 2);
    assert_eq!(snap.repos[0].name, "parrots");
    assert_eq!(snap.repos[0].google_count, 1);
    assert_eq!(snap.repos[0].anthropic_count, 1);
    assert_eq!(snap.repos[0].active_anthropic, 1);
    assert_eq!(snap.repos[0].active_google, 0);
    assert_eq!(snap.repos[0].google_tokens, 1250);
    assert_eq!(snap.repos[0].anthropic_tokens, 8400);
    assert!((snap.repos[0].active_secs - 15.0).abs() < 1.0);

    // Claims, build lock, quota mapping, gallery
    assert_eq!(snap.claims.len(), 1);
    assert_eq!(snap.claims[0].repo, "parrots");
    assert_eq!(snap.claims[0].area, "crates/world");
    let lock = snap.build_lock.as_ref().unwrap();
    assert_eq!(lock.repo, "parrots");
    assert_eq!(lock.provider, Provider::Anthropic);
    assert_eq!(lock.command, "cargo test");

    assert!(snap.google_quota.error.is_none());
    assert_eq!(snap.google_quota.buckets.len(), 1);
    assert_eq!(snap.google_quota.buckets[0].id, "gemini-5h");
    assert!((snap.google_quota.buckets[0].remaining_fraction - 0.82).abs() < 1e-5);

    assert_eq!(snap.gallery.len(), 1);
    assert_eq!(snap.gallery[0].name, "panot_ref.png");
    assert_eq!(snap.gallery[0].size_bytes, png_bytes.len() as u64);

    // Stats aggregation
    assert_eq!(snap.stats.total_sessions, 2);
    assert_eq!(snap.stats.google_sessions, 1);
    assert_eq!(snap.stats.anthropic_sessions, 1);
    assert_eq!(snap.stats.active_sessions, 1);
    assert_eq!(snap.stats.google_tokens.total(), 1250);
    assert_eq!(snap.stats.anthropic_tokens.total(), 8400);
    assert_eq!(snap.stats.total_images, 1);
    assert!(snap.stats.scan_ms >= 0.0);
}

#[test]
fn engine_snapshot_on_empty_workspace_returns_clean_zeros() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("missing-agy"),
        claude_projects_dir: tmp.path().join("missing-claude"),
        hearth_state_dir: tmp.path().join("missing-state"),
        code_roots: vec![tmp.path().join("missing-code")],
    };
    let engine = HearthEngine::from_paths(paths);
    let snap = engine.snapshot(false);

    assert!(snap.sessions.is_empty());
    assert!(snap.repos.is_empty());
    assert!(snap.gallery.is_empty());
    assert!(snap.claims.is_empty());
    assert!(snap.build_lock.is_none());
    assert!(snap.google_quota.buckets.is_empty());
    assert!(snap.google_quota.error.is_none());
    assert_eq!(snap.stats.total_sessions, 0);
    assert_eq!(snap.stats.anthropic_sessions, 0);
    assert_eq!(snap.stats.google_sessions, 0);
    assert_eq!(snap.stats.active_sessions, 0);
    assert_eq!(snap.stats.anthropic_tokens.total(), 0);
    assert_eq!(snap.stats.google_tokens.total(), 0);
    assert_eq!(snap.stats.total_images, 0);
}

#[test]
fn engine_claim_area_rejects_overlap_and_release_claim_is_case_insensitive() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    let engine = HearthEngine::from_paths(paths);

    let c1 = engine
        .claim_area(
            "parrots",
            "./crates\\world/",
            Provider::Anthropic,
            Some("cl-1".into()),
            Some("main".into()),
            "foliage pass",
        )
        .unwrap();
    assert_eq!(c1.area, "crates/world");
    assert_eq!(c1.provider, Provider::Anthropic);

    // Overlapping nested claim in same repo (case-insensitive) is refused cleanly
    let err = engine
        .claim_area(
            "PARROTS",
            "crates/world/src/trees.rs",
            Provider::Google,
            None,
            None,
            "trees",
        )
        .unwrap_err();
    assert!(err.contains("Overlap with CLAUDE claim on parrots:crates/world (foliage pass)"));
    assert_eq!(engine.ledger().list_claims().len(), 1);

    // Non-overlapping sibling in same repo and identical area in another repo succeed
    std::thread::sleep(std::time::Duration::from_millis(2));
    engine
        .claim_area("parrots", "crates/world-tools", Provider::Google, None, None, "tools")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    engine
        .claim_area("lore", "crates/world", Provider::Google, None, None, "lore docs")
        .unwrap();
    assert_eq!(engine.ledger().list_claims().len(), 3);

    // Release by repo + area (case-insensitive)
    assert_eq!(engine.release_claim("PARROTS", "CRATES/WORLD").unwrap(), 1);
    assert_eq!(engine.release_claim("parrots", "crates/world").unwrap(), 0);
    assert_eq!(engine.ledger().list_claims().len(), 2);
}

#[test]
fn engine_build_lock_lifecycle_and_contention_refusal() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    let engine = HearthEngine::from_paths(paths);

    assert!(engine.current_lock().is_none());
    assert!(!engine.release_lock().unwrap());

    let lock = engine
        .acquire_lock("hyperpane-engine", Provider::Google, "cargo check")
        .unwrap();
    assert_eq!(lock.repo, "hyperpane-engine");
    assert_eq!(lock.provider, Provider::Google);
    assert_eq!(lock.command, "cargo check");
    assert_eq!(lock.pid, 0);
    assert!(engine.current_lock().is_some());

    let err = engine
        .acquire_lock("parrots", Provider::Anthropic, "cargo test")
        .unwrap_err();
    assert!(err.contains("Anvil lock already held on hyperpane-engine"));
    assert!(err.contains("cargo check"));

    assert!(engine.release_lock().unwrap());
    assert!(engine.current_lock().is_none());
    assert!(!engine.release_lock().unwrap());
}

#[test]
fn engine_pqc_self_test_provision_device_and_demo_snapshot() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    let engine = HearthEngine::from_paths(paths);

    let (pub_id, init, env) = engine.pqc_self_test().unwrap();
    assert!(pub_id.device_id.starts_with("hearth-Hearth-SelfTest-"));
    assert_eq!(pub_id.suite, SUITE_NAME);
    assert_eq!(pub_id.mlkem768_ek_b64.len(), 1580);
    assert_eq!(pub_id.x25519_pk_b64.len(), 44);
    assert!(init.session_id.starts_with("pqc-"));
    assert_eq!(init.mlkem768_ct_b64.len(), 1452);
    assert_eq!(env.seq, 1);
    assert_eq!(env.nonce_b64.len(), 32);
    assert_eq!(env.ciphertext_b64.len(), 96);

    // Special-character-only name falls back to `host` slug
    let fallback_dev = engine.remote_security().provision_device("!!!@@@").unwrap();
    assert!(fallback_dev.public.device_id.starts_with("hearth-host-"));

    // demo_snapshot with a real temp PNG verifies gallery sizing and summary consistency
    let sample_png = tmp.path().join("demo_render.png");
    fs::write(&sample_png, vec![0u8; 1234]).unwrap();
    let demo = HearthEngine::demo_snapshot(vec![sample_png]);
    assert_eq!(demo.sessions.len(), 4);
    assert_eq!(demo.repos.len(), 5);
    assert_eq!(demo.claims.len(), 2);
    assert_eq!(demo.google_quota.buckets.len(), 3);
    assert_eq!(demo.gallery.len(), 1);
    assert_eq!(demo.gallery[0].name, "demo_render.png");
    assert_eq!(demo.gallery[0].size_bytes, 1234);
    assert_eq!(demo.stats.total_sessions, 4);
    assert_eq!(demo.stats.active_sessions, 2);
    assert_eq!(demo.stats.total_images, 1);
}

#[test]
fn engine_formatting_helpers_cover_all_branches() {
    assert_eq!(fmt_tokens(1_500), "1.5k");
    assert_eq!(fmt_duration(125.0), "2m 05s");
    assert_eq!(fmt_turn_secs(None), "—");
    assert_eq!(fmt_turn_secs(Some(4.2)), "4.2s");

    let now: DateTime<Utc> = "2026-12-11T12:00:00Z".parse().unwrap();
    assert_eq!(fmt_relative(now + Duration::minutes(18), now), "in 18m");
    assert_eq!(
        fmt_relative(now + Duration::hours(2) + Duration::minutes(15), now),
        "in 2h 15m"
    );
    assert_eq!(fmt_relative(now + Duration::days(3), now), "in 3d");
    assert_eq!(fmt_relative(now, now), "0s ago");
    assert_eq!(fmt_relative(now - Duration::seconds(45), now), "45s ago");
    assert_eq!(fmt_relative(now - Duration::minutes(9), now), "9m ago");
    assert_eq!(fmt_relative(now - Duration::hours(6), now), "6h ago");
    assert_eq!(fmt_relative(now - Duration::days(4), now), "4d ago");

    assert_eq!(fmt_bytes(0), "0 B");
    assert_eq!(fmt_bytes(512), "512 B");
    assert_eq!(fmt_bytes(1024), "1 KB");
    assert_eq!(fmt_bytes(25_600), "25 KB");
    assert_eq!(fmt_bytes(1_048_576), "1.0 MB");
    assert_eq!(fmt_bytes(2_621_440), "2.5 MB");
}

// ============================================================================
// 5. ledger.rs, paths.rs, & runner.rs coverage
// ============================================================================

#[test]
fn ledger_normalize_area_edge_cases() {
    assert_eq!(normalize_area(""), "*");
    assert_eq!(normalize_area("   "), "*");
    assert_eq!(normalize_area("/"), "*");
    assert_eq!(normalize_area("./"), "*");
    assert_eq!(normalize_area(".\\"), "*");
    assert_eq!(normalize_area("./src\\a/"), "src/a");
    assert_eq!(normalize_area("  /crates\\hearth-core// "), "crates/hearth-core");
    assert_eq!(normalize_area("*"), "*");
}

#[test]
fn ledger_empty_and_corrupt_state_operations_behave_cleanly() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    let ledger = Ledger::new(paths.clone());

    // Empty state returns false / 0 / empty without error
    assert!(!ledger.remove_claim("clm-does-not-exist").unwrap());
    assert_eq!(ledger.clear_repo_claims("parrots").unwrap(), 0);
    assert!(!ledger.release_build_lock().unwrap());
    assert!(ledger.list_claims().is_empty());
    assert!(ledger.list_runs().is_empty());
    assert!(ledger.read_cached_quota().is_empty());

    // Corrupt JSON files degrade cleanly rather than panicking
    fs::create_dir_all(&paths.hearth_state_dir).unwrap();
    fs::write(paths.claims_path(), "{corrupt").unwrap();
    fs::write(paths.quota_cache_path(), "{corrupt").unwrap();
    fs::write(paths.build_lock_path(), "{corrupt").unwrap();
    assert!(ledger.list_claims().is_empty());
    assert!(ledger.read_cached_quota().is_empty());
    assert!(ledger.read_build_lock().is_none());

    // Prefix removal and case-insensitive clear_repo_claims
    let (c1, _) = ledger
        .add_claim("Parrots", "src/a", Provider::Google, None, "a")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let (_c2, _) = ledger
        .add_claim("parrots", "src/b", Provider::Anthropic, None, "b")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let (_c3, _) = ledger
        .add_claim("lore", "server", Provider::Google, None, "c")
        .unwrap();

    // Remove c1 by exact ID, verify missing prefix returns false
    assert!(ledger.remove_claim(&c1.id).unwrap());
    assert!(!ledger.remove_claim("zzz-no-match").unwrap());

    // clear_repo_claims removes remaining parrots claim case-insensitively, leaving lore
    assert_eq!(ledger.clear_repo_claims("PARROTS").unwrap(), 1);
    assert_eq!(ledger.clear_repo_claims("parrots").unwrap(), 0);
    let left = ledger.list_claims();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].repo, "lore");
}

#[test]
fn hearth_paths_helpers_derive_expected_state_files() {
    let paths = HearthPaths {
        agy_brain_dir: PathBuf::from(r"C:\tmp\agy"),
        claude_projects_dir: PathBuf::from(r"C:\tmp\claude"),
        hearth_state_dir: PathBuf::from(r"C:\tmp\hearth-state"),
        code_roots: vec![PathBuf::from(r"D:\code")],
    };
    assert_eq!(
        paths.runs_ledger_path(),
        PathBuf::from(r"C:\tmp\hearth-state\runs.jsonl")
    );
    assert_eq!(
        paths.claims_path(),
        PathBuf::from(r"C:\tmp\hearth-state\claims.json")
    );
    assert_eq!(
        paths.build_lock_path(),
        PathBuf::from(r"C:\tmp\hearth-state\build-lock.json")
    );
    assert_eq!(
        paths.quota_cache_path(),
        PathBuf::from(r"C:\tmp\hearth-state\quota-cache.json")
    );
}

#[test]
fn build_handoff_prompt_edge_cases_without_spawning_clis() {
    // Minimal session with short ID (<8 chars) and whitespace-only instruction
    let minimal = make_session(Provider::Google, "id42", "hearth");
    let p_min = build_handoff_prompt(&minimal, "   \n\t  ");
    assert_eq!(
        p_min,
        "[Hearth Handoff from Google (Antigravity) (Gemini 4 Neon) | repo: hearth | session: id42 | state: STALE]\nSession ID: id42 (resume: `agy -r id42`)\n\nTask for you:\n"
    );

    // Rich session with UTF-8 output, notes, and 10 images (strictly capped at 6)
    let mut rich = make_session(Provider::Anthropic, "1234567890abcdef", "parrots");
    rich.branch = Some("feat/panot-utf8".into());
    rich.notes = "Check panot specular highlight".into();
    rich.last_message = "Revisión autónomos → ready".into();
    rich.images = (1..=10)
        .map(|i| PathBuf::from(format!(r"D:\code\parrots\shot_{i:02}.png")))
        .collect();

    let p_rich = build_handoff_prompt(&rich, "\n  Verify shot_01.png → ship  \n");
    assert!(p_rich.contains("session: 12345678 | state:"));
    assert!(p_rich.contains("Session ID: 1234567890abcdef (resume: `claude --resume 1234567890abcdef`)"));
    assert!(p_rich.contains("Session notes:\nCheck panot specular highlight"));
    assert!(p_rich.contains("Branch: feat/panot-utf8"));
    assert!(p_rich.contains("Revisión autónomos → ready"));
    assert!(p_rich.contains("shot_01.png"));
    assert!(p_rich.contains("shot_06.png"));
    assert!(!p_rich.contains("shot_07.png"));
    assert!(!p_rich.contains("shot_10.png"));
    assert!(p_rich.ends_with("Task for you:\nVerify shot_01.png → ship"));
}
