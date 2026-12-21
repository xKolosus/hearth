use chrono::{DateTime, Duration, Utc};
use hearth_core::{
    areas_overlap, build_handoff_prompt, build_snapshot, collect_gallery, detect_overlaps,
    discover_repos, parse_agy_usage_json, resolve_repo_name, scan_agy_sessions,
    scan_claude_sessions, BuildLock, Claim, Ledger, LedgerRun, Provider, QuotaBucket, HearthPaths,
    SessionRecord, SessionStatus, TokenUsage,
};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime};
use tempfile::TempDir;

fn escape_json_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\")
}

fn write_png_with_mtime(path: &Path, mtime: SystemTime) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR").unwrap();
    let f = File::options().write(true).open(path).unwrap();
    f.set_modified(mtime).unwrap();
}

fn write_agy_transcript(brain_dir: &Path, conv_id: &str, lines: &[String]) -> PathBuf {
    let conv_dir = brain_dir.join(conv_id);
    let logs = conv_dir.join(".system_generated").join("logs");
    fs::create_dir_all(&logs).unwrap();
    let transcript = logs.join("transcript.jsonl");
    fs::write(&transcript, format!("{}\n", lines.join("\n"))).unwrap();
    conv_dir
}

fn write_claude_transcript(
    projects_dir: &Path,
    encoded_project: &str,
    filename: &str,
    lines: &[String],
) -> PathBuf {
    let pdir = projects_dir.join(encoded_project);
    fs::create_dir_all(&pdir).unwrap();
    let path = pdir.join(filename);
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    path
}

