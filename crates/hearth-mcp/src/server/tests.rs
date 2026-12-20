use super::handle_request;
use chrono::{Duration, Utc};
use hearth_core::{HearthPaths, Ledger, Provider, QuotaBucket};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

pub(super) struct TestFixture {
    _tmp: TempDir,
    pub(super) paths: HearthPaths,
    pub(super) image_path: PathBuf,
}

pub(super) fn setup_fixture() -> TestFixture {
    // Not `TempDir::new()`: the artifacts index refuses files under dot-folders such as `.tmpXXXX`.
    let tmp = tempfile::Builder::new().prefix("hearth-mcp-").tempdir().unwrap();
    let root = tmp.path();

    let parrots = root.join("code").join("parrots");
    fs::create_dir_all(parrots.join(".git")).unwrap();
    let image_path = parrots.join("hero_tree.png");
    fs::write(&image_path, b"\x89PNG\r\n\x1a\n").unwrap();

    let now = Utc::now();
    let t0 = (now - Duration::seconds(40)).to_rfc3339();
    let t1 = (now - Duration::seconds(5)).to_rfc3339();

    // Fake Antigravity (Google) session with generated PNG
    let agy_logs = root
        .join("agy")
        .join("agy-1111-aaaa")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let img_escaped = image_path.to_string_lossy().replace('\\', "\\\\");
    let agy_lines = format!(
        "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nGenerate hero_tree concept for parrots\\n</USER_REQUEST>\"}}\n\
         {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1000,\"cache_read_tokens\":200,\"output_tokens\":300,\"content\":\"Saved {img_escaped}\"}}\n"
    );
    fs::write(agy_logs.join("transcript.jsonl"), agy_lines).unwrap();

    // Fake Claude (Anthropic) session
    let claude_proj = root.join("claude").join("D--code-parrots");
    fs::create_dir_all(&claude_proj).unwrap();
    let cwd_escaped = parrots.to_string_lossy().replace('\\', "\\\\");
    let claude_lines = format!(
        "{{\"type\":\"user\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire foliage wind shader\"}}}}\n\
         {{\"type\":\"assistant\",\"sessionId\":\"cl-9999-zzzz\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":4000,\"output_tokens\":600,\"cache_read_input_tokens\":10000}}}}}}\n"
    );
    fs::write(claude_proj.join("cl-9999-zzzz.jsonl"), claude_lines).unwrap();

    let paths = HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("relay"),
        code_roots: vec![root.join("code")],
    };

    // Seed cached quota
    let ledger = Ledger::new(paths.clone());
    ledger
        .write_cached_quota(&[QuotaBucket {
            provider: Provider::Google,
            group: "Gemini Models".into(),
            id: "gemini-5h".into(),
            name: "Five Hour Limit".into(),
            window: "5h".into(),
            remaining_fraction: 0.72,
            reset_time: Some(now + Duration::hours(2)),
            description: None,
        }])
        .unwrap();

    TestFixture {
        _tmp: tmp,
        paths,
        image_path,
    }
}

pub(super) fn call_tool(paths: &HearthPaths, name: &str, arguments: Value) -> (String, bool) {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 42,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments
        }
    });
    let resp = handle_request(paths, req).expect("tools/call must return a response");
    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], 42);
    let result = &resp["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .expect("text content")
        .to_string();
    let is_error = result["isError"].as_bool().expect("isError bool");
    (text, is_error)
}

