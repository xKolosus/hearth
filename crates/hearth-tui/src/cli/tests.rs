use super::{execute_with_engine, Cli, CliProvider, Cmd, LockCmd};
use chrono::{Duration, Utc};
use clap::Parser;
use hearth_core::{EnginePaths, HearthEngine, HearthPaths, Provider};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

pub(super) fn test_engine(tmp: &TempDir) -> HearthEngine {
    let root = tmp.path();
    HearthEngine {
        paths: EnginePaths {
            raw: HearthPaths {
                agy_brain_dir: root.join("agy"),
                claude_projects_dir: root.join("claude"),
                hearth_state_dir: root.join("state"),
                code_roots: vec![root.join("code")],
            },
            agy_bin: None,
            claude_bin: None,
        },
    }
}

pub(super) fn seed_dual_provider_fixture(tmp: &TempDir) -> HearthEngine {
    let root = tmp.path();
    let parrots = root.join("code").join("parrots");
    fs::create_dir_all(parrots.join(".git")).unwrap();
    let img = parrots.join("p1_tree.png");
    fs::write(&img, vec![0x89u8; 4096]).unwrap();

    // Fake agy session referencing the PNG artifact
    let agy_logs = root
        .join("agy")
        .join("conv-1111-aaaa")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let now = Utc::now();
    let t0 = (now - Duration::seconds(30)).to_rfc3339();
    let t1 = (now - Duration::seconds(5)).to_rfc3339();
    let img_escaped = img.to_string_lossy().replace('\\', "\\\\");
    let agy_lines = format!(
        "{{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nGenerate p1_tree for parrots\\n</USER_REQUEST>\"}}\n\
         {{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"{t1}\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":1200,\"cache_read_tokens\":400,\"output_tokens\":300,\"content\":\"Saved {img_escaped}\"}}\n"
    );
    fs::write(agy_logs.join("transcript.jsonl"), agy_lines).unwrap();

    // Fake claude session in active tool_use state
    let claude_proj = root.join("claude").join("D--code-parrots");
    fs::create_dir_all(&claude_proj).unwrap();
    let cwd_escaped = parrots.to_string_lossy().replace('\\', "\\\\");
    let claude_lines = format!(
        "{{\"type\":\"user\",\"sessionId\":\"cl-9999-bbbb\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"master\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Wire foliage wind shader\"}}}}\n\
         {{\"type\":\"assistant\",\"sessionId\":\"cl-9999-bbbb\",\"cwd\":\"{cwd_escaped}\",\"gitBranch\":\"master\",\"timestamp\":\"{t1}\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"Edit\"}}],\"usage\":{{\"input_tokens\":5000,\"output_tokens\":800,\"cache_read_input_tokens\":12000}}}}}}\n"
    );
    fs::write(claude_proj.join("cl-9999-bbbb.jsonl"), claude_lines).unwrap();

    test_engine(tmp)
}

pub(super) fn run_cli(engine: &HearthEngine, args: &[&str]) -> Result<String, String> {
    let cli = Cli::try_parse_from(args).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    execute_with_engine(cli, engine.clone(), &mut buf)?;
    Ok(String::from_utf8(buf).expect("utf8 output"))
}

#[test]
fn cli_parses_bare_and_tui_and_demo_flag() {
    use clap::CommandFactory;
    Cli::command().debug_assert();

    let bare = Cli::try_parse_from(["hearth"]).unwrap();
    assert!(!bare.demo);
    assert!(bare.command.is_none());

    let bare_demo = Cli::try_parse_from(["hearth", "--demo"]).unwrap();
    assert!(bare_demo.demo);
    assert!(bare_demo.command.is_none());

    let explicit_tui = Cli::try_parse_from(["hearth", "tui", "--demo"]).unwrap();
    assert!(explicit_tui.demo);
    assert!(matches!(explicit_tui.command, Some(Cmd::Tui)));
}