fn dummy_session(provider: Provider, id: &str, repo: &str) -> SessionRecord {
    SessionRecord {
        id: id.to_string(),
        provider,
        model: match provider {
            Provider::Google => "Gemini 4 Neon (High)".to_string(),
            Provider::Anthropic => "claude-opus-4-6".to_string(),
            Provider::OpenCode => "big-pickle".to_string(),
            Provider::OpenRouter => "anthropic/claude-sonnet-4".to_string(),
            Provider::Mistral => "mistral-large-latest".to_string(),
            Provider::Groq => "llama-3.3-70b-versatile".to_string(),
            Provider::GoogleApi => "gemini-2.5-flash".to_string(),
        },
        title: "Sample session".to_string(),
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
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

// ============================================================================
// 1. Multi-repo discovery & worktree-to-canonical mapping
// ============================================================================

#[test]
fn multi_repo_discovery_skips_worktrees_and_maps_cwds_to_canonical_repos() {
    let tmp = TempDir::new().unwrap();
    let code = tmp.path().join("code");
    let extra = tmp.path().join("extra");
    fs::create_dir_all(&code).unwrap();
    fs::create_dir_all(&extra).unwrap();

    // Primary repos (`.git` directory)
    let hp_engine = code.join("hyperpane-engine");
    fs::create_dir_all(hp_engine.join(".git")).unwrap();
    fs::write(
        hp_engine.join(".git").join("config"),
        "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://github.com/acme/hyperpane-engine.git\n",
    )
    .unwrap();

    let hp_root = code.join("hyperpane");
    fs::create_dir_all(hp_root.join(".git")).unwrap();

    let parrots = code.join("parrots");
    fs::create_dir_all(parrots.join(".git")).unwrap();

    let lore = extra.join("lore");
    fs::create_dir_all(lore.join(".git")).unwrap();

    // Worktree checkout (`.git` is a file, not a directory) — MUST be skipped by discover_repos
    let hp_worktree = code.join("hyperpane-engine-sky");
    fs::create_dir_all(&hp_worktree).unwrap();
    fs::write(
        hp_worktree.join(".git"),
        "gitdir: ../hyperpane-engine/.git/worktrees/sky\n",
    )
    .unwrap();

    // Non-git folder & hidden git folder — MUST be skipped
    fs::create_dir_all(code.join("scratch-notes")).unwrap();
    fs::create_dir_all(code.join(".hidden-repo").join(".git")).unwrap();

    let repos = discover_repos(&[code.clone(), extra.clone()]);
    let names: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["hyperpane", "hyperpane-engine", "lore", "parrots"]);

    let engine_meta = repos.iter().find(|r| r.name == "hyperpane-engine").unwrap();
    assert_eq!(
        engine_meta.remote.as_deref(),
        Some("https://github.com/acme/hyperpane-engine.git")
    );

    // Worktree under code root maps back to canonical `hyperpane-engine`, NOT `hyperpane`
    assert_eq!(
        resolve_repo_name(Some(&hp_worktree), None, &repos),
        "hyperpane-engine"
    );
    // Nested subdirectory inside worktree also resolves to `hyperpane-engine`
    assert_eq!(
        resolve_repo_name(Some(&hp_worktree.join("crates").join("hp-3d")), None, &repos),
        "hyperpane-engine"
    );
    // Worktree located outside the code root maps via `<repo>-` leaf prefix (longest match)
    let external_wt = tmp.path().join("worktrees").join("hyperpane-engine-clouds");
    assert_eq!(
        resolve_repo_name(Some(&external_wt), None, &repos),
        "hyperpane-engine"
    );
    // Exact repo and subdirectory match
    assert_eq!(
        resolve_repo_name(Some(&hp_root.join("src")), None, &repos),
        "hyperpane"
    );
    assert_eq!(
        resolve_repo_name(Some(&lore), None, &repos),
        "lore"
    );
    // Hint text resolution (explicit path & parrots lookdev asset prefix)
    assert_eq!(
        resolve_repo_name(None, Some("Inspect D:\\code\\lore\\server\\pom.xml"), &repos),
        "lore"
    );
    assert_eq!(
        resolve_repo_name(None, Some("Generate k3_alley lookdev pass for Moncada"), &repos),
        "parrots"
    );
    // Unrecognized session with no cwd or matching hint
    assert_eq!(
        resolve_repo_name(None, Some("General scratchpad question"), &repos),
        "(unassigned)"
    );
}

// ============================================================================
// 2. Live status detection for BOTH providers
// ============================================================================

#[test]
fn live_status_detection_covers_all_agy_and_claude_states() {
    let tmp = TempDir::new().unwrap();
    let code = tmp.path().join("code");
    let repo_dir = code.join("relay");
    fs::create_dir_all(repo_dir.join(".git")).unwrap();
    let repos = discover_repos(&[code]);

    let now = Utc::now();
    let fresh_ts = (now - Duration::seconds(6)).to_rfc3339();
    let fresh_start = (now - Duration::seconds(12)).to_rfc3339();
    let stale_start = (now - Duration::seconds(180)).to_rfc3339();
    let stale_end = (now - Duration::seconds(120)).to_rfc3339();

    let agy_dir = tmp.path().join("agy");

    // AGY: Answering (recent USER_INPUT within 25s)
    write_agy_transcript(
        &agy_dir,
        "agy-answering",
        &[format!(
            r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{fresh_ts}","content":"<USER_REQUEST>Work on relay</USER_REQUEST>"}}"#
        )],
    );

    // AGY: ToolUse (recent PLANNER_RESPONSE with active tool_calls)
    write_agy_transcript(
        &agy_dir,
        "agy-tool-use",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{fresh_start}","content":"<USER_REQUEST>Run cargo test in relay</USER_REQUEST>"}}"#
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{fresh_ts}","model":"gemini-4-neon","tool_calls":[{{"name":"run_command","args":{{"CommandLine":"cargo test"}}}}]}}"#
            ),
        ],
    );

    // AGY: Waiting (ask_question tool call, even when older than 25s)
    write_agy_transcript(
        &agy_dir,
        "agy-waiting",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{stale_start}","content":"<USER_REQUEST>Clarify layout for relay</USER_REQUEST>"}}"#
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{stale_end}","tool_calls":[{{"name":"ask_question","args":{{"questions":[]}}}}]}}"#
            ),
        ],
    );

    // AGY: Idle (stale completed turn)
    write_agy_transcript(
        &agy_dir,
        "agy-idle",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{stale_start}","content":"<USER_REQUEST>Explain relay</USER_REQUEST>"}}"#
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{stale_end}","content":"Done explaining relay."}}"#
            ),
        ],
    );

    // AGY: Error (status == ERROR)
    write_agy_transcript(
        &agy_dir,
        "agy-error",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{fresh_start}","content":"<USER_REQUEST>Build relay</USER_REQUEST>"}}"#
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"ERROR","created_at":"{fresh_ts}","content":"Rate limit exceeded"}}"#
            ),
        ],
    );

    let agy_sessions = scan_agy_sessions(&agy_dir, &repos, now);
    let agy_status = |id: &str| {
        agy_sessions
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("missing agy session {id}"))
            .status
            .clone()
    };

    assert_eq!(agy_status("agy-answering"), SessionStatus::Answering);
    assert_eq!(
        agy_status("agy-tool-use"),
        SessionStatus::ToolUse("run_command".to_string())
    );
    assert_eq!(agy_status("agy-waiting"), SessionStatus::Waiting);
    assert_eq!(agy_status("agy-idle"), SessionStatus::Idle);
    assert!(matches!(agy_status("agy-error"), SessionStatus::Error(_)));

    // Verify status helper methods across all variants
    assert!(SessionStatus::Answering.is_active());
    assert!(SessionStatus::ToolUse("Edit".into()).is_active());
    assert!(SessionStatus::Waiting.is_active());
    assert!(!SessionStatus::Idle.is_active());
    assert!(!SessionStatus::Error("boom".into()).is_active());
    assert_eq!(SessionStatus::ToolUse("Edit".into()).badge(), "TOOL:Edit");
    assert_eq!(SessionStatus::Waiting.badge(), "WAITING");
    assert_eq!(SessionStatus::Error("x".into()).badge(), "ERROR");

    // Claude sessions
    let claude_dir = tmp.path().join("claude");
    let cwd_json = escape_json_path(&repo_dir);

    // CLAUDE: Answering (recent user entry)
    write_claude_transcript(
        &claude_dir,
        "D--code-relay",
        "cl-answering.jsonl",
        &[format!(
            r#"{{"type":"user","sessionId":"cl-answering","cwd":"{cwd_json}","timestamp":"{fresh_ts}","message":{{"role":"user","content":"Check workspace"}}}}"#
        )],
    );

    // CLAUDE: Answering (recent assistant streaming with stop_reason: null)
    write_claude_transcript(
        &claude_dir,
        "D--code-relay",
        "cl-streaming.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-streaming","cwd":"{cwd_json}","timestamp":"{fresh_start}","message":{{"role":"user","content":"Summarize code"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-streaming","cwd":"{cwd_json}","timestamp":"{fresh_ts}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":null,"content":[{{"type":"text","text":"Working..."}}]}}}}"#
            ),
        ],
    );

    // CLAUDE: ToolUse (recent assistant entry with stop_reason: tool_use)
    write_claude_transcript(
        &claude_dir,
        "D--code-relay",
        "cl-tool-use.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-tool-use","cwd":"{cwd_json}","timestamp":"{fresh_start}","message":{{"role":"user","content":"Patch ledger"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-tool-use","cwd":"{cwd_json}","timestamp":"{fresh_ts}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"tool_use","content":[{{"type":"tool_use","name":"Edit"}}]}}}}"#
            ),
        ],
    );

    // CLAUDE: Idle (completed turn with stop_reason: end_turn, even if recent)
    write_claude_transcript(
        &claude_dir,
        "D--code-relay",
        "cl-idle-done.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-idle-done","cwd":"{cwd_json}","timestamp":"{fresh_start}","message":{{"role":"user","content":"Say hello"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-idle-done","cwd":"{cwd_json}","timestamp":"{fresh_ts}","message":{{"role":"assistant","model":"claude-sonnet-4-5","stop_reason":"end_turn","content":[{{"type":"text","text":"Hello!"}}]}}}}"#
            ),
        ],
    );

    // CLAUDE: Idle (stale tool_use older than 25s)
    write_claude_transcript(
        &claude_dir,
        "D--code-relay",
        "cl-idle-stale.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-idle-stale","cwd":"{cwd_json}","timestamp":"{stale_start}","message":{{"role":"user","content":"Old run"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-idle-stale","cwd":"{cwd_json}","timestamp":"{stale_end}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"tool_use","content":[{{"type":"tool_use","name":"Bash"}}]}}}}"#
            ),
        ],
    );

    let claude_sessions = scan_claude_sessions(&claude_dir, &repos, now);
    let cl_status = |id: &str| {
        claude_sessions
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("missing claude session {id}"))
            .status
            .clone()
    };

    assert_eq!(cl_status("cl-answering"), SessionStatus::Answering);
    assert_eq!(cl_status("cl-streaming"), SessionStatus::Answering);
    assert_eq!(
        cl_status("cl-tool-use"),
        SessionStatus::ToolUse("Edit".to_string())
    );
    assert_eq!(cl_status("cl-idle-done"), SessionStatus::Idle);
    assert_eq!(cl_status("cl-idle-stale"), SessionStatus::Idle);
}

