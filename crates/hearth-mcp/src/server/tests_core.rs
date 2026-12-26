use super::tests::{call_tool, setup_fixture};
use chrono::{Duration, Utc};
use hearth_core::HearthPaths;
use serde_json::json;
use std::fs;

fn seed_claude_session(paths: &HearthPaths, repo: &str, session_id: &str) {
    let repo_dir = paths.code_roots[0].join(repo);
    fs::create_dir_all(repo_dir.join(".git")).unwrap();
    let claude_proj = paths
        .claude_projects_dir
        .join(format!("D--code-{repo}"));
    fs::create_dir_all(&claude_proj).unwrap();

    let now = Utc::now();
    let t0 = (now - Duration::seconds(30)).to_rfc3339();
    let t1 = (now - Duration::seconds(4)).to_rfc3339();
    let cwd_escaped = repo_dir.to_string_lossy().replace('\\', "\\\\");
    let lines = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{session_id}\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Audit {repo} module\"}}}}\n\
         {{\"type\":\"assistant\",\"sessionId\":\"{session_id}\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"main\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Read\"}}],\"usage\":{{\"input_tokens\":2000,\"output_tokens\":400,\"cache_read_input_tokens\":1000}}}}}}\n"
    );
    fs::write(claude_proj.join(format!("{session_id}.jsonl")), lines).unwrap();
}

#[test]
fn hearth_status_reports_sessions_quota_claims_and_lock() {
    let fix = setup_fixture();
    let (text, is_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": "parrots" }));
    assert!(!is_err, "unexpected error: {text}");
    assert!(text.contains("Google 0/1 active"));
    assert!(text.contains("Anthropic 1/1 active"));
    assert!(text.contains("Build lock: FREE"));
    assert!(text.contains("72% remaining"));
    assert!(text.contains("parrots"));
    assert!(text.contains("agy-1111"));
    assert!(text.contains("cl-9999-"));
}

#[test]
fn hearth_claim_detects_overlaps_and_unclaim_clears() {
    let fix = setup_fixture();

    let (t1, err1) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world",
            "provider": "anthropic",
            "purpose": "foliage wind",
            "session_id": "cl-9999-zzzz"
        }),
    );
    assert!(!err1, "{t1}");
    assert!(t1.contains("Claim registered:"));
    assert!(!t1.contains("OVERLAP WARNING"));

    // Extract first claim ID (`clm-...`)
    let first_id = t1
        .split("Claim registered: ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap()
        .to_string();

    // Ensure distinct timestamp millisecond for second claim ID
    std::thread::sleep(std::time::Duration::from_millis(3));

    let (t2, err2) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world/src/trees.rs",
            "provider": "google",
            "purpose": "tree meshes"
        }),
    );
    assert!(!err2, "{t2}");
    assert!(t2.contains("OVERLAP WARNING"));
    assert!(t2.contains("crates/world"));
    assert!(t2.contains("crates/world/src/trees.rs"));

    let (list_text, list_err) =
        call_tool(&fix.paths, "hearth_claims", json!({ "repo": "parrots" }));
    assert!(!list_err);
    assert!(list_text.contains("Active claims (2)"));
    assert!(list_text.contains("OVERLAP WARNINGS (1)"));

    let (unclaim_text, unclaim_err) = call_tool(
        &fix.paths,
        "hearth_unclaim",
        json!({ "claim_id": first_id }),
    );
    assert!(!unclaim_err, "{unclaim_text}");
    assert!(unclaim_text.contains("Released claim"));

    let (after_text, _) = call_tool(&fix.paths, "hearth_claims", json!({}));
    assert!(after_text.contains("Active claims (1)"));
    assert!(!after_text.contains("OVERLAP WARNINGS"));
}