#[test]
fn cli_parses_status_send_handoff_and_open() {
    // Provider enum aliases
    assert_eq!(Provider::from(CliProvider::Anthropic), Provider::Anthropic);
    assert_eq!(Provider::from(CliProvider::Claude), Provider::Anthropic);
    assert_eq!(Provider::from(CliProvider::Google), Provider::Google);
    assert_eq!(Provider::from(CliProvider::Agy), Provider::Google);

    let status = Cli::try_parse_from([
        "hearth", "status", "--quota", "--json", "--repo", "parrots",
    ])
    .unwrap();
    match status.command.unwrap() {
        Cmd::Status { quota, json, repo } => {
            assert!(quota);
            assert!(json);
            assert_eq!(repo.as_deref(), Some("parrots"));
        }
        other => panic!("unexpected cmd: {other:?}"),
    }

    let send = Cli::try_parse_from([
        "hearth",
        "send",
        "-p",
        "claude",
        "--repo",
        "lore",
        "--cwd",
        "/tmp/lore",
        "-r",
        "sess-1",
        "-m",
        "claude-opus",
        "Audit reranker",
    ])
    .unwrap();
    match send.command.unwrap() {
        Cmd::Send {
            provider,
            repo,
            cwd,
            session,
            model,
            mode,
            prompt,
        } => {
            assert_eq!(mode, None);
            assert_eq!(provider, CliProvider::Claude);
            assert_eq!(repo, "lore");
            assert_eq!(cwd, Some(PathBuf::from("/tmp/lore")));
            assert_eq!(session.as_deref(), Some("sess-1"));
            assert_eq!(model.as_deref(), Some("claude-opus"));
            assert_eq!(prompt, "Audit reranker");
        }
        other => panic!("unexpected cmd: {other:?}"),
    }

    let handoff = Cli::try_parse_from([
        "hearth",
        "handoff",
        "--from",
        "conv-1111",
        "--to",
        "agy",
        "--model",
        "neon",
        "Verify edge cases",
    ])
    .unwrap();
    match handoff.command.unwrap() {
        Cmd::Handoff {
            from,
            to,
            model,
            mode,
            instruction,
        } => {
            assert_eq!(mode, None);
            assert_eq!(from, "conv-1111");
            assert_eq!(to, CliProvider::Agy);
            assert_eq!(model.as_deref(), Some("neon"));
            assert_eq!(instruction, "Verify edge cases");
        }
        other => panic!("unexpected cmd: {other:?}"),
    }

    let open = Cli::try_parse_from(["hearth", "open", "conv-1111"]).unwrap();
    assert!(matches!(open.command, Some(Cmd::Open { id }) if id == "conv-1111"));
}

#[test]
fn agy_sends_and_handoffs_are_boxed_as_a_review_unless_fix_is_asked() {
    use super::{box_for, BoxModeArg};
    use hearth_core::agy_box::BoxMode;
    let mode_of = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command.unwrap() {
        Cmd::Send { provider, mode, .. } | Cmd::Handoff { to: provider, mode, .. } => box_for(provider, mode),
        other => panic!("unexpected cmd: {other:?}"),
    };
    assert_eq!(mode_of(&["hearth", "send", "-p", "agy", "hi"]), Ok(Some(BoxMode::Review)));
    assert_eq!(mode_of(&["hearth", "send", "-p", "google", "--mode", "review", "hi"]), Ok(Some(BoxMode::Review)));
    assert_eq!(mode_of(&["hearth", "send", "-p", "agy", "--mode", "fix", "hi"]), Ok(Some(BoxMode::Fix)));
    assert_eq!(mode_of(&["hearth", "handoff", "--from", "c", "--to", "agy", "x"]), Ok(Some(BoxMode::Review)));
    assert_eq!(mode_of(&["hearth", "handoff", "--from", "c", "--to", "agy", "--mode", "fix", "x"]), Ok(Some(BoxMode::Fix)));
    assert_eq!(mode_of(&["hearth", "send", "-p", "claude", "hi"]), Ok(None), "other providers are not boxed");
    assert!(mode_of(&["hearth", "send", "-p", "claude", "--mode", "fix", "hi"]).unwrap_err().contains("agy runs only"));
    assert!(Cli::try_parse_from(["hearth", "send", "-p", "agy", "--mode", "write", "hi"]).is_err());
    assert_eq!(BoxMode::from(BoxModeArg::Fix), BoxMode::Fix);
}