// ============================================================================
// 3. Multi-turn wall-clock turn duration & cumulative active time math
// ============================================================================

#[test]
fn multi_turn_timing_and_token_accounting_for_agy_and_claude() {
    let tmp = TempDir::new().unwrap();
    let code = tmp.path().join("code");
    let repo_dir = code.join("lore");
    fs::create_dir_all(repo_dir.join(".git")).unwrap();
    let repos = discover_repos(&[code]);

    let base: DateTime<Utc> = "2026-12-11T10:00:00Z".parse().unwrap();
    let now = base + Duration::seconds(600);
    let ts = |ms_offset: i64| (base + Duration::milliseconds(ms_offset)).to_rfc3339();

    // --- AGY multi-turn:
    // Turn 1: 0ms -> tool call at 4000ms -> tool result at 9000ms -> final answer at 15500ms (15.5s)
    // User idle gap: 15500ms -> 135500ms (120s idle, must NOT be included in active_secs)
    // Turn 2: 135500ms -> final answer at 144000ms (8.5s)
    // Total active_secs = 24.0s, last_turn_secs = 8.5s, turn_count = 2
    let agy_dir = tmp.path().join("agy");
    write_agy_transcript(
        &agy_dir,
        "agy-multiturn",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{}","content":"<USER_REQUEST>Audit lore search</USER_REQUEST>"}}"#,
                ts(0)
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{}","model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":150,"thinking_tokens":200,"cache_read_tokens":500,"tool_calls":[{{"name":"read_file","args":{{"Path":"D:\\code\\lore\\README.md"}}}}]}}"#,
                ts(4_000)
            ),
            format!(
                r#"{{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"{}","content":"file contents"}}"#,
                ts(9_000)
            ),
            format!(
                r#"{{"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{}","model":"gemini-4-neon-high","input_tokens":2000,"output_tokens":400,"thinking_tokens":300,"cache_read_tokens":1500,"content":"Turn 1 complete."}}"#,
                ts(15_500)
            ),
            format!(
                r#"{{"step_index":4,"type":"USER_INPUT","status":"DONE","created_at":"{}","content":"<USER_REQUEST>Now summarize findings</USER_REQUEST>"}}"#,
                ts(135_500)
            ),
            format!(
                r#"{{"step_index":5,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{}","model":"gemini-4-neon-high","input_tokens":2500,"output_tokens":350,"thinking_tokens":100,"cache_read_tokens":2000,"content":"Turn 2 complete."}}"#,
                ts(144_000)
            ),
        ],
    );

    // AGY live in-progress turn: started 10.5s before `now`
    let live_start = (now - Duration::milliseconds(10_500)).to_rfc3339();
    write_agy_transcript(
        &agy_dir,
        "agy-live-timer",
        &[format!(
            r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{live_start}","content":"<USER_REQUEST>Live task in lore</USER_REQUEST>"}}"#
        )],
    );

    let agy_sessions = scan_agy_sessions(&agy_dir, &repos, now);
    let agy_mt = agy_sessions.iter().find(|s| s.id == "agy-multiturn").unwrap();
    assert_eq!(agy_mt.turn_count, 2);
    assert_eq!(agy_mt.model, "Gemini 4 Neon (High)");
    assert!((agy_mt.active_secs - 24.0).abs() < 1e-3, "got {}", agy_mt.active_secs);
    assert!(
        (agy_mt.last_turn_secs.unwrap() - 8.5).abs() < 1e-3,
        "got {:?}",
        agy_mt.last_turn_secs
    );
    assert_eq!(agy_mt.tokens.input, 5500);
    assert_eq!(agy_mt.tokens.output, 900);
    assert_eq!(agy_mt.tokens.thinking, 600);
    assert_eq!(agy_mt.tokens.cache_read, 4000);
    assert_eq!(agy_mt.tokens.total(), 11_000);

    let agy_live = agy_sessions.iter().find(|s| s.id == "agy-live-timer").unwrap();
    assert_eq!(agy_live.status, SessionStatus::Answering);
    assert!(
        (agy_live.last_turn_secs.unwrap() - 10.5).abs() < 1e-3,
        "got {:?}",
        agy_live.last_turn_secs
    );

    // --- CLAUDE multi-turn:
    // Turn 1: user at 0ms -> assistant tool_use at 3000ms -> user tool_result at 7000ms (NOT a new turn)
    //         -> assistant end_turn at 12500ms (12.5s)
    // Idle gap: 12500ms -> 102500ms (90s idle)
    // Turn 2: user at 102500ms -> assistant end_turn at 110000ms (7.5s)
    // Total active_secs = 20.0s, last_turn_secs = 7.5s, turn_count = 2
    let claude_dir = tmp.path().join("claude");
    let cwd_json = escape_json_path(&repo_dir);
    write_claude_transcript(
        &claude_dir,
        "D--code-lore",
        "cl-multiturn.jsonl",
        &[
            r#"{"type":"summary","summary":"Lore search refactor"}"#.to_string(),
            format!(
                r#"{{"type":"user","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"user","content":"Inspect search module"}}}}"#,
                ts(0)
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"tool_use","content":[{{"type":"tool_use","name":"Read"}}],"usage":{{"input_tokens":1200,"output_tokens":100,"cache_read_input_tokens":3000,"cache_creation_input_tokens":400}}}}}}"#,
                ts(3_000)
            ),
            format!(
                r#"{{"type":"user","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}"#,
                ts(7_000)
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"end_turn","content":[{{"type":"text","text":"First turn done."}}],"usage":{{"input_tokens":1800,"output_tokens":350,"cache_read_input_tokens":4000,"cache_creation_input_tokens":0}}}}}}"#,
                ts(12_500)
            ),
            format!(
                r#"{{"type":"user","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"user","content":"Apply fix"}}}}"#,
                ts(102_500)
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-multiturn","cwd":"{cwd_json}","gitBranch":"main","timestamp":"{}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"end_turn","content":[{{"type":"text","text":"Fix applied."}}],"usage":{{"input_tokens":900,"output_tokens":250,"cache_read_input_tokens":5000,"cache_creation_input_tokens":100}}}}}}"#,
                ts(110_000)
            ),
        ],
    );

    // CLAUDE live in-progress tool_use turn: started 8.0s before `now`, tool_use at 3.0s before `now`
    let cl_live_u = (now - Duration::milliseconds(8_000)).to_rfc3339();
    let cl_live_a = (now - Duration::milliseconds(3_000)).to_rfc3339();
    write_claude_transcript(
        &claude_dir,
        "D--code-lore",
        "cl-live-timer.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-live-timer","cwd":"{cwd_json}","timestamp":"{cl_live_u}","message":{{"role":"user","content":"Run tests"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-live-timer","cwd":"{cwd_json}","timestamp":"{cl_live_a}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"tool_use","content":[{{"type":"tool_use","name":"Bash"}}]}}}}"#
            ),
        ],
    );

    let claude_sessions = scan_claude_sessions(&claude_dir, &repos, now);
    let cl_mt = claude_sessions.iter().find(|s| s.id == "cl-multiturn").unwrap();
    assert_eq!(cl_mt.title, "Lore search refactor");
    assert_eq!(cl_mt.branch.as_deref(), Some("main"));
    assert_eq!(cl_mt.turn_count, 2);
    assert!((cl_mt.active_secs - 20.0).abs() < 1e-3, "got {}", cl_mt.active_secs);
    assert!(
        (cl_mt.last_turn_secs.unwrap() - 7.5).abs() < 1e-3,
        "got {:?}",
        cl_mt.last_turn_secs
    );
    assert_eq!(cl_mt.tokens.input, 3900);
    assert_eq!(cl_mt.tokens.output, 700);
    assert_eq!(cl_mt.tokens.cache_read, 12_000);
    assert_eq!(cl_mt.tokens.cache_creation, 500);
    assert_eq!(cl_mt.tokens.total(), 17_100);

    let cl_live = claude_sessions.iter().find(|s| s.id == "cl-live-timer").unwrap();
    assert_eq!(cl_live.status, SessionStatus::ToolUse("Bash".to_string()));
    assert!(
        (cl_live.last_turn_secs.unwrap() - 8.0).abs() < 1e-3,
        "got {:?}",
        cl_live.last_turn_secs
    );
}

