use crate::anvil_cmd;
use crate::app;
use crate::follow::current_snapshot;
use crate::machine_lock::machine_lock;
use crate::state::{active_claim_overlaps, needs_attention, session_urgency};
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand, ValueEnum};
use hearth_core::{
    detect_overlaps, discover_repos, fmt_bytes, fmt_duration, fmt_relative, fmt_tokens,
    fmt_turn_secs, HandoffRequest, HearthEngine, Provider, SendRequest, SUITE_NAME,
};
use serde_json::json;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Parser)]
#[command(
    name = "hearth",
    version,
    about = "Hearth — lightweight dual-provider TUI & CLI for Anthropic (Claude) + Google (Antigravity)."
)]
pub struct Cli {
    /// Use rich demo data instead of scanning local sessions.
    #[arg(long, global = true)]
    pub demo: bool,

    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliProvider {
    Anthropic,
    Claude,
    Google,
    Agy,
}

impl From<CliProvider> for Provider {
    fn from(v: CliProvider) -> Self {
        match v {
            CliProvider::Anthropic | CliProvider::Claude => Provider::Anthropic,
            CliProvider::Google | CliProvider::Agy => Provider::Google,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Launch the interactive OpenCode-style dual-provider TUI (default).
    Tui,
    /// Fast zero-token overview of repos, Anthropic & Google sessions, quota, claims, and build lock.
    Status {
        #[arg(long)]
        quota: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        repo: Option<String>,
    },
    /// Send a prompt through Claude or agy and record timing, tokens, and outputs into ~/.hearth/ledger.jsonl.
    Send {
        #[arg(short, long, value_enum)]
        provider: CliProvider,
        #[arg(long, default_value = "general")]
        repo: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(short = 'r', long)]
        session: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
        prompt: String,
    },
    /// Relay the latest output and artifacts from one provider's session to the other provider.
    Handoff {
        #[arg(long)]
        from: String,
        #[arg(long, value_enum)]
        to: CliProvider,
        #[arg(long)]
        model: Option<String>,
        instruction: String,
    },
    /// Reopen any saved Anthropic or Google session interactively in its native CLI.
    Open { id: String },
    /// Claim or release a repository area so Claude and agy never overlap on the same files.
    Claim {
        repo: String,
        area: String,
        #[arg(short, long, value_enum, default_value = "google")]
        provider: CliProvider,
        #[arg(short = 'm', long, default_value = "active work")]
        purpose: String,
        #[arg(long)]
        release: bool,
    },
    /// Manage the machine-wide Anvil build lock (serializes heavy cargo/mvn runs).
    Lock {
        #[command(subcommand)]
        action: LockCmd,
    },
    /// List Nano Banana / generated image artifacts discovered across sessions.
    Gallery {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Show combined Google quota + local token & timing breakdown by repo and provider.
    Usage,
    /// Zero-token health check verifying agy/claude binaries, repos, ~/.hearth state, build lock, claims, and quota freshness.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Concise zero-token triage of sessions needing attention, claim overlaps, and held build lock.
    Triage {
        #[arg(long)]
        json: bool,
    },
    /// Run the Anvil queue and agent mailbox service (the one writer). Started automatically by `run` when needed.
    Serve {
        /// Another tool's lock file to count as a held slot (read only; remembered in ~/.hearth/anvil.json).
        #[arg(long)]
        external_lock: Option<PathBuf>,
        /// Stop the running service.
        #[arg(long)]
        stop: bool,
    },
    /// Run a command in an Anvil slot: wait for room, run with the slot's cores, measure it, release it.
    Run(crate::anvil_cmd::RunArgs),
    /// Wait until an Anvil slot runs (or with --done, ends), keeping its lease.
    Wait {
        id: u64,
        #[arg(long)]
        done: bool,
    },
    /// A checkout and branch per session (`hearth/<slug>`), outside the repository.
    #[command(subcommand)]
    Worktree(crate::worktree_cmd::WorktreeCmd),
    /// Show the Anvil queue: what runs, what waits, and the machine's budget.
    Anvil {
        #[arg(long)]
        json: bool,
    },
    /// Read a session's agent mailbox (marks messages read unless --peek).
    Inbox {
        /// The receiving session's full id (not needed with --id or --hook).
        #[arg(long, required_unless_present_any = ["id", "hook"])]
        session: Option<String>,
        /// One message by id, with its whole body.
        #[arg(long, conflicts_with_all = ["hook", "wait", "all"])]
        id: Option<i64>,
        /// Run as a Claude Code hook (`--hook=stop` for Stop, `--hook=context` for UserPromptSubmit): reads the
        /// hook's JSON on stdin and prints a digest of new mail, or nothing for an empty inbox.
        #[arg(long, value_enum, conflicts_with_all = ["wait", "all", "peek", "json"])]
        hook: Option<crate::inbox_hook::HookArg>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        peek: bool,
        /// Wait for a new message (checked every second, no tokens spent), then read it.
        #[arg(long)]
        wait: bool,
        /// With --wait: give up after this many seconds.
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// What a session sent, newest first, and when each message was read.
    Outbox {
        /// The sending session's full id.
        #[arg(long)]
        session: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// Leave a message in another live session's mailbox (never resumes its transcript).
    Msg {
        /// The receiving session's full id, or its short name from `hearth agents`.
        #[arg(long)]
        to: String,
        /// Your own session id (or short name), so the receiver can answer.
        #[arg(long)]
        from: Option<String>,
        #[arg(short, long, value_enum)]
        provider: Option<CliProvider>,
        #[arg(long, value_enum)]
        to_provider: Option<CliProvider>,
        #[arg(long)]
        repo: Option<String>,
        /// The message asks for work: a turn woken for it may write or build in the session's own permission mode.
        #[arg(long, value_enum)]
        needs: Option<crate::anvil_cmd::NeedsArg>,
        #[arg(required = true, trailing_var_arg = true)]
        body: Vec<String>,
    },
    /// Mail that reaches agents by itself: `auto on|off|status` (serve wakes idle sessions) and `log`.
    Mail {
        #[command(subcommand)]
        action: crate::mail_cmd::MailCmd,
    },
    /// Live sessions with the short names `hearth msg --to` accepts.
    Agents {
        #[arg(long)]
        json: bool,
    },
    /// Post-Quantum Remote Control identity & hybrid ML-KEM-768 + X25519 handshake diagnostics.
    Remote {
        #[command(subcommand)]
        action: RemoteCmd,
    },
}

#[derive(Debug, Subcommand)]
pub enum LockCmd {
    Status,
    Acquire {
        repo: String,
        #[arg(short, long, value_enum, default_value = "google")]
        provider: CliProvider,
        command: String,
    },
    Release,
}

#[derive(Debug, Subcommand)]
pub enum RemoteCmd {
    /// Generate a new Hybrid Post-Quantum device public identity (ML-KEM-768 + X25519).
    Keygen {
        #[arg(long, default_value = "Hearth-Workstation")]
        name: String,
    },
    /// Run a full end-to-end Hybrid ML-KEM-768 + X25519 -> HKDF-SHA256 -> XChaCha20-Poly1305 self-test.
    SelfTest,
}

pub fn execute(cli: Cli) -> Result<(), String> {
    let engine = HearthEngine::discover();
    execute_with_engine(cli, engine, &mut std::io::stdout())
}

fn execute_with_engine(cli: Cli, engine: HearthEngine, out: &mut impl Write) -> Result<(), String> {
    match cli.command.unwrap_or(Cmd::Tui) {
        Cmd::Tui => app::run_tui(engine, cli.demo),
        Cmd::Serve { external_lock, stop } => anvil_cmd::cmd_serve(&engine.paths.raw, external_lock, stop, out),
        Cmd::Run(args) => {
            let code = anvil_cmd::cmd_run(&engine.paths.raw, &args, out)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Wait { id, done } => anvil_cmd::cmd_wait(&engine.paths.raw, id, done, out),
        Cmd::Anvil { json } => anvil_cmd::cmd_anvil(&engine.paths.raw, json, out),
        Cmd::Worktree(cmd) => crate::worktree_cmd::cmd_worktree(&engine.paths.raw, cmd, out),
        Cmd::Inbox { session, all, peek, wait, timeout, json, id, hook } => {
            if let Some(kind) = hook {
                return crate::inbox_hook::cmd_inbox_hook(&engine.paths.raw, kind, &mut std::io::stdin().lock(), out);
            }
            if let Some(id) = id {
                return anvil_cmd::cmd_message(&engine.paths.raw, id, peek, json, out);
            }
            let session = session.ok_or("hearth inbox needs --session <id> (or --id N, or --hook)")?;
            anvil_cmd::cmd_inbox(
                &engine.paths.raw,
                anvil_cmd::InboxArgs { session: &session, all, peek, wait, timeout_secs: timeout, json },
                out,
            )
        }
        Cmd::Outbox { session, limit, json } => anvil_cmd::cmd_outbox(&engine.paths.raw, &session, limit, json, out),
        Cmd::Msg { to, from, provider, to_provider, repo, needs, body } => anvil_cmd::cmd_msg(
            &engine.paths.raw,
            anvil_cmd::MsgArgs {
                to: &to,
                from: from.as_deref(),
                provider,
                to_provider,
                repo: repo.as_deref(),
                body: &body.join(" "),
                needs,
            },
            out,
        ),
        Cmd::Mail { action } => crate::mail_cmd::cmd_mail(&engine.paths.raw, action, out),
        Cmd::Agents { json } => crate::mail_cmd::cmd_agents(&engine.paths.raw, json, out),
        Cmd::Status { quota, json, repo } => {
            cmd_status(&engine, cli.demo, quota, json, repo.as_deref(), out)
        }
        Cmd::Send {
            provider,
            repo,
            cwd,
            session,
            model,
            prompt,
        } => {
            let req = SendRequest {
                provider: provider.into(),
                repo_name: repo,
                cwd,
                resume_session_id: session,
                model,
                prompt,
                handoff_from: None,
            };
            let o = engine.send(&req).map_err(|e| e.to_string())?;
            writeln!(
                out,
                "[hearth] {} {} · {:.1}s · {} tokens",
                o.provider.short_tag(),
                o.session_id,
                o.duration_ms as f64 / 1000.0,
                fmt_tokens(o.tokens.effective_total())
            )
            .map_err(|e| e.to_string())?;
            writeln!(out, "{}", o.response).map_err(|e| e.to_string())
        }
        Cmd::Handoff {
            from,
            to,
            model,
            instruction,
        } => {
            let snap = current_snapshot(&engine);
            let source = snap
                .sessions
                .into_iter()
                .find(|s| s.id.starts_with(&from))
                .ok_or_else(|| format!("No session matching prefix '{from}'"))?;
            let req = HandoffRequest {
                source,
                target_provider: to.into(),
                target_session_id: None,
                target_model: model,
                instruction,
                attach_artifacts: true,
            };
            let o = engine.handoff(&req).map_err(|e| e.to_string())?;
            writeln!(
                out,
                "[hearth handoff] -> {} {} · {:.1}s · {} tokens",
                o.provider.short_tag(),
                o.session_id,
                o.duration_ms as f64 / 1000.0,
                fmt_tokens(o.tokens.effective_total())
            )
            .map_err(|e| e.to_string())?;
            writeln!(out, "{}", o.response).map_err(|e| e.to_string())
        }
        Cmd::Open { id } => cmd_open(&engine, &id),
        Cmd::Claim {
            repo,
            area,
            provider,
            purpose,
            release,
        } => {
            if release {
                let n = engine
                    .release_claim(&repo, &area)
                    .map_err(|e| e.to_string())?;
                writeln!(out, "Released {n} claim(s) on {repo}:{area}").map_err(|e| e.to_string())
            } else {
                let c = engine
                    .claim_area(&repo, &area, provider.into(), None, None, &purpose)
                    .map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "Claimed {}:{} for {} ({})",
                    c.repo, c.area, c.provider, c.purpose
                )
                .map_err(|e| e.to_string())
            }
        }
        Cmd::Lock { action } => match action {
            LockCmd::Status => {
                if let Some(m) = machine_lock(&engine.paths.raw).summary() {
                    writeln!(out, "Machine lock: {m}").map_err(|e| e.to_string())?;
                    write!(out, "Hearth's own lock: ").map_err(|e| e.to_string())?;
                }
                match engine.current_lock() {
                    Some(l) => writeln!(
                        out,
                        "HELD by {} on {} (pid {}): {} [since {}]",
                        l.provider,
                        l.repo,
                        l.pid,
                        l.command,
                        fmt_relative(l.acquired_at, Utc::now())
                    )
                    .map_err(|e| e.to_string()),
                    None => writeln!(out, "FREE").map_err(|e| e.to_string()),
                }
            }
            LockCmd::Acquire {
                repo,
                provider,
                command,
            } => {
                if let Some(why) = machine_lock(&engine.paths.raw).refusal() {
                    return Err(why);
                }
                let l = engine
                    .acquire_lock(&repo, provider.into(), &command)
                    .map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "Acquired Anvil lock for {} ({}): {}",
                    l.repo, l.provider, l.command
                )
                .map_err(|e| e.to_string())
            }
            LockCmd::Release => {
                let had = engine.release_lock().map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "{}",
                    if had {
                        "Released Anvil lock."
                    } else {
                        "Anvil lock was already free."
                    }
                )
                .map_err(|e| e.to_string())
            }
        },
        Cmd::Gallery { repo } => {
            let snap = current_snapshot(&engine);
            let mut count = 0;
            for a in snap
                .gallery
                .iter()
                .filter(|a| repo.as_deref().map_or(true, |r| a.repo_name == r))
            {
                writeln!(
                    out,
                    "{:<28} {:<16} {:>8}  {}",
                    a.name,
                    a.repo_name,
                    fmt_bytes(a.size_bytes),
                    a.path.display()
                )
                .map_err(|e| e.to_string())?;
                count += 1;
            }
            if count == 0 {
                writeln!(out, "No image artifacts found.").map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Cmd::Usage => cmd_usage_inner(&engine, true, out),
        Cmd::Doctor { json } => cmd_doctor(&engine, json, out),
        Cmd::Triage { json } => cmd_triage(&engine, cli.demo, json, out),
        Cmd::Remote { action } => match action {
            RemoteCmd::Keygen { name } => {
                let id = engine
                    .remote_security()
                    .provision_device(&name)
                    .map_err(|e| e.to_string())?;
                writeln!(out, "Device ID : {}", id.public.device_id)
                    .map_err(|e| e.to_string())?;
                writeln!(out, "Suite     : {}", id.public.suite).map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "ML-KEM EK : {} chars (base64)",
                    id.public.mlkem768_ek_b64.len()
                )
                .map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "X25519 PK : {} chars (base64)",
                    id.public.x25519_pk_b64.len()
                )
                .map_err(|e| e.to_string())
            }
            RemoteCmd::SelfTest => {
                let t0 = std::time::Instant::now();
                let (pub_id, init, env) = engine.pqc_self_test().map_err(|e| e.to_string())?;
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                writeln!(out, "PQC Remote Self-Test: PASS ({ms:.2} ms)")
                    .map_err(|e| e.to_string())?;
                writeln!(out, "  Suite      : {SUITE_NAME}").map_err(|e| e.to_string())?;
                writeln!(out, "  Host ID    : {}", pub_id.device_id).map_err(|e| e.to_string())?;
                writeln!(out, "  Session ID : {}", init.session_id).map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "  ML-KEM CT  : {} chars (base64)",
                    init.mlkem768_ct_b64.len()
                )
                .map_err(|e| e.to_string())?;
                writeln!(
                    out,
                    "  Envelope   : seq={} nonce_b64={}B",
                    env.seq,
                    env.nonce_b64.len()
                )
                .map_err(|e| e.to_string())
            }
        },
    }
}

fn cmd_status(
    engine: &HearthEngine,
    demo: bool,
    quota: bool,
    json: bool,
    repo_filter: Option<&str>,
    out: &mut impl Write,
) -> Result<(), String> {
    let snap = if demo {
        HearthEngine::demo_snapshot(Vec::new())
    } else if quota {
        engine.snapshot(true)
    } else {
        current_snapshot(engine)
    };
    if json {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let now = Utc::now();
    writeln!(
        out,
        "HEARTH · {} sessions (Anthropic: {}, Google: {}) · {} active · {} images · scan {:.1} ms",
        snap.stats.total_sessions,
        snap.stats.anthropic_sessions,
        snap.stats.google_sessions,
        snap.stats.active_sessions,
        snap.stats.total_images,
        snap.stats.scan_ms
    )
    .map_err(|e| e.to_string())?;
    match &snap.build_lock {
        Some(l) => writeln!(
            out,
            "Anvil Lock : HELD by {} on {} — {}",
            l.provider, l.repo, l.command
        ),
        None => writeln!(out, "Anvil Lock : FREE"),
    }
    .map_err(|e| e.to_string())?;
    if let Some(m) = machine_lock(&engine.paths.raw).summary() {
        writeln!(out, "Machine    : {m}").map_err(|e| e.to_string())?;
    }
    if !snap.google_quota.buckets.is_empty() {
        write!(out, "Google Mana:").map_err(|e| e.to_string())?;
        for b in &snap.google_quota.buckets {
            if b.id.starts_with("gemini") {
                write!(out, "  {}={:.0}%", b.window, b.remaining_fraction * 100.0)
                    .map_err(|e| e.to_string())?;
            }
        }
        writeln!(out).map_err(|e| e.to_string())?;
    }
    writeln!(out).map_err(|e| e.to_string())?;
    writeln!(
        out,
        "{:<8} {:<10} {:<18} {:<20} {:>7} {:>7}  {}",
        "PROV", "STATE", "REPO", "MODEL", "TOKENS", "TURN", "TITLE"
    )
    .map_err(|e| e.to_string())?;
    writeln!(out, "{}", "-".repeat(104)).map_err(|e| e.to_string())?;
    for s in snap
        .sessions
        .iter()
        .filter(|s| repo_filter.map_or(true, |r| s.repo_name == r))
        .take(25)
    {
        writeln!(
            out,
            "{:<8} {:<10} {:<18} {:<20} {:>7} {:>7}  {} ({})",
            s.provider.short_tag(),
            s.status.badge(),
            &s.repo_name[..s.repo_name.len().min(18)],
            &s.model[..s.model.len().min(20)],
            fmt_tokens(s.tokens.effective_total()),
            fmt_turn_secs(s.last_turn_secs),
            &s.title[..s.title.len().min(36)],
            fmt_relative(s.updated_at, now),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn cmd_usage_inner(
    engine: &HearthEngine,
    fetch_quota: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let snap = engine.snapshot(fetch_quota);
    writeln!(out, "=== Google Antigravity Quota (live) ===").map_err(|e| e.to_string())?;
    if snap.google_quota.buckets.is_empty() {
        writeln!(out, "  (unavailable: {:?})", snap.google_quota.error)
            .map_err(|e| e.to_string())?;
    } else {
        let now = Utc::now();
        for b in &snap.google_quota.buckets {
            let reset = b
                .reset_time
                .map(|t| fmt_relative(t, now))
                .unwrap_or_else(|| "—".into());
            writeln!(
                out,
                "  {:<24} {:<10} {:>5.1}%  resets {}",
                b.group,
                b.window,
                b.remaining_fraction * 100.0,
                reset
            )
            .map_err(|e| e.to_string())?;
        }
    }
    writeln!(
        out,
        "\n=== Token & Active Time Breakdown by Repo (0 tokens observed) ==="
    )
    .map_err(|e| e.to_string())?;
    writeln!(
        out,
        "{:<20} {:>10} {:>10} {:>10} {:>10}",
        "REPO", "ANTHROPIC", "GOOGLE", "SESSIONS", "ACTIVE"
    )
    .map_err(|e| e.to_string())?;
    for rg in &snap.repos {
        if rg.anthropic_count + rg.google_count == 0 {
            continue;
        }
        writeln!(
            out,
            "{:<20} {:>10} {:>10} {:>10} {:>10}",
            rg.name,
            fmt_tokens(rg.anthropic_tokens),
            fmt_tokens(rg.google_tokens),
            format!("{}/{}", rg.anthropic_count, rg.google_count),
            fmt_duration(rg.active_secs),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn cmd_doctor(engine: &HearthEngine, json_mode: bool, out: &mut impl Write) -> Result<(), String> {
    let now = Utc::now();
    let agy_path = engine
        .paths
        .agy_bin
        .as_ref()
        .filter(|p| p.is_file())
        .cloned();
    let claude_path = engine
        .paths
        .claude_bin
        .as_ref()
        .filter(|p| p.is_file())
        .cloned();

    let repos = discover_repos(&engine.paths.raw.code_roots);
    let repo_names: Vec<String> = repos.iter().map(|r| r.name.clone()).collect();
    let code_roots: Vec<String> = engine
        .paths
        .raw
        .code_roots
        .iter()
        .map(|p| p.display().to_string())
        .collect();

    let state_dir = &engine.paths.raw.hearth_state_dir;
    let state_exists = state_dir.is_dir();

    let ledger = engine.ledger();
    let build_lock = engine.current_lock();
    let claims = ledger.list_claims();
    let overlaps = detect_overlaps(&claims);

    let cached_quota = ledger.read_cached_quota();
    let quota_cache_path = engine.paths.raw.quota_cache_path();
    let quota_updated_at: Option<DateTime<Utc>> = std::fs::metadata(&quota_cache_path)
        .and_then(|m| m.modified())
        .ok()
        .map(DateTime::<Utc>::from);
    let quota_age_secs: Option<u64> = quota_updated_at
        .map(|t| (now - t).num_seconds().max(0) as u64);
    let quota_fresh = !cached_quota.is_empty() && quota_age_secs.is_some_and(|s| s <= 3600);

    let mut warnings: Vec<String> = Vec::new();
    if agy_path.is_none() {
        warnings.push("agy binary not found on PATH".into());
    }
    if claude_path.is_none() {
        warnings.push("claude binary not found on PATH".into());
    }
    if repos.is_empty() {
        warnings.push("no git repositories discovered in code roots".into());
    }
    if let Some(ref l) = build_lock {
        warnings.push(format!("Anvil build lock held by {} on {}", l.provider, l.repo));
    }
    if !overlaps.is_empty() {
        warnings.push(format!("{} territory claim overlap(s) detected", overlaps.len()));
    }
    if !quota_fresh {
        warnings.push("cached Google quota missing or stale (>1h)".into());
    }
    let healthy = warnings.is_empty();

    if json_mode {
        let payload = json!({
            "healthy": healthy,
            "warnings": warnings,
            "binaries": {
                "agy": {
                    "available": agy_path.is_some(),
                    "path": agy_path.as_ref().map(|p| p.display().to_string()),
                },
                "claude": {
                    "available": claude_path.is_some(),
                    "path": claude_path.as_ref().map(|p| p.display().to_string()),
                },
            },
            "repos": {
                "roots": code_roots,
                "discovered_count": repos.len(),
                "names": repo_names,
            },
            "state_dir": {
                "path": state_dir.display().to_string(),
                "exists": state_exists,
            },
            "build_lock": build_lock,
            "claims": {
                "count": claims.len(),
                "overlaps": overlaps,
            },
            "google_quota": {
                "cached_buckets": cached_quota.len(),
                "updated_at": quota_updated_at.map(|t| t.to_rfc3339()),
                "age_secs": quota_age_secs,
                "fresh": quota_fresh,
            },
        });
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }

    writeln!(out, "HEARTH DOCTOR (0 tokens)").map_err(|e| e.to_string())?;
    match &agy_path {
        Some(p) => writeln!(out, "  [OK]   agy binary     : {}", p.display()),
        None => writeln!(out, "  [MISS] agy binary     : not found on PATH"),
    }
    .map_err(|e| e.to_string())?;
    match &claude_path {
        Some(p) => writeln!(out, "  [OK]   claude binary  : {}", p.display()),
        None => writeln!(out, "  [MISS] claude binary  : not found on PATH"),
    }
    .map_err(|e| e.to_string())?;
    writeln!(
        out,
        "  [{}] code repos     : {} discovered ({})",
        if repos.is_empty() { "WARN" } else { "OK  " },
        repos.len(),
        if code_roots.is_empty() {
            "none".into()
        } else {
            code_roots.join(", ")
        }
    )
    .map_err(|e| e.to_string())?;
    writeln!(
        out,
        "  [{}] state dir      : {} ({})",
        if state_exists { "OK  " } else { "INFO" },
        state_dir.display(),
        if state_exists {
            "ready"
        } else {
            "not initialized yet"
        }
    )
    .map_err(|e| e.to_string())?;
    match &build_lock {
        Some(l) => writeln!(
            out,
            "  [WARN] build lock     : HELD by {} on {} (pid {}): {}",
            l.provider, l.repo, l.pid, l.command
        ),
        None => writeln!(out, "  [OK]   build lock     : FREE"),
    }
    .map_err(|e| e.to_string())?;
    let machine = machine_lock(&engine.paths.raw);
    if let Some(m) = machine.summary() {
        let tag = if machine.is_held() { "[WARN]" } else { "[OK]  " };
        writeln!(out, "  {tag} machine lock   : {m}").map_err(|e| e.to_string())?;
    }
    writeln!(
        out,
        "  [{}] active claims  : {} claim(s), {} overlap warning(s)",
        if overlaps.is_empty() { "OK  " } else { "WARN" },
        claims.len(),
        overlaps.len()
    )
    .map_err(|e| e.to_string())?;
    for ov in &overlaps {
        writeln!(
            out,
            "         ! OVERLAP {}: {}:{} <-> {}:{}",
            ov.repo,
            ov.provider_a.short_tag(),
            ov.area_a,
            ov.provider_b.short_tag(),
            ov.area_b
        )
        .map_err(|e| e.to_string())?;
    }
    if cached_quota.is_empty() {
        writeln!(
            out,
            "  [WARN] google quota   : not cached (run `hearth usage` or press [r] in TUI)"
        )
        .map_err(|e| e.to_string())?;
    } else {
        let rel = quota_updated_at
            .map(|t| fmt_relative(t, now))
            .unwrap_or_else(|| "unknown".into());
        writeln!(
            out,
            "  [{}] google quota   : {} cached bucket(s), updated {} ({})",
            if quota_fresh { "OK  " } else { "WARN" },
            cached_quota.len(),
            rel,
            if quota_fresh { "fresh" } else { "stale" }
        )
        .map_err(|e| e.to_string())?;
    }
    writeln!(
        out,
        "Summary: {}",
        if healthy {
            "all checks healthy".to_string()
        } else {
            format!("{} warning(s)", warnings.len())
        }
    )
    .map_err(|e| e.to_string())
}

fn cmd_triage(
    engine: &HearthEngine,
    demo: bool,
    json_mode: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let snap = if demo {
        HearthEngine::demo_snapshot(Vec::new())
    } else {
        current_snapshot(engine)
    };
    let mut urgent: Vec<_> = snap
        .sessions
        .iter()
        .filter(|s| needs_attention(&s.status))
        .collect();
    urgent.sort_by(|a, b| {
        session_urgency(&b.status)
            .cmp(&session_urgency(&a.status))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });

    let overlaps = active_claim_overlaps(&snap.claims);
    let needs_any = !urgent.is_empty() || !overlaps.is_empty() || snap.build_lock.is_some();

    if json_mode {
        let overlap_json: Vec<_> = overlaps
            .iter()
            .map(|(a, b)| {
                json!({
                    "repo": a.repo,
                    "provider_a": a.provider,
                    "area_a": a.area,
                    "provider_b": b.provider,
                    "area_b": b.area,
                })
            })
            .collect();
        let payload = json!({
            "needs_attention": needs_any,
            "sessions": urgent,
            "claim_overlaps": overlap_json,
            "build_lock": snap.build_lock,
        });
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }

    let now = Utc::now();
    writeln!(
        out,
        "HEARTH TRIAGE · {} attention session(s) · {} claim overlap(s) · lock {}",
        urgent.len(),
        overlaps.len(),
        if snap.build_lock.is_some() || machine_lock(&engine.paths.raw).is_held() {
            "HELD"
        } else {
            "FREE"
        }
    )
    .map_err(|e| e.to_string())?;

    if !needs_any {
        writeln!(
            out,
            "All clear — no sessions needing attention, no claim overlaps, Anvil lock free."
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }

    if let Some(ref l) = snap.build_lock {
        writeln!(
            out,
            "BUILD LOCK HELD: {} on {} (pid {}) — {} [since {}]",
            l.provider,
            l.repo,
            l.pid,
            l.command,
            fmt_relative(l.acquired_at, now)
        )
        .map_err(|e| e.to_string())?;
    }

    if !overlaps.is_empty() {
        writeln!(out, "CLAIM OVERLAPS ({}):", overlaps.len()).map_err(|e| e.to_string())?;
        for (a, b) in &overlaps {
            writeln!(
                out,
                "  ! {}: {}:{} <-> {}:{}",
                a.repo,
                a.provider.short_tag(),
                a.area,
                b.provider.short_tag(),
                b.area
            )
            .map_err(|e| e.to_string())?;
        }
    }

    if !urgent.is_empty() {
        writeln!(
            out,
            "{:<8} {:<12} {:<16} {:<10} {:<36} {}",
            "PROV", "STATE", "REPO", "ID", "TITLE", "WHEN"
        )
        .map_err(|e| e.to_string())?;
        for s in urgent {
            let title_cut: String = s.title.chars().take(36).collect();
            writeln!(
                out,
                "{:<8} {:<12} {:<16} {:<10} {:<36} {}",
                s.provider.short_tag(),
                s.status.badge(),
                &s.repo_name[..s.repo_name.len().min(16)],
                s.short_id(),
                title_cut,
                fmt_relative(s.updated_at, now),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn cmd_open(engine: &HearthEngine, prefix: &str) -> Result<(), String> {
    let snap = current_snapshot(engine);
    let s = snap
        .sessions
        .iter()
        .find(|s| s.id.starts_with(prefix))
        .ok_or_else(|| format!("No session matching prefix '{prefix}'"))?;
    let mut cmd = match s.provider {
        Provider::Google => {
            let bin = engine.paths.agy_bin.as_deref().ok_or("agy binary not found")?;
            let mut c = Command::new(bin);
            c.arg("-r").arg(&s.id);
            c
        }
        Provider::Anthropic => {
            let bin = engine
                .paths
                .claude_bin
                .as_deref()
                .ok_or("claude binary not found")?;
            let mut c = Command::new(bin);
            c.arg("--resume").arg(&s.id);
            c
        }
    };
    if let Some(dir) = s.repo_root.as_deref().or(s.cwd.as_deref()) {
        cmd.current_dir(dir);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("failed to open session: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("session exited with {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hearth_core::{EnginePaths, HearthPaths, QuotaBucket, Snapshot};
    use std::fs;
    use tempfile::TempDir;

    fn test_engine(tmp: &TempDir) -> HearthEngine {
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

    fn seed_dual_provider_fixture(tmp: &TempDir) -> HearthEngine {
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

    fn run_cli(engine: &HearthEngine, args: &[&str]) -> Result<String, String> {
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
                prompt,
            } => {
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
                instruction,
            } => {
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
    fn cli_parses_anvil_and_mailbox_commands() {
        let run = Cli::try_parse_from([
            "hearth", "run", "-k", "test", "--repo", "hearth", "--minutes", "15", "--", "cargo", "test", "-p",
            "hearth-core",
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
        match Cli::try_parse_from(["hearth", "run", "--max-minutes", "15", "--", "cargo", "build"]).unwrap().command {
            Some(Cmd::Run(a)) => assert_eq!(a.max_minutes, Some(15)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            Cli::try_parse_from(["hearth", "run", "--max-minutes", "0", "--", "cargo", "build"]).is_err(),
            "a zero cap is refused"
        );
        assert!(
            Cli::try_parse_from(["hearth", "run", "--build-lock", "--", "cargo", "build"]).is_err(),
            "the lock is only held with a cap"
        );
        match Cli::try_parse_from(["hearth", "run", "--build-lock", "--max-minutes", "15", "--", "cargo", "build"])
            .unwrap()
            .command
        {
            Some(Cmd::Run(a)) => assert!(a.build_lock && a.max_minutes == Some(15)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            Cli::try_parse_from(["hearth", "wait", "12", "--done"]).unwrap().command,
            Some(Cmd::Wait { id: 12, done: true })
        ));
        assert!(matches!(
            Cli::try_parse_from(["hearth", "serve", "--stop"]).unwrap().command,
            Some(Cmd::Serve { stop: true, external_lock: None })
        ));
        match Cli::try_parse_from(["hearth", "msg", "--to", "neon-1", "--from", "c-1", "Anvil", "landed"])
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
            Cli::try_parse_from(["hearth", "inbox", "--session", "neon-1", "--wait", "--timeout", "600"]).unwrap().command,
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
            Cli::try_parse_from(["hearth", "inbox", "--id", "12"]).unwrap().command,
            Some(Cmd::Inbox { id: Some(12), session: None, .. })
        ));
        assert!(Cli::try_parse_from(["hearth", "inbox"]).is_err(), "a session, an id or a hook");
        assert!(Cli::try_parse_from(["hearth", "inbox", "--hook=stop", "--wait"]).is_err());
        match Cli::try_parse_from(["hearth", "msg", "--to", "hearth-neon", "--needs", "write", "please", "fix"])
            .unwrap()
            .command
            .unwrap()
        {
            Cmd::Msg { to, needs, body, .. } => {
                assert_eq!((to.as_str(), needs), ("hearth-neon", Some(crate::anvil_cmd::NeedsArg::Write)));
                assert_eq!(body.join(" "), "please fix");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cli::try_parse_from(["hearth", "msg", "--to", "x", "--needs", "deploy", "hi"]).is_err());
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
            Some(Cmd::Mail { action: MailCmd::Log { limit: 20 } })
        ));
        assert!(matches!(Cli::try_parse_from(["hearth", "agents", "--json"]).unwrap().command, Some(Cmd::Agents { json: true })));
    }

    #[test]
    fn cli_parses_claim_lock_gallery_usage_and_remote() {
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
            Cli::try_parse_from(["hearth", "claim", "parrots", "crates/world", "--release"])
                .unwrap();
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

        let keygen =
            Cli::try_parse_from(["hearth", "remote", "keygen", "--name", "DeskBox"]).unwrap();
        assert!(matches!(
            keygen.command,
            Some(Cmd::Remote {
                action: RemoteCmd::Keygen { name }
            }) if name == "DeskBox"
        ));

        let stest = Cli::try_parse_from(["hearth", "remote", "self-test"]).unwrap();
        assert!(matches!(
            stest.command,
            Some(Cmd::Remote {
                action: RemoteCmd::SelfTest
            })
        ));
    }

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
        assert!(human.contains("parrots"));
        assert!(human.contains("lore"));

        let filtered =
            run_cli(&engine, &["hearth", "--demo", "status", "--repo", "lore"]).unwrap();
        assert!(filtered.contains("lore"));
        assert!(!filtered.contains("parrots"));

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

        let refused = run_cli(&engine, &["hearth", "lock", "acquire", "hearth", "-p", "claude", "cargo test"]).unwrap_err();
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
    fn cli_remote_keygen_self_test_and_open_error_paths() {
        let tmp = TempDir::new().unwrap();
        let engine = seed_dual_provider_fixture(&tmp);

        let keygen = run_cli(
            &engine,
            &["hearth", "remote", "keygen", "--name", "TestBox"],
        )
        .unwrap();
        assert!(keygen.contains("Device ID : hearth-TestBox-"));
        assert!(keygen.contains(SUITE_NAME));
        assert!(keygen.contains("ML-KEM EK : 1580 chars"));
        assert!(keygen.contains("X25519 PK : 44 chars"));

        let selftest = run_cli(&engine, &["hearth", "remote", "self-test"]).unwrap();
        assert!(selftest.contains("PQC Remote Self-Test: PASS"));
        assert!(selftest.contains(SUITE_NAME));
        assert!(selftest.contains("ML-KEM CT"));
        assert!(selftest.contains("Envelope   : seq=1"));

        // `open` fails cleanly without spawning external binaries when prefix unknown or bin unset
        let err_missing = run_cli(&engine, &["hearth", "open", "no-such-id"]).unwrap_err();
        assert!(err_missing.contains("No session matching prefix 'no-such-id'"));

        let err_agy = run_cli(&engine, &["hearth", "open", "conv-1111"]).unwrap_err();
        assert!(err_agy.contains("agy binary not found"));

        let err_claude = run_cli(&engine, &["hearth", "open", "cl-9999"]).unwrap_err();
        assert!(err_claude.contains("claude binary not found"));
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
        assert!(human.contains("1 attention session(s)")); // cl-9999-bbbb is ToolUse(Edit); conv-1111-aaaa is Idle
        assert!(human.contains("1 claim overlap(s)"));
        assert!(human.contains("lock HELD"));
        assert!(human.contains("BUILD LOCK HELD"));
        assert!(human.contains("CLAIM OVERLAPS (1)"));
        assert!(human.contains("TOOL:Edit"));
        assert!(!human.contains("conv-1111")); // idle session excluded

        let json_out = run_cli(&engine, &["hearth", "triage", "--json"]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json_out).expect("valid triage json");
        assert_eq!(v["needs_attention"], true);
        assert_eq!(v["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(v["sessions"][0]["id"], "cl-9999-bbbb");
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
        assert_eq!(dv["needs_attention"], true);
        assert!(!dv["sessions"].as_array().unwrap().is_empty());
    }
}