#[test]
fn a_boxed_send_refuses_a_resume_or_a_mode_on_another_provider_without_running_anything() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);
    let err = run_cli(&engine, &["hearth", "send", "-p", "agy", "-r", "conv-1", "--cwd", ".", "hi"]).unwrap_err();
    assert!(err.contains("never resumes a conversation (-r)"), "{err}");
    let err = run_cli(&engine, &["hearth", "send", "-p", "claude", "--mode", "review", "hi"]).unwrap_err();
    assert!(err.contains("agy runs only"), "{err}");
    // A source that is not a git checkout is refused before agy is started.
    let plain = tmp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let err = run_cli(&engine, &["hearth", "send", "-p", "agy", "--cwd", plain.to_str().unwrap(), "hi"]).unwrap_err();
    assert!(err.contains("not a git checkout"), "{err}");
    assert!(!engine.paths.raw.hearth_state_dir.join("worktrees").exists(), "no worktree was made");
    assert!(!engine.paths.raw.runs_ledger_path().exists(), "and nothing ran");
}

#[test]
fn cli_parses_anvil_and_mailbox_commands() {
    let run = Cli::try_parse_from([
        "hearth", "run", "-k", "test", "--repo", "hearth", "--minutes", "15", "--", "cargo", "test",
        "-p", "hearth-core",
    ])
    .unwrap();
    match run.command.unwrap() {
        Cmd::Run(a) => {
            assert_eq!(a.kind, crate::anvil_cmd::KindArg::Test);
            assert_eq!(a.command, vec!["cargo", "test", "-p", "hearth-core"]);
            assert_eq!(a.minutes, Some(15));
            assert_eq!(a.max_minutes, None);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(Cli::try_parse_from(["hearth", "run"]).is_err(), "a command is required");
    match Cli::try_parse_from(["hearth", "run", "--max-minutes", "15", "--", "cargo", "build"])
        .unwrap()
        .command
    {
        Some(Cmd::Run(a)) => assert_eq!(a.max_minutes, Some(15)),
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        Cli::try_parse_from(["hearth", "run", "--max-minutes", "0", "--", "cargo", "build"])
            .is_err(),
        "a zero cap is refused"
    );
    assert!(
        Cli::try_parse_from(["hearth", "run", "--build-lock", "--", "cargo", "build"]).is_err(),
        "the lock is only held with a cap"
    );
    match Cli::try_parse_from([
        "hearth", "run", "--build-lock", "--max-minutes", "15", "--", "cargo", "build",
    ])
    .unwrap()
    .command
    {
        Some(Cmd::Run(a)) => assert!(a.build_lock && a.max_minutes == Some(15)),
        other => panic!("unexpected {other:?}"),
    }
    match Cli::try_parse_from(["hearth", "run", "--now", "--", "cargo", "bench"]).unwrap().command {
        Some(Cmd::Run(a)) => assert!(a.now && a.ask(1).now, "--now reaches the ask"),
        other => panic!("unexpected {other:?}"),
    }
    match Cli::try_parse_from(["hearth", "run", "--", "cargo", "bench"]).unwrap().command {
        Some(Cmd::Run(a)) => assert!(!a.now && !a.ask(1).now),
        other => panic!("unexpected {other:?}"),
    }
    match Cli::try_parse_from(["hearth", "run", "--wait-minutes", "20", "--", "cargo", "build"]).unwrap().command {
        Some(Cmd::Run(a)) => assert!(a.wait_minutes == Some(20) && !a.no_wait),
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        Cli::try_parse_from(["hearth", "run", "--no-wait", "--wait-minutes", "5", "--", "cargo", "build"]).is_err(),
        "leaving at once and waiting a while do not mix"
    );
    let wait = |args: &[&str]| match Cli::try_parse_from(["hearth", "wait"].iter().chain(args)).map(|c| c.command) {
        Ok(Some(Cmd::Wait(a))) => Some(a),
        Ok(other) => panic!("unexpected {other:?}"),
        Err(_) => None,
    };
    assert!(wait(&["12", "--done"]).is_some_and(|a| a.done && a.slot.is_none()));
    assert!(wait(&["7m", "--slot", "12", "--until", "started", "--session", "c-1"]).is_some());
    assert!(wait(&["--slot", "12"]).is_some(), "a slot alone is enough");
    assert!(wait(&[]).is_none() && wait(&["soon"]).is_none(), "nothing to wait for");
    match Cli::try_parse_from(["hearth", "anvil", "focus", "hearth", "--until", "21:45", "--only", "--why", "the release"])
        .unwrap()
        .command
    {
        Some(Cmd::Anvil { action: Some(crate::anvil_cmd::AnvilCmd::Focus { project, until, only, why }), .. }) => {
            assert_eq!((project.as_str(), until.as_deref(), only), ("hearth", Some("21:45"), true));
            assert_eq!(why.as_deref(), Some("the release"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(Cli::try_parse_from(["hearth", "anvil", "focus", "off"]).is_ok());
    assert!(Cli::try_parse_from(["hearth", "anvil", "focus"]).is_err(), "a project or off");
    assert!(matches!(
        Cli::try_parse_from(["hearth", "anvil", "--json"]).unwrap().command,
        Some(Cmd::Anvil { json: true, action: None })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "serve", "--stop"]).unwrap().command,
        Some(Cmd::Serve { stop: true, external_lock: None })
    ));
    match Cli::try_parse_from([
        "hearth", "msg", "--to", "neon-1", "--from", "c-1", "Anvil", "landed",
    ])
    .unwrap()
    .command
    .unwrap()
    {
        Cmd::Msg { to, from, body, .. } => {
            assert_eq!((to.as_str(), from.as_deref()), ("neon-1", Some("c-1")));
            assert_eq!(body.join(" "), "Anvil landed");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--session", "neon-1", "--peek"]).unwrap().command,
        Some(Cmd::Inbox { peek: true, all: false, wait: false, .. })
    ));
    assert!(matches!(
        Cli::try_parse_from([
            "hearth", "inbox", "--session", "neon-1", "--wait", "--timeout", "600"
        ])
        .unwrap()
        .command,
        Some(Cmd::Inbox { wait: true, timeout: Some(600), .. })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "outbox", "--session", "claude-1"]).unwrap().command,
        Some(Cmd::Outbox { limit: 20, .. })
    ));
}

#[test]
fn cli_parses_the_mail_hooks_flags_names_and_switch() {
    use crate::inbox_hook::HookArg;
    use crate::mail_cmd::{AutoArg, MailCmd};
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--hook=stop"]).unwrap().command,
        Some(Cmd::Inbox { hook: Some(HookArg::Stop), session: None, .. })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--hook", "context"]).unwrap().command,
        Some(Cmd::Inbox { hook: Some(HookArg::Context), .. })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--hook=agy-pre"]).unwrap().command,
        Some(Cmd::Inbox { hook: Some(HookArg::AgyPre), session: None, .. })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--hook", "agy-stop"]).unwrap().command,
        Some(Cmd::Inbox { hook: Some(HookArg::AgyStop), session: None, .. })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "inbox", "--id", "12"]).unwrap().command,
        Some(Cmd::Inbox { id: Some(12), session: None, .. })
    ));
    assert!(Cli::try_parse_from(["hearth", "inbox"]).is_err(), "a session, an id or a hook");
    assert!(Cli::try_parse_from(["hearth", "inbox", "--hook=stop", "--wait"]).is_err());
    match Cli::try_parse_from([
        "hearth", "msg", "--to", "hearth-neon", "--needs", "write", "please", "fix",
    ])
    .unwrap()
    .command
    .unwrap()
    {
        Cmd::Msg { to, needs, body, .. } => {
            assert_eq!(
                (to.as_str(), needs),
                ("hearth-neon", Some(crate::anvil_cmd::NeedsArg::Write))
            );
            assert_eq!(body.join(" "), "please fix");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        Cli::try_parse_from(["hearth", "msg", "--to", "x", "--needs", "deploy", "hi"]).is_err()
    );
    match Cli::try_parse_from(["hearth", "delegate", "--to", "kid", "--from", "boss"]).unwrap().command.unwrap() {
        Cmd::Delegate { to, from, end } => {
            assert_eq!((to.as_str(), from.as_deref(), end), ("kid", Some("boss"), false));
        }
        other => panic!("unexpected {other:?}"),
    }
    match Cli::try_parse_from(["hearth", "delegate", "--end", "--to", "kid"]).unwrap().command.unwrap() {
        Cmd::Delegate { to, from, end } => assert_eq!((to.as_str(), from, end), ("kid", None, true)),
        other => panic!("unexpected {other:?}"),
    }
    assert!(Cli::try_parse_from(["hearth", "delegate", "--to", "kid"]).is_err(), "a lead unless --end");
    assert!(matches!(
        Cli::try_parse_from(["hearth", "mail", "auto", "on"]).unwrap().command,
        Some(Cmd::Mail { action: MailCmd::Auto { switch: AutoArg::On } })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "mail", "auto"]).unwrap().command,
        Some(Cmd::Mail { action: MailCmd::Auto { switch: AutoArg::Status } })
    ));
    assert!(matches!(
        Cli::try_parse_from(["hearth", "mail", "log"]).unwrap().command,
        Some(Cmd::Mail { action: MailCmd::Log { limit: 20, since: None, session: None, json: false } })
    ));
    match Cli::try_parse_from(["hearth", "mail", "log", "--since", "2h", "--session", "s-1", "--limit", "5", "--json"])
        .unwrap()
        .command
    {
        Some(Cmd::Mail { action: MailCmd::Log { limit, since, session, json } }) => {
            assert_eq!((limit, since.as_deref(), session.as_deref(), json), (5, Some("2h"), Some("s-1"), true));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        Cli::try_parse_from(["hearth", "agents", "--json"]).unwrap().command,
        Some(Cmd::Agents { json: true, all: false })
    ));
}