// ============================================================================
// 4. Nano Banana / PNG extraction + gallery deduplication & newest-first order
// ============================================================================

#[test]
fn png_extraction_from_all_sources_deduplicates_and_orders_gallery_newest_first() {
    let tmp = TempDir::new().unwrap();
    let code = tmp.path().join("code");
    let parrots = code.join("parrots");
    fs::create_dir_all(parrots.join(".git")).unwrap();

    let agy_dir = tmp.path().join("agy");
    let claude_dir = tmp.path().join("claude");
    let conv_dir = agy_dir.join("conv-nano-01");

    // Create 3 real PNGs with deterministic, distinct mtimes:
    // oldest: tool_arg_render.png (t - 300s)
    // middle: brain_direct.png    (t - 120s, inside conv_dir)
    // newest: assistant_text.png  (t - 10s)
    let base_time = SystemTime::now();
    let oldest_png = parrots.join("renders").join("tool_arg_render.png");
    let middle_png = conv_dir.join("brain_direct.png");
    let newest_png = parrots.join("renders").join("assistant_text.png");
    let missing_png = parrots.join("renders").join("ghost_not_on_disk.png");

    write_png_with_mtime(&oldest_png, base_time - StdDuration::from_secs(300));
    write_png_with_mtime(&middle_png, base_time - StdDuration::from_secs(120));
    write_png_with_mtime(&newest_png, base_time - StdDuration::from_secs(10));

    let now = Utc::now();
    let t0 = (now - Duration::seconds(60)).to_rfc3339();
    let t1 = (now - Duration::seconds(50)).to_rfc3339();
    let t2 = (now - Duration::seconds(40)).to_rfc3339();

    let oldest_esc = escape_json_path(&oldest_png);
    let newest_esc = escape_json_path(&newest_png);
    let missing_esc = escape_json_path(&missing_png);

    write_agy_transcript(
        &agy_dir,
        "conv-nano-01",
        &[
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"{t0}","content":"<USER_REQUEST>Generate lookdev pass for parrots</USER_REQUEST>"}}"#
            ),
            format!(
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{t1}","model":"gemini-4-neon","tool_calls":[{{"name":"invoke_subagent","args":{{"TypeName":"image-generator","Prompt":"Render to {oldest_esc}"}}}}]}}"#
            ),
            format!(
                r#"{{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"{t2}","model":"gemini-4-neon","content":"Rendered {newest_esc} and checked {oldest_esc} (missing: {missing_esc})"}}"#
            ),
        ],
    );

    // Claude session referencing the SAME newest_png (to test cross-provider deduplication)
    let cwd_esc = escape_json_path(&parrots);
    write_claude_transcript(
        &claude_dir,
        "D--code-parrots",
        "cl-img-dup.jsonl",
        &[
            format!(
                r#"{{"type":"user","sessionId":"cl-img-dup","cwd":"{cwd_esc}","timestamp":"{t0}","message":{{"role":"user","content":"Inspect {newest_esc}"}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","sessionId":"cl-img-dup","cwd":"{cwd_esc}","timestamp":"{t2}","message":{{"role":"assistant","model":"claude-opus-4-6","stop_reason":"end_turn","content":[{{"type":"text","text":"Looks great at {newest_esc}"}}]}}}}"#
            ),
        ],
    );

    let paths = HearthPaths {
        agy_brain_dir: agy_dir,
        claude_projects_dir: claude_dir,
        hearth_state_dir: tmp.path().join("relay"),
        code_roots: vec![code],
    };

    // Ledger run also referencing oldest_png (duplicate) and a non-existent path
    let ledger = Ledger::new(paths.clone());
    ledger
        .append_run(&LedgerRun {
            run_id: "run-img-1".into(),
            timestamp: now,
            provider: Provider::Google,
            session_id: "conv-nano-01".into(),
            repo: "parrots".into(),
            tag: Some("lookdev".into()),
            model: "Nano Banana".into(),
            prompt: "Re-render tree".into(),
            response_preview: "Done".into(),
            status: "SUCCESS".into(),
            duration_secs: 4.2,
            tokens: TokenUsage::default(),
            images: vec![oldest_png.clone(), missing_png.clone()],
            handoff_from: None,
            boxed: None,
        })
        .unwrap();

    let snap = build_snapshot(&paths);

    // Check agy model tagged with Nano Banana and all 3 disk PNGs extracted on the session
    let agy_sess = snap.find_session("conv-nano-01").unwrap();
    assert_eq!(agy_sess.model, "Gemini 4 Neon + Nano Banana");
    assert!(agy_sess.images.contains(&oldest_png));
    assert!(agy_sess.images.contains(&middle_png));
    assert!(agy_sess.images.contains(&newest_png));

    // Gallery must contain ONLY the 3 existing PNGs, deduplicated and ordered newest-first
    let gallery_names: Vec<&str> = snap.gallery.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(
        gallery_names,
        vec!["assistant_text.png", "brain_direct.png", "tool_arg_render.png"]
    );

    // Direct collect_gallery check with uppercase/mixed-case duplicate path on Windows
    let mut extra_sess = dummy_session(Provider::Anthropic, "dup-case", "parrots");
    extra_sess.images.push(PathBuf::from(
        newest_png.to_string_lossy().to_ascii_uppercase(),
    ));
    let gal = collect_gallery(&[agy_sess.clone(), extra_sess], &snap.ledger_runs);
    assert_eq!(gal.len(), 3);
}