#[test]
fn hearth_claim_validates_required_fields_provider_and_aliases() {
    let fix = setup_fixture();

    // Invalid provider
    let (msg, err) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "src",
            "provider": "bedrock",
            "purpose": "test"
        }),
    );
    assert!(err);
    assert!(msg.contains("Invalid provider"));

    // Empty / whitespace-only repo
    let (msg, err) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "   ",
            "area": "src",
            "provider": "google",
            "purpose": "test"
        }),
    );
    assert!(err);
    assert!(msg.contains("'repo'"));

    // Missing each required field
    for (missing_key, payload) in [
        (
            "repo",
            json!({ "area": "src", "provider": "google", "purpose": "p" }),
        ),
        (
            "area",
            json!({ "repo": "parrots", "provider": "google", "purpose": "p" }),
        ),
        (
            "provider",
            json!({ "repo": "parrots", "area": "src", "purpose": "p" }),
        ),
        (
            "purpose",
            json!({ "repo": "parrots", "area": "src", "provider": "google" }),
        ),
    ] {
        let (msg, err) = call_tool(&fix.paths, "hearth_claim", payload);
        assert!(err, "expected error when missing {missing_key}");
        assert!(
            msg.contains(missing_key),
            "expected error '{msg}' to mention '{missing_key}'"
        );
    }

    // Non-string session_id
    let (msg, err) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "src/a",
            "provider": "google",
            "purpose": "p",
            "session_id": 12345
        }),
    );
    assert!(err);
    assert!(msg.contains("'session_id'"));

    // Provider aliases (`agy`, `claude`) succeed
    let (t_agy, e_agy) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/render",
            "provider": "agy",
            "purpose": "lighting pass"
        }),
    );
    assert!(!e_agy, "{t_agy}");
    assert!(t_agy.contains("provider: GOOGLE"));

    std::thread::sleep(std::time::Duration::from_millis(3));
    let (t_cl, e_cl) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/audio",
            "provider": "claude",
            "purpose": "ambient bird calls"
        }),
    );
    assert!(!e_cl, "{t_cl}");
    assert!(t_cl.contains("provider: ANTHROPIC"));

    for (slug, area, expected_tag) in [
        ("opencode", "crates/oc", "OPENCODE"),
        ("oc", "crates/oc2", "OPENCODE"),
        ("openrouter", "crates/or", "OPENROUTER"),
        ("or", "crates/or2", "OPENROUTER"),
        ("mistral", "crates/mi", "MISTRAL"),
        ("groq", "crates/gq", "GROQ"),
        ("google-api", "crates/ga", "GEMINI API"),
        ("vercel", "crates/ve", "VERCEL"),
        ("aistudio", "crates/as", "GEMINI API"),
    ] {
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (txt, err) = call_tool(
            &fix.paths,
            "hearth_claim",
            json!({
                "repo": "parrots",
                "area": area,
                "provider": slug,
                "purpose": "multi-provider check"
            }),
        );
        assert!(!err, "provider '{slug}' failed: {txt}");
        assert!(
            txt.contains(&format!("provider: {expected_tag}")),
            "expected '{expected_tag}' for '{slug}', got: {txt}"
        );
    }
}

#[test]
fn hearth_unclaim_handles_nonexistent_empty_and_refuses_prefix_ids() {
    let fix = setup_fixture();

    // Nonexistent claim ID returns clean error result without crashing
    let (missing, missing_err) = call_tool(
        &fix.paths,
        "hearth_unclaim",
        json!({ "claim_id": "clm-does-not-exist" }),
    );
    assert!(missing_err);
    assert!(missing.contains("No active claim matching 'clm-does-not-exist'"));

    // Empty / missing claim_id
    let (empty, empty_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": "  " }));
    assert!(empty_err);
    assert!(empty.contains("'claim_id'"));

    // Register a claim: a prefix of its id releases nothing, only the exact id does
    let (reg, reg_err) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "src/sky.rs",
            "provider": "google",
            "purpose": "clouds"
        }),
    );
    assert!(!reg_err, "{reg}");
    let full_id = reg
        .split("Claim registered: ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .expect("claim id");
    let prefix = &full_id[..full_id.len().min(6)];

    let (by_prefix, prefix_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": prefix }));
    assert!(prefix_err, "{by_prefix}");
    assert!(by_prefix.contains("No active claim matching"));
    let (by_clm, clm_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": "clm-" }));
    assert!(clm_err, "`clm-` must not remove every claim: {by_clm}");

    let (rel, rel_err) = call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": full_id }));
    assert!(!rel_err, "{rel}");
    assert!(rel.contains("Released claim"));

    // Releasing again cleanly reports not found
    let (again, again_err) =
        call_tool(&fix.paths, "hearth_unclaim", json!({ "claim_id": full_id }));
    assert!(again_err);
    assert!(again.contains("No active claim matching"));
}

#[test]
fn hearth_claims_supports_repo_filter_unfiltered_and_overlaps() {
    let fix = setup_fixture();

    // Empty state: unfiltered vs repo-filtered
    let (empty_all, err_all) = call_tool(&fix.paths, "hearth_claims", json!({}));
    assert!(!err_all);
    assert_eq!(empty_all, "No active claims.");

    let (empty_repo, err_repo) =
        call_tool(&fix.paths, "hearth_claims", json!({ "repo": "parrots" }));
    assert!(!err_repo);
    assert_eq!(empty_repo, "No active claims for repo 'parrots'.");

    // Invalid repo argument type
    let (bad_repo, bad_err) = call_tool(&fix.paths, "hearth_claims", json!({ "repo": 42 }));
    assert!(bad_err);
    assert!(bad_repo.contains("'repo'"));

    // Seed two overlapping claims in `parrots` and one unrelated claim in `lore`
    let (_, e1) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world",
            "provider": "anthropic",
            "purpose": "terrain",
            "session_id": "cl-9999-zzzz"
        }),
    );
    assert!(!e1);
    std::thread::sleep(std::time::Duration::from_millis(3));
    let (_, e2) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world/foliage.rs",
            "provider": "google",
            "purpose": "canopy"
        }),
    );
    assert!(!e2);
    std::thread::sleep(std::time::Duration::from_millis(3));
    let (_, e3) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "lore",
            "area": "server/search",
            "provider": "anthropic",
            "purpose": "ranking tweak"
        }),
    );
    assert!(!e3);

    // Unfiltered returns all 3 claims plus the 1 overlap warning
    let (all_text, all_err) = call_tool(&fix.paths, "hearth_claims", json!({}));
    assert!(!all_err);
    assert!(all_text.contains("Active claims (3):"));
    assert!(all_text.contains("[session cl-9999-zzzz]"));
    assert!(all_text.contains("lore 'server/search'"));
    assert!(all_text.contains("OVERLAP WARNINGS (1):"));

    // Case-insensitive repo filter for `parrots` excludes `lore` and retains overlap
    let (parrots_text, parrots_err) =
        call_tool(&fix.paths, "hearth_claims", json!({ "repo": "PARROTS" }));
    assert!(!parrots_err);
    assert!(parrots_text.contains("Active claims (2):"));
    assert!(parrots_text.contains("OVERLAP WARNINGS (1):"));
    assert!(!parrots_text.contains("lore"));

    // Repo filter for `lore` shows 1 claim and no overlap warnings
    let (lore_text, lore_err) =
        call_tool(&fix.paths, "hearth_claims", json!({ "repo": "lore" }));
    assert!(!lore_err);
    assert!(lore_text.contains("Active claims (1):"));
    assert!(lore_text.contains("server/search"));
    assert!(!lore_text.contains("OVERLAP WARNINGS"));
    assert!(!lore_text.contains("parrots"));
}