#[test]
fn cli_parses_claim_lock_gallery_and_usage() {
    let claim = Cli::try_parse_from([
        "hearth",
        "claim",
        "parrots",
        "crates/world",
        "-p",
        "anthropic",
        "-m",
        "foliage pass",
    ])
    .unwrap();
    match claim.command.unwrap() {
        Cmd::Claim {
            repo,
            area,
            provider,
            purpose,
            release,
        } => {
            assert_eq!(repo, "parrots");
            assert_eq!(area, "crates/world");
            assert_eq!(provider, CliProvider::Anthropic);
            assert_eq!(purpose, "foliage pass");
            assert!(!release);
        }
        other => panic!("unexpected cmd: {other:?}"),
    }

    let unclaim =
        Cli::try_parse_from(["hearth", "claim", "parrots", "crates/world", "--release"]).unwrap();
    assert!(matches!(
        unclaim.command,
        Some(Cmd::Claim { release: true, .. })
    ));

    let lock_st = Cli::try_parse_from(["hearth", "lock", "status"]).unwrap();
    assert!(matches!(
        lock_st.command,
        Some(Cmd::Lock {
            action: LockCmd::Status
        })
    ));

    let lock_acq = Cli::try_parse_from([
        "hearth",
        "lock",
        "acquire",
        "parrots",
        "-p",
        "claude",
        "cargo test",
    ])
    .unwrap();
    match lock_acq.command.unwrap() {
        Cmd::Lock {
            action:
                LockCmd::Acquire {
                    repo,
                    provider,
                    command,
                },
        } => {
            assert_eq!(repo, "parrots");
            assert_eq!(provider, CliProvider::Claude);
            assert_eq!(command, "cargo test");
        }
        other => panic!("unexpected cmd: {other:?}"),
    }

    let lock_rel = Cli::try_parse_from(["hearth", "lock", "release"]).unwrap();
    assert!(matches!(
        lock_rel.command,
        Some(Cmd::Lock {
            action: LockCmd::Release
        })
    ));

    let gallery = Cli::try_parse_from(["hearth", "gallery", "--repo", "parrots"]).unwrap();
    assert!(matches!(
        gallery.command,
        Some(Cmd::Gallery { repo: Some(r) }) if r == "parrots"
    ));

    let usage = Cli::try_parse_from(["hearth", "usage"]).unwrap();
    assert!(matches!(usage.command, Some(Cmd::Usage)));
}