// ============================================================================
// 5. Area claims + overlap detection
// ============================================================================

#[test]
fn area_claims_detect_overlaps_wildcards_and_avoid_sibling_false_positives() {
    // Unit-level overlap matrix
    assert!(areas_overlap("*", "crates/hp-3d/src/sky.rs"));
    assert!(areas_overlap("crates/hp-3d", "*"));
    assert!(areas_overlap("", "src/main.rs")); // empty normalizes to "*"
    assert!(areas_overlap("crates/hp-3d", "crates/hp-3d"));
    assert!(areas_overlap("./crates\\hp-3d/", "crates/hp-3d/src/sky.rs"));
    assert!(areas_overlap("crates/hp-3d/src/sky.rs", "crates/hp-3d"));

    // Sibling prefix false-positive checks
    assert!(!areas_overlap("crates/hp-3d", "crates/hp-3d-extra"));
    assert!(!areas_overlap("src/app", "src/app_v2"));
    assert!(!areas_overlap("crates/hp-2d", "crates/hp-3d"));

    // Cross-repo vs same-repo overlap detection
    let now = Utc::now();
    let mk = |id: &str, repo: &str, area: &str, provider: Provider| Claim {
        id: id.into(),
        repo: repo.into(),
        area: area.into(),
        provider,
        session_id: None,
        purpose: "work".into(),
        created_at: now,
    };

    let claims = vec![
        mk("c1", "parrots", "crates/world", Provider::Anthropic),
        mk("c2", "lore", "crates/world", Provider::Google), // different repo -> no overlap
        mk("c3", "Parrots", "crates/world/src/trees.rs", Provider::Google), // same repo (case-insensitive) + nested -> overlap with c1
        mk("c4", "parrots", "crates/world-tools", Provider::Google), // sibling prefix -> no overlap with c1 or c3
        mk("c5", "lore", "*", Provider::Anthropic), // wildcard in lore -> overlaps with c2 only
    ];

    let overlaps = detect_overlaps(&claims);
    assert_eq!(overlaps.len(), 2);
    assert!(overlaps
        .iter()
        .any(|o| o.claim_a == "c1" && o.claim_b == "c3" && o.repo.eq_ignore_ascii_case("parrots")));
    assert!(overlaps
        .iter()
        .any(|o| o.claim_a == "c2" && o.claim_b == "c5" && o.repo.eq_ignore_ascii_case("lore")));

    // Ledger persistence lifecycle: add, list, remove, clear_repo_claims
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("relay"),
        code_roots: Vec::new(),
    };
    let ledger = Ledger::new(paths);

    let (cl1, ov1) = ledger
        .add_claim("parrots", ".\\crates\\world\\", Provider::Anthropic, Some("s1".into()), "foliage")
        .unwrap();
    assert_eq!(cl1.area, "crates/world");
    assert!(ov1.is_empty());

    // Ensure distinct millisecond-based claim IDs
    std::thread::sleep(StdDuration::from_millis(2));
    let (cl2, ov2) = ledger
        .add_claim("parrots", "crates/world/src/wind.rs", Provider::Google, Some("s2".into()), "wind")
        .unwrap();
    assert_eq!(ov2.len(), 1);

    std::thread::sleep(StdDuration::from_millis(2));
    let (_cl3, ov3) = ledger
        .add_claim("lore", "crates/world", Provider::Google, None, "unrelated repo")
        .unwrap();
    // Still only the parrots overlap (cl1 <-> cl2)
    assert_eq!(ov3.len(), 1);
    assert_eq!(ledger.list_claims().len(), 3);

    assert!(ledger.remove_claim(&cl2.id).unwrap());
    assert!(!ledger.remove_claim("clm-nonexistent").unwrap());
    assert_eq!(ledger.list_claims().len(), 2);

    let cleared = ledger.clear_repo_claims("parrots").unwrap();
    assert_eq!(cleared, 1);
    let remaining = ledger.list_claims();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].repo, "lore");
}