fn seed_agy_session_with_images(
    paths: &HearthPaths,
    repo: &str,
    session_id: &str,
    file_names: &[&str],
) -> Vec<PathBuf> {
    let repo_dir = paths.code_roots[0].join(repo);
    fs::create_dir_all(repo_dir.join(".git")).unwrap();

    let mut img_paths = Vec::new();
    for name in file_names {
        let p = repo_dir.join(name);
        let bytes: &[u8] = if name.ends_with(".jpg") || name.ends_with(".jpeg") {
            b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xd9"
        } else {
            b"\x89PNG\r\n\x1a\n"
        };
        fs::write(&p, bytes).unwrap();
        img_paths.push(p);
    }

    let now = Utc::now();
    let t0 = (now - Duration::seconds(25)).to_rfc3339();
    let t1 = (now - Duration::seconds(3)).to_rfc3339();
    let logs_dir = paths
        .agy_brain_dir
        .join(session_id)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&logs_dir).unwrap();

    let joined_imgs = img_paths
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "\\\\"))
        .collect::<Vec<_>>()
        .join(", ");
    let agy_lines = format!(
        "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nRender lookdev assets for {repo}\\n</USER_REQUEST>\"}}\n\
         {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":500,\"cache_read_tokens\":100,\"output_tokens\":200,\"content\":\"Saved {joined_imgs}\"}}\n"
    );
    fs::write(logs_dir.join("transcript.jsonl"), agy_lines).unwrap();
    img_paths
}

#[test]
fn hearth_lock_acquire_conflict_status_and_release() {
    let fix = setup_fixture();

    let (s0, e0) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
    assert!(!e0);
    assert!(s0.contains("FREE"));

    let (acq1, e1) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({
            "repo": "parrots",
            "command": "cargo test",
            "holder": "claude-worker",
            "provider": "anthropic"
        }),
    );
    assert!(!e1, "{acq1}");
    assert!(acq1.contains("ACQUIRED"));
    assert!(acq1.contains("claude-worker"));

    let (s1, e_s1) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
    assert!(!e_s1);
    assert!(s1.contains("HELD by claude-worker"));
    assert!(s1.contains("cargo test"));

    // Second acquire conflicts
    let (acq2, e2) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({
            "repo": "lore",
            "command": "forge test",
            "provider": "google"
        }),
    );
    assert!(e2, "expected lock conflict error");
    assert!(acq2.contains("CONFLICT"));
    assert!(acq2.contains("claude-worker"));

    // Release frees lock
    let (rel, e_rel) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
    assert!(!e_rel);
    assert!(rel.contains("RELEASED"));

    let (s2, _) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
    assert!(s2.contains("FREE"));
}

#[test]
fn hearth_lock_release_leaves_a_lock_this_server_did_not_take() {
    let fix = setup_fixture();
    // Taken from Cosmin's shell (or another agent's server), not through this one.
    Ledger::new(fix.paths.clone())
        .acquire_build_lock("cosmin", None, "hearth", "cargo build", 0)
        .unwrap();
    let (rel, rel_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
    assert!(rel_err, "{rel}");
    assert!(rel.contains("held by cosmin") && rel.contains("not by this session"), "{rel}");
    let (status, _) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
    assert!(status.contains("HELD by cosmin"), "{status}");
}

#[test]
fn hearth_handoff_context_carries_session_output_and_png_paths() {
    let fix = setup_fixture();
    let (text, is_err) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({
            "session_id": "agy-1111",
            "instruction": "Implement this tree silhouette in WGSL"
        }),
    );
    assert!(!is_err, "{text}");
    assert!(text.contains("Google (Antigravity)"));
    assert!(text.contains("hero_tree.png"));
    assert!(text.contains("Implement this tree silhouette in WGSL"));

    let (missing, missing_err) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({
            "session_id": "does-not-exist",
            "instruction": "noop"
        }),
    );
    assert!(missing_err);
    assert!(missing.contains("not found"));
}

#[test]
fn hearth_gallery_lists_pngs_with_repo_filter_and_limit() {
    let fix = setup_fixture();
    let (text, is_err) = call_tool(
        &fix.paths,
        "hearth_gallery",
        json!({ "repo": "parrots", "limit": 5 }),
    );
    assert!(!is_err, "{text}");
    assert!(text.contains("hero_tree.png"));
    assert!(text.contains(&fix.image_path.display().to_string()));

    let (empty, empty_err) = call_tool(
        &fix.paths,
        "hearth_gallery",
        json!({ "repo": "other-repo" }),
    );
    assert!(!empty_err);
    assert!(empty.contains("No gallery images found"));
}