#[test]
fn hearth_status_shows_filtered_vs_unfiltered_with_lock_and_claims() {
    let fix = setup_fixture();
    seed_claude_session(&fix.paths, "lore", "cl-8888-lore");

    // Acquire active build lock with current live PID so it is not expired
    let pid = std::process::id();
    let (_, lock_err) = call_tool(
        &fix.paths,
        "hearth_lock_acquire",
        json!({
            "repo": "parrots",
            "command": "cargo clippy --all",
            "holder": "worker-alpha",
            "provider": "anthropic",
            "pid": pid
        }),
    );
    assert!(!lock_err);

    // Add overlapping claims in `parrots` and a claim in `lore`
    let (_, c1) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world",
            "provider": "anthropic",
            "purpose": "wind"
        }),
    );
    assert!(!c1);
    std::thread::sleep(std::time::Duration::from_millis(3));
    let (_, c2) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "parrots",
            "area": "crates/world/trees.rs",
            "provider": "google",
            "purpose": "bark"
        }),
    );
    assert!(!c2);
    std::thread::sleep(std::time::Duration::from_millis(3));
    let (_, c3) = call_tool(
        &fix.paths,
        "hearth_claim",
        json!({
            "repo": "lore",
            "area": "app/src",
            "provider": "google",
            "purpose": "ui polish"
        }),
    );
    assert!(!c3);

    // Unfiltered status shows both repos, held build lock, all 3 claims, and overlap warning
    let (unfiltered, u_err) = call_tool(&fix.paths, "hearth_status", json!({}));
    assert!(!u_err, "{unfiltered}");
    assert!(unfiltered.starts_with("Hearth Status\n"));
    assert!(unfiltered.contains("Build lock: HELD by worker-alpha (ANTHROPIC) on parrots"));
    assert!(unfiltered.contains("cargo clippy --all"));
    assert!(unfiltered.contains("* parrots "));
    assert!(unfiltered.contains("* lore "));
    assert!(unfiltered.contains("Claims (3):"));
    assert!(unfiltered.contains("OVERLAP WARNINGS (1):"));

    // Filtered by `lore` shows only lore sessions & claim, no parrots overlap
    let (lore_only, l_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": "lore" }));
    assert!(!l_err, "{lore_only}");
    assert!(lore_only.starts_with("Hearth Status (repo: lore)\n"));
    assert!(lore_only.contains("Build lock: HELD by worker-alpha"));
    assert!(lore_only.contains("* lore "));
    assert!(!lore_only.contains("* parrots "));
    assert!(lore_only.contains("Claims (1):"));
    assert!(lore_only.contains("app/src"));
    assert!(!lore_only.contains("OVERLAP WARNINGS"));

    // Filtered by unknown repo shows empty repos & claims
    let (none_text, n_err) =
        call_tool(&fix.paths, "hearth_status", json!({ "repo": "ghost-repo" }));
    assert!(!n_err, "{none_text}");
    assert!(none_text.contains("Repos: none with active sessions or claims."));
    assert!(none_text.contains("Claims: none"));

    // Non-string repo argument returns tool error
    let (bad_text, bad_err) = call_tool(&fix.paths, "hearth_status", json!({ "repo": true }));
    assert!(bad_err);
    assert!(bad_text.contains("'repo'"));
}