// ============================================================================
// 6. Build lock acquire, contention refusal, release, and stale dead-PID expiry
// ============================================================================

#[test]
fn build_lock_acquire_contention_release_and_stale_pid_auto_expiry() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("relay"),
        code_roots: Vec::new(),
    };
    let ledger = Ledger::new(paths.clone());

    assert!(ledger.read_build_lock().is_none());
    assert!(!ledger.release_build_lock().unwrap());

    // Acquire with current live PID
    let my_pid = std::process::id();
    let held = ledger
        .acquire_build_lock(
            "claude-session-1",
            Some(Provider::Anthropic),
            "hyperpane-engine",
            "cargo test --workspace",
            my_pid,
        )
        .expect("initial lock acquire should succeed");
    assert_eq!(held.holder, "claude-session-1");
    assert_eq!(held.pid, my_pid);
    assert!(ledger.read_build_lock().is_some());

    // Contention refusal returns the existing holder
    let err = ledger
        .acquire_build_lock(
            "agy-session-2",
            Some(Provider::Google),
            "parrots",
            "cargo build --release",
            my_pid,
        )
        .expect_err("second acquire while held must fail");
    assert_eq!(err.holder, "claude-session-1");
    assert_eq!(err.repo, "hyperpane-engine");
    assert_eq!(err.command, "cargo test --workspace");
    assert_eq!(err.pid, my_pid);

    // Release clears the lock
    assert!(ledger.release_build_lock().unwrap());
    assert!(ledger.read_build_lock().is_none());

    // Manual PID 0 lock is NOT auto-expired
    ledger
        .acquire_build_lock("manual-user", None, "lore", "mvn verify", 0)
        .expect("manual pid 0 acquire should succeed");
    assert_eq!(ledger.read_build_lock().unwrap().holder, "manual-user");
    assert!(ledger.release_build_lock().unwrap());

    // Stale dead-PID lock auto-expires on read and allows a new acquire.
    // On Windows PIDs are always multiples of 4, so 4_000_001 is guaranteed not alive;
    // on Unix 4_000_001 exceeds default pid_max as well.
    let stale_lock = BuildLock {
        holder: "crashed-worker".into(),
        provider: Some(Provider::Google),
        repo: "parrots".into(),
        command: "cargo check".into(),
        pid: 4_000_001,
        acquired_at: Utc::now() - Duration::minutes(15),
    };
    fs::create_dir_all(&paths.hearth_state_dir).unwrap();
    fs::write(
        paths.build_lock_path(),
        serde_json::to_string_pretty(&stale_lock).unwrap(),
    )
    .unwrap();
    assert!(paths.build_lock_path().exists());

    // Reading detects the dead PID and returns None; a read never deletes the file
    assert!(ledger.read_build_lock().is_none());
    assert!(paths.build_lock_path().exists());

    // Re-acquiring succeeds cleanly after stale lock auto-expiry
    let fresh = ledger
        .acquire_build_lock("new-worker", Some(Provider::Anthropic), "relay", "cargo test", my_pid)
        .expect("acquire after stale expiry should succeed");
    assert_eq!(fresh.holder, "new-worker");
}