#[test]
fn hearth_lock_lifecycle_with_custom_holder_provider_explicit_pid_and_free_release() {
    let fix = setup_fixture();
    let live_pid = std::process::id();

    // Releasing when already free succeeds cleanly without error
    let (rel_free, rel_free_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
    assert!(!rel_free_err, "{rel_free}");
    assert!(rel_free.contains("already free"));

    // Acquire with custom holder, provider, and explicit live PID
    let (acq, acq_err) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({
            "repo": "hearth",
            "command": "cargo test --workspace",
            "holder": "ci-builder",
            "provider": "google",
            "pid": live_pid
        }),
    );
    assert!(!acq_err, "{acq}");
    assert!(acq.contains("Build lock ACQUIRED by ci-builder (GOOGLE)"));
    assert!(acq.contains("repo: hearth"));
    assert!(acq.contains("command: 'cargo test --workspace'"));
    assert!(acq.contains(&format!("pid: {live_pid}")));

    // Status reflects held lock with custom holder, provider, and PID
    let (status, status_err) = call_tool(&fix.paths, "hearth_lock_status", json!({}));
    assert!(!status_err, "{status}");
    assert!(status.contains("Build lock is HELD by ci-builder (GOOGLE)"));
    assert!(status.contains(&format!("pid: {live_pid}")));

    // Second acquire rejects with conflict naming original holder and PID
    let (conflict, conflict_err) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({
            "repo": "lore",
            "command": "forge test",
            "holder": "other-agent",
            "provider": "anthropic",
            "pid": 0
        }),
    );
    assert!(conflict_err);
    assert!(conflict.contains("Build lock CONFLICT"));
    assert!(conflict.contains("ci-builder (GOOGLE)"));
    assert!(conflict.contains(&format!("pid: {live_pid}")));

    // Release when held succeeds
    let (rel_held, rel_held_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
    assert!(!rel_held_err, "{rel_held}");
    assert!(rel_held.contains("RELEASED"));

    // Release again reports already free
    let (rel_again, rel_again_err) = call_tool(&fix.paths, "hearth_lock_release", json!({}));
    assert!(!rel_again_err, "{rel_again}");
    assert!(rel_again.contains("already free"));
}

#[test]
fn hearth_lock_acquire_validates_arguments_and_default_holder() {
    let fix = setup_fixture();

    // Missing repo / empty command / invalid provider / bad pid / bad holder
    let cases = [
        json!({ "command": "cargo test" }),
        json!({ "repo": "hearth", "command": "   " }),
        json!({ "repo": "hearth", "command": "cargo test", "provider": "invalid" }),
        json!({ "repo": "hearth", "command": "cargo test", "pid": -1 }),
        json!({ "repo": "hearth", "command": "cargo test", "pid": "not-a-pid" }),
        json!({ "repo": "hearth", "command": "cargo test", "pid": 5_000_000_000u64 }),
        json!({ "repo": "hearth", "command": "cargo test", "holder": 123 }),
    ];
    for args in cases {
        let (msg, is_err) = call_tool(&fix.paths, "hearth_lock_acquire", args.clone());
        assert!(is_err, "expected validation error for {args}, got: {msg}");
    }

    // Default holder with no provider -> "mcp-client" (NONE) and pid 0
    let (t1, e1) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({ "repo": "hearth", "command": "cargo check" }),
    );
    assert!(!e1, "{t1}");
    assert!(t1.contains("by mcp-client (NONE)"));
    assert!(t1.contains("pid: 0"));
    call_tool(&fix.paths, "hearth_lock_release", json!({}));

    // Default holder with provider -> provider CLI name ("claude")
    let (t2, e2) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({ "repo": "hearth", "command": "cargo check", "provider": "anthropic" }),
    );
    assert!(!e2, "{t2}");
    assert!(t2.contains("by claude (ANTHROPIC)"));
}