#[test]
fn cli_parses_all_provider_slugs_and_aliases() {
    let cases = [
        ("google", Provider::Google),
        ("agy", Provider::Google),
        ("anthropic", Provider::Anthropic),
        ("claude", Provider::Anthropic),
        ("opencode", Provider::OpenCode),
        ("oc", Provider::OpenCode),
        ("openrouter", Provider::OpenRouter),
        ("or", Provider::OpenRouter),
        ("mistral", Provider::Mistral),
        ("groq", Provider::Groq),
        ("google-api", Provider::GoogleApi),
        ("google_api", Provider::GoogleApi),
        ("gemini-api", Provider::GoogleApi),
        ("aistudio", Provider::GoogleApi),
        ("vercel", Provider::Vercel),
    ];

    for (slug, expected) in cases {
        assert_eq!(
            super::parse_cli_provider(slug),
            Some(expected),
            "parse_cli_provider failed for {slug}"
        );
        let parsed = Cli::try_parse_from([
            "hearth", "send", "-p", slug, "hello",
        ])
        .unwrap_or_else(|e| panic!("failed to parse --provider {slug}: {e}"));
        match parsed.command.unwrap() {
            Cmd::Send { provider, .. } => assert_eq!(
                Provider::from(provider),
                expected,
                "CliProvider conversion mismatch for {slug}"
            ),
            other => panic!("unexpected cmd: {other:?}"),
        }
    }
    assert_eq!(super::parse_cli_provider("unknown-provider"), None);
    assert!(Cli::try_parse_from(["hearth", "send", "-p", "unknown-provider", "hello"]).is_err());
    // A platform added in Settings, by the id it is stored under.
    let added = Cli::try_parse_from(["hearth", "send", "-p", "api-my-box", "hello"]).unwrap();
    assert!(matches!(added.command, Some(Cmd::Send { provider, .. }) if Provider::from(provider).db_text() == "api-my-box"));
}