// ============================================================================
// 7. Cross-provider handoff prompt formatting (Google <-> Anthropic)
// ============================================================================

#[test]
fn handoff_prompt_formats_both_directions_and_preserves_context() {
    // Google -> Anthropic with branch, output, and 7 images (capped at 6)
    let mut google_sess = dummy_session(Provider::Google, "conv-8844aa22-full-uuid", "parrots");
    google_sess.model = "Gemini 4 Neon (High) + Nano Banana".into();
    google_sess.branch = Some("feat/moncada-trees".into());
    google_sess.last_message = "Generated stylized Mediterranean pine lookdev references.".into();
    google_sess.images = (1..=7)
        .map(|i| PathBuf::from(format!(r"D:\code\parrots\lookdev\tree_{i}.png")))
        .collect();

    let to_claude = build_handoff_prompt(
        &google_sess,
        "  Implement the instanced foliage shader matching tree_1.png.  ",
    );
    assert!(to_claude.contains(
        "[Hearth Handoff from Google (Antigravity) (Gemini 4 Neon (High) + Nano Banana) | repo: parrots | session: conv-884 | state:"
    ));
    assert!(to_claude.contains("Session ID: conv-8844aa22-full-uuid (resume: `agy -r conv-8844aa22-full-uuid`)"));
    assert!(to_claude.contains("Branch: feat/moncada-trees"));
    assert!(to_claude.contains("Generated stylized Mediterranean pine lookdev references."));
    assert!(to_claude.contains(r"tree_1.png"));
    assert!(to_claude.contains(r"tree_6.png"));
    assert!(!to_claude.contains(r"tree_7.png"), "handoff should cap images at 6");
    assert!(to_claude.ends_with("Task for you:\nImplement the instanced foliage shader matching tree_1.png."));

    // Anthropic -> Google with branch, output, and single PNG
    let mut claude_sess = dummy_session(Provider::Anthropic, "cl-99887766-uuid", "hyperpane-engine");
    claude_sess.model = "claude-opus-4-6".into();
    claude_sess.branch = Some("sky-atmosphere".into());
    claude_sess.last_message = "Wired transmittance LUT and captured debug screenshot.".into();
    claude_sess.images = vec![PathBuf::from(r"D:\code\hyperpane-engine\sky_debug.png")];

    let to_agy = build_handoff_prompt(&claude_sess, "Critique sky horizon contrast and propose LUT tweaks");
    assert!(to_agy.contains(
        "[Hearth Handoff from Anthropic (Claude) (claude-opus-4-6) | repo: hyperpane-engine | session: cl-99887 | state:"
    ));
    assert!(to_agy.contains("Session ID: cl-99887766-uuid (resume: `claude --resume cl-99887766-uuid`)"));
    assert!(to_agy.contains("Branch: sky-atmosphere"));
    assert!(to_agy.contains("Wired transmittance LUT and captured debug screenshot."));
    assert!(to_agy.contains("sky_debug.png"));
    assert!(to_agy.contains("Task for you:\nCritique sky horizon contrast and propose LUT tweaks"));

    // Minimal session without branch, last_message, or images omits optional sections cleanly
    let minimal = dummy_session(Provider::Anthropic, "short", "relay");
    let prompt_min = build_handoff_prompt(&minimal, "Continue");
    assert!(!prompt_min.contains("Branch:"));
    assert!(!prompt_min.contains("Latest output from source session:"));
    assert!(!prompt_min.contains("Referenced / generated image files:"));
    assert!(prompt_min.contains("session: short | state:"));
    assert!(prompt_min.contains("Session ID: short"));
}