#[test]
fn hearth_gallery_handles_limit_clamping_validation_and_jpg_plus_png() {
    let fix = setup_fixture();
    let added = seed_agy_session_with_images(
        &fix.paths,
        "parrots",
        "agy-2222-gallery",
        &["canopy_ref.jpg", "foliage_pass.png"],
    );
    assert_eq!(added.len(), 2);

    // Invalid limits: 0, negative, non-integer, and invalid repo type
    let (z_msg, z_err) = call_tool(&fix.paths, "hearth_gallery", json!({ "limit": 0 }));
    assert!(z_err);
    assert!(z_msg.contains("positive integer"));

    let (neg_msg, neg_err) = call_tool(&fix.paths, "hearth_gallery", json!({ "limit": -5 }));
    assert!(neg_err);
    assert!(neg_msg.contains("positive integer"));

    let (str_msg, str_err) =
        call_tool(&fix.paths, "hearth_gallery", json!({ "limit": "many" }));
    assert!(str_err);
    assert!(str_msg.contains("must be an integer"));

    let (bad_repo, bad_repo_err) =
        call_tool(&fix.paths, "hearth_gallery", json!({ "repo": 999 }));
    assert!(bad_repo_err);
    assert!(bad_repo.contains("'repo'"));

    // Large limit (9999) clamps cleanly to max 100 and returns all .png + .jpg items
    let (all_imgs, all_err) = call_tool(
        &fix.paths,
        "hearth_gallery",
        json!({ "repo": "parrots", "limit": 9999 }),
    );
    assert!(!all_err, "{all_imgs}");
    assert!(all_imgs.contains("Gallery (3 image(s)):"));
    assert!(all_imgs.contains("hero_tree.png"));
    assert!(all_imgs.contains("canopy_ref.jpg"));
    assert!(all_imgs.contains("foliage_pass.png"));

    // Tight limit=1 caps output to exactly 1 image
    let (one_img, one_err) = call_tool(
        &fix.paths,
        "hearth_gallery",
        json!({ "repo": "parrots", "limit": 1 }),
    );
    assert!(!one_err, "{one_img}");
    assert!(one_img.contains("Gallery (1 image(s)):"));

    // Repo filter with no matches returns clean non-error empty message
    let (none_msg, none_err) = call_tool(
        &fix.paths,
        "hearth_gallery",
        json!({ "repo": "unmatched-repo" }),
    );
    assert!(!none_err, "{none_msg}");
    assert_eq!(none_msg, "No gallery images found for repo 'unmatched-repo'.");
}

#[test]
fn hearth_handoff_context_matches_prefix_and_full_id_with_png_and_jpg() {
    let fix = setup_fixture();
    let full_session_id = "agy-3333-cccc-dddd";
    let short_prefix = "agy-3333";
    let imgs = seed_agy_session_with_images(
        &fix.paths,
        "parrots",
        full_session_id,
        &["render_day.png", "render_dusk.jpg"],
    );

    // Match by 8-char short prefix
    let (by_prefix, prefix_err) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({
            "session_id": short_prefix,
            "instruction": "Compare day PNG and dusk JPG lighting"
        }),
    );
    assert!(!prefix_err, "{by_prefix}");
    assert!(by_prefix.contains("Google (Antigravity)"));
    assert!(by_prefix.contains("render_day.png"));
    assert!(by_prefix.contains("render_dusk.jpg"));
    assert!(by_prefix.contains(&imgs[0].display().to_string()));
    assert!(by_prefix.contains(&imgs[1].display().to_string()));
    assert!(by_prefix.contains("Compare day PNG and dusk JPG lighting"));

    // Match by full session ID produces the same handoff prompt
    let (by_full, full_err) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({
            "session_id": full_session_id,
            "instruction": "Compare day PNG and dusk JPG lighting"
        }),
    );
    assert!(!full_err, "{by_full}");
    assert_eq!(by_prefix, by_full);

    // Missing required arguments
    let (m1, e1) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({ "instruction": "only instruction" }),
    );
    assert!(e1);
    assert!(m1.contains("'session_id'"));

    let (m2, e2) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({ "session_id": short_prefix, "instruction": "   " }),
    );
    assert!(e2);
    assert!(m2.contains("'instruction'"));

    // Nonexistent ID includes recent sessions hint
    let (miss, miss_err) = call_tool(
        &fix.paths,
        "hearth_handoff_context",
        json!({ "session_id": "unknown-999", "instruction": "noop" }),
    );
    assert!(miss_err);
    assert!(miss.contains("not found"));
    assert!(miss.contains("Recent sessions:"));
}