#[test]
fn hearth_status_names_every_project_but_describes_only_the_first_ones() {
    let fix = setup_fixture();
    for i in 0..16 {
        seed_claude_session(&fix.paths, &format!("tide{i:02}"), &format!("cl-tide-{i:02}"));
    }
    for i in 0..5 {
        seed_claude_session(&fix.paths, "tide00", &format!("cl-more-{i:02}"));
    }
    let (all, is_err) = call_tool(&fix.paths, "hearth_status", json!({}));
    assert!(!is_err, "{all}");
    assert_eq!(all.lines().filter(|l| l.starts_with("* ")).count(), 12, "{all}");
    let rest = all.lines().find(|l| l.starts_with("... and ")).expect("the others in one line");
    assert!(rest.ends_with("Name one with 'repo'."), "{rest}");
    for i in 0..16 {
        assert!(all.contains(&format!("tide{i:02}")), "tide{i:02} is left out: {all}");
    }
    let (one, _) = call_tool(&fix.paths, "hearth_status", json!({ "repo": "tide00" }));
    assert_eq!(one.matches("cl-more-").count(), 5, "asked about one, all of it: {one}");
}

#[test]
fn hearth_artifacts_reads_the_index_with_the_same_json_as_the_cli() {
    let fix = setup_fixture();
    let (empty, is_err) = call_tool(&fix.paths, "hearth_artifacts", json!({}));
    assert!(!is_err, "{empty}");
    assert!(empty.contains("\"count\":0"), "{empty}");

    // A stored session mentions a spec; one index pass picks it up.
    let spec = fix.paths.code_roots[0].join("parrots").join("wind-spec.html");
    fs::write(&spec, "<title>Wind spec</title>").unwrap();
    let mut snap = hearth_core::build_snapshot(&fix.paths);
    let mut s = snap.all_sessions[0].clone();
    s.id = "mcp-art-1".into();
    // And a plan in a private project.
    let vault = fix.paths.code_roots[0].join("vault");
    fs::create_dir_all(&vault).unwrap();
    let hidden = vault.join("wind-plan.md");
    fs::write(&hidden, "# Wind plan, private").unwrap();
    let mut cfg = hearth_core::HearthConfig::load(&fix.paths);
    cfg.machine.projects.push(hearth_core::machine::MachineProject {
        path: vault.to_string_lossy().to_string(),
        private: true,
        ..Default::default()
    });
    cfg.save(&fix.paths).unwrap();
    s.last_message = format!("Wrote {}\n{}", spec.display(), hidden.display());
    s.recent_messages.clear();
    snap.all_sessions.push(s);
    hearth_core::HearthDb::open(&fix.paths).unwrap().sync_snapshot(&snap, &Default::default()).unwrap();
    hearth_core::reindex_artifacts(&fix.paths, true).unwrap();

    let args = json!({ "session": "mcp-art-1", "search": "wind" });
    let (text, is_err) = call_tool(&fix.paths, "hearth_artifacts", args);
    assert!(!is_err, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["artifacts"][0]["kind"], "html");
    assert_eq!(v["artifacts"][0]["title"], "Wind spec");
    assert!(!text.contains("vault") && !text.contains('\n'), "no private rows, compact: {text}");
    let q = hearth_core::ArtifactQuery {
        session: Some("mcp-art-1".into()),
        search: Some("wind".into()),
        limit: 100,
        exclude_private: true,
        ..Default::default()
    };
    assert_eq!(text, hearth_core::artifacts_json(&fix.paths, &q, false).unwrap(), "one shared function");
    // The user's own view (the CLI's query) still shows the private row, titled by its file name.
    let mine = hearth_core::ArtifactQuery { exclude_private: false, ..q };
    let v: serde_json::Value = serde_json::from_str(&hearth_core::artifacts_json(&fix.paths, &mine, true).unwrap()).unwrap();
    assert_eq!(v["count"], 2);
    assert!(v["artifacts"].as_array().unwrap().iter().any(|a| a["private"] == true && a["title"] == "wind-plan.md"));

    let (bad, is_err) = call_tool(&fix.paths, "hearth_artifacts", json!({ "limit": "ten" }));
    assert!(is_err && bad.contains("'limit'"), "{bad}");
    let (bad, is_err) = call_tool(&fix.paths, "hearth_artifacts", json!({ "project": 3 }));
    assert!(is_err && bad.contains("'project'"), "{bad}");
}