// ============================================================================
// 8. Ledger run persistence & cached quota persistence
// ============================================================================

#[test]
fn ledger_run_roundtrip_and_cached_quota_persistence() {
    let tmp = TempDir::new().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("relay"),
        code_roots: Vec::new(),
    };
    let ledger = Ledger::new(paths.clone());

    assert!(ledger.list_runs().is_empty());
    assert!(ledger.read_cached_quota().is_empty());

    let t_old: DateTime<Utc> = "2026-12-11T09:00:00Z".parse().unwrap();
    let t_new: DateTime<Utc> = "2026-12-11T11:30:00Z".parse().unwrap();

    let run_old = LedgerRun {
        run_id: "run-100".into(),
        timestamp: t_old,
        provider: Provider::Google,
        session_id: "conv-aaa".into(),
        repo: "parrots".into(),
        tag: Some("concept".into()),
        model: "Gemini 4 Neon".into(),
        prompt: "Sketch alley lighting".into(),
        response_preview: "Saved alley.png".into(),
        status: "SUCCESS".into(),
        duration_secs: 14.25,
        tokens: TokenUsage {
            input: 1500,
            output: 320,
            thinking: 180,
            cache_read: 600,
            cache_creation: 0,
        },
        images: vec![PathBuf::from(r"D:\code\parrots\alley.png")],
        handoff_from: None,
        boxed: None,
    };

    let run_new = LedgerRun {
        run_id: "run-200".into(),
        timestamp: t_new,
        provider: Provider::Anthropic,
        session_id: "cl-bbb".into(),
        repo: "parrots".into(),
        tag: Some("handoff".into()),
        model: "claude-opus-4-6".into(),
        prompt: "Implement lighting pass".into(),
        response_preview: "Updated shader uniforms".into(),
        status: "SUCCESS".into(),
        duration_secs: 28.7,
        tokens: TokenUsage {
            input: 4200,
            output: 950,
            thinking: 0,
            cache_read: 9000,
            cache_creation: 1200,
        },
        images: Vec::new(),
        handoff_from: Some("conv-aaa".into()),
        boxed: None,
    };

    // Append older first, newer second; also inject a blank & malformed JSONL line to verify resilience
    ledger.append_run(&run_old).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(paths.runs_ledger_path())
        .and_then(|mut f| std::io::Write::write_all(&mut f, b"\n{not-valid-json}\n"))
        .unwrap();
    ledger.append_run(&run_new).unwrap();

    let runs = ledger.list_runs();
    assert_eq!(runs.len(), 2);
    // Sorted newest-first
    assert_eq!(runs[0].run_id, "run-200");
    assert_eq!(runs[0].provider, Provider::Anthropic);
    assert_eq!(runs[0].handoff_from.as_deref(), Some("conv-aaa"));
    assert_eq!(runs[0].tokens.total(), 15_350);

    assert_eq!(runs[1].run_id, "run-100");
    assert_eq!(runs[1].provider, Provider::Google);
    assert_eq!(runs[1].tag.as_deref(), Some("concept"));
    assert_eq!(runs[1].images, vec![PathBuf::from(r"D:\code\parrots\alley.png")]);
    assert_eq!(runs[1].tokens.total(), 2600);

    // Cached quota persistence using real `agy usage --json` format
    let raw_usage = r#"{
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.88,
                                "reset_time": "2026-12-18T16:10:14Z",
                                "description": "Weekly rolling quota"
                            },
                            {
                                "id": "gemini-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.42,
                                "reset_time": "2026-12-11T21:10:14Z"
                            }
                        ]
                    }
                ]
            }
        }
    }"#;
    let parsed: Vec<QuotaBucket> = parse_agy_usage_json(raw_usage).unwrap();
    assert_eq!(parsed.len(), 2);
    ledger.write_cached_quota(&parsed).unwrap();

    let cached = ledger.read_cached_quota();
    assert_eq!(cached.len(), 2);
    assert_eq!(cached[0].id, "gemini-weekly");
    assert_eq!(cached[0].description.as_deref(), Some("Weekly rolling quota"));
    assert!((cached[1].remaining_fraction - 0.42).abs() < 1e-6);

    // Verify build_snapshot exposes persisted runs and cached quota
    let snap = build_snapshot(&paths);
    assert_eq!(snap.ledger_runs.len(), 2);
    assert_eq!(snap.quota.len(), 2);
    assert_eq!(snap.quota[0].provider, Provider::Google);
}