#[test]
fn cli_parses_and_runs_providers_subcommand() {
    let human_cmd = Cli::try_parse_from(["hearth", "providers"]).unwrap();
    assert!(matches!(human_cmd.command, Some(Cmd::Providers { json: false })));

    let json_cmd = Cli::try_parse_from(["hearth", "providers", "--json"]).unwrap();
    assert!(matches!(json_cmd.command, Some(Cmd::Providers { json: true })));

    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);

    let human = run_cli(&engine, &["hearth", "providers"]).unwrap();
    assert!(human.contains(&format!("HEARTH PROVIDERS ({})", Provider::ALL.len())));
    for p in Provider::ALL {
        assert!(human.contains(p.label()), "missing label {}", p.label());
        assert!(human.contains(p.cli_name()), "missing slug {}", p.cli_name());
    }
    assert!(human.contains("Subscription CLI"));
    assert!(human.contains("CLI + ACP"));
    assert!(human.contains("Direct SSE API"));

    let json_out = run_cli(&engine, &["hearth", "providers", "--json"]).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json_out).expect("valid providers json");
    let arr = v["providers"].as_array().expect("providers array");
    assert_eq!(arr.len(), Provider::ALL.len());
}

#[test]
fn env_edits_config_and_prints_the_descriptor() {
    let tmp = TempDir::new().unwrap();
    let engine = test_engine(&tmp);
    let repo = tmp.path().join("work").join("Alpha");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let repo_s = repo.to_string_lossy().to_string();

    assert!(run_cli(&engine, &["hearth", "env", "project", "add", "nope-missing"]).is_err());
    let added = run_cli(&engine, &["hearth", "env", "project", "add", &repo_s, "--private", "--same-folder"]).unwrap();
    assert!(added.contains("added Alpha"));
    assert_eq!(run_cli(&engine, &["hearth", "env", "name", "Work Laptop"]).unwrap().trim(), "machine name: work-laptop");

    let human = run_cli(&engine, &["hearth", "env"]).unwrap();
    assert!(human.contains("work-laptop") && human.contains("Alpha") && human.contains("private"));
    let json: serde_json::Value =
        serde_json::from_str(&run_cli(&engine, &["hearth", "env", "--json"]).unwrap()).unwrap();
    assert_eq!(json["name"], "work-laptop");
    assert_eq!(json["projects"][0]["spawn"], "same_folder");
    assert_eq!(json["max_sessions"], serde_json::Value::Null);

    run_cli(&engine, &["hearth", "env", "project", "rm", "alpha"]).unwrap();
    assert!(run_cli(&engine, &["hearth", "env", "project", "rm", "alpha"]).is_err());
}
