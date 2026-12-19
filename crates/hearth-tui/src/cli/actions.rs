use super::{CliProvider, LockCmd, RemoteCmd, WorktreeCmd};
use crate::follow::current_snapshot;
use crate::machine_lock::machine_lock;
use chrono::Utc;
use hearth_core::git::{
    branch_pr, cleanup_worktree, create_worktree, is_worktree_dirty, list_worktrees,
    prune_repo_worktrees, WorktreeSlug,
};
use hearth_core::config::resolve_binary;
use hearth_core::{
    discover_repos, fmt_relative, fmt_tokens, HandoffRequest, HearthConfig, HearthDb, HearthEngine,
    Provider, SendRequest, TrackedWorktree, WorktreeStatus, SUITE_NAME,
};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(clippy::too_many_arguments)]
pub(super) fn cmd_send(
    engine: &HearthEngine,
    provider: CliProvider,
    repo: String,
    cwd: Option<PathBuf>,
    session: Option<String>,
    model: Option<String>,
    prompt: String,
    out: &mut impl Write,
) -> Result<(), String> {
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

pub(super) fn cmd_handoff(
    engine: &HearthEngine,
    from: &str,
    to: CliProvider,
    model: Option<String>,
    instruction: String,
    out: &mut impl Write,
) -> Result<(), String> {
    let snap = current_snapshot(engine);
    let source = snap
        .sessions
        .into_iter()
        .find(|s| s.id.starts_with(from))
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

pub(super) fn cmd_open(engine: &HearthEngine, prefix: &str) -> Result<(), String> {
    let snap = current_snapshot(engine);
    let s = snap
        .sessions
        .iter()
        .find(|s| s.id.starts_with(prefix))
        .ok_or_else(|| format!("No session matching prefix '{prefix}'"))?;
    // Opening a session another process has open would start a second copy of it.
    hearth_core::session_guard::check_open(&engine.paths.raw, s.provider, &s.id)
        .map_err(|busy| busy.not_opened())?;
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
        Provider::OpenCode => {
            let cfg = HearthConfig::load(&engine.paths.raw);
            let spec = &cfg.provider(Provider::OpenCode).binary_path;
            let bin = resolve_binary(spec).ok_or("opencode binary not found")?;
            let mut c = Command::new(bin);
            c.arg("-s").arg(&s.id);
            c
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi => {
            return Err(format!(
                "{} sessions are direct API threads with no native CLI to open. Continue with: hearth send -p {} -r {} <prompt>",
                s.provider.label(),
                s.provider.cli_name(),
                s.id
            ));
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

pub(super) fn cmd_claim(
    engine: &HearthEngine,
    repo: &str,
    area: &str,
    provider: CliProvider,
    purpose: &str,
    release: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    if release {
        let n = engine
            .release_claim(repo, area)
            .map_err(|e| e.to_string())?;
        writeln!(out, "Released {n} claim(s) on {repo}:{area}").map_err(|e| e.to_string())
    } else {
        let c = engine
            .claim_area(repo, area, provider.into(), None, None, purpose)
            .map_err(|e| e.to_string())?;
        writeln!(
            out,
            "Claimed {}:{} for {} ({})",
            c.repo, c.area, c.provider, c.purpose
        )
        .map_err(|e| e.to_string())
    }
}

pub(super) fn cmd_lock(
    engine: &HearthEngine,
    action: LockCmd,
    out: &mut impl Write,
) -> Result<(), String> {
    match action {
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
    }
}

pub(super) fn cmd_remote(
    engine: &HearthEngine,
    action: RemoteCmd,
    out: &mut impl Write,
) -> Result<(), String> {
    match action {
        RemoteCmd::Keygen { name } => {
            let id = engine
                .remote_security()
                .provision_device(&name)
                .map_err(|e| e.to_string())?;
            writeln!(out, "Device ID : {}", id.public.device_id).map_err(|e| e.to_string())?;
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
    }
}

pub(super) fn cmd_worktree(
    engine: &HearthEngine,
    cmd: WorktreeCmd,
    out: &mut impl Write,
) -> Result<(), String> {
    let paths = &engine.paths.raw;
    match cmd {
        WorktreeCmd::New { title, repo, base } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let slug_val = worktree_slug(&title)?;
            let made = create_worktree(paths, &repo, &slug_val, base.as_deref())?;
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".into());
            let tracked = TrackedWorktree {
                path: made.path.clone(),
                repo_name,
                repo_root: repo,
                branch: made.branch.clone(),
                slug: slug_val.as_str().to_string(),
                session_id: None,
                provider: None,
                status: WorktreeStatus::Active,
                created_at: Utc::now(),
                cleaned_at: None,
            };
            HearthDb::open(paths)?.register_worktree(&tracked)?;
            writeln!(
                out,
                "{}  ({} at {})",
                made.path.display(),
                made.branch,
                short_sha(&made.head)
            )
            .map_err(|e| e.to_string())
        }
        WorktreeCmd::List { repo, prs } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let all = list_worktrees(&repo)?;
            if all.is_empty() {
                return writeln!(out, "No Hearth worktrees in this repository.")
                    .map_err(|e| e.to_string());
            }
            for t in all {
                let pr = if prs {
                    pr_cell(&repo, &t.branch)
                } else {
                    String::new()
                };
                writeln!(
                    out,
                    "{:<32} {}  {}{pr}",
                    t.branch,
                    short_sha(&t.head),
                    t.path.display()
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        WorktreeCmd::Rm {
            slug: name,
            repo,
            force,
            delete_branch,
        } => {
            let repo = repo_or_cwd(repo.as_deref())?;
            let slug_val = worktree_slug(&name)?;
            let gone = cleanup_worktree(&repo, &slug_val, delete_branch, force)?;
            HearthDb::open(paths)?.mark_worktree_status(&gone.path, WorktreeStatus::Cleaned)?;
            let branch_note = if delete_branch { "deleted" } else { "kept" };
            writeln!(
                out,
                "Removed {}; branch {} {branch_note}.",
                gone.path.display(),
                gone.branch
            )
            .map_err(|e| e.to_string())
        }
        WorktreeCmd::Status { active_only } => {
            let db = HearthDb::open(paths)?;
            let rows = db.list_tracked_worktrees(active_only)?;
            if rows.is_empty() {
                return writeln!(out, "No tracked Hearth worktrees.").map_err(|e| e.to_string());
            }
            for wt in rows {
                let dirty = match wt.status {
                    WorktreeStatus::Active if wt.path.exists() => match is_worktree_dirty(&wt.path) {
                        Ok(true) => "dirty",
                        Ok(false) => "clean",
                        Err(_) => "?",
                    },
                    WorktreeStatus::Active | WorktreeStatus::Orphaned => "missing",
                    WorktreeStatus::Cleaned => "cleaned",
                };
                writeln!(
                    out,
                    "{:<18} {:<32} {:<9} {:<8} {}",
                    wt.repo_name,
                    wt.branch,
                    wt.status.as_str(),
                    dirty,
                    wt.path.display()
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        WorktreeCmd::Prune => {
            let db = HearthDb::open(paths)?;
            let orphaned = db.reconcile_worktrees()?;
            let mut repos: BTreeSet<PathBuf> = BTreeSet::new();
            for wt in db.list_tracked_worktrees(false)? {
                if wt.repo_root.is_dir() {
                    repos.insert(wt.repo_root);
                }
            }
            for known in discover_repos(&paths.code_roots) {
                if known.path.is_dir() {
                    repos.insert(known.path);
                }
            }
            let mut pruned_repos = 0usize;
            for repo_root in repos {
                match prune_repo_worktrees(&repo_root) {
                    Ok(()) => pruned_repos += 1,
                    Err(e) => {
                        writeln!(out, "warn: prune {} failed: {e}", repo_root.display())
                            .map_err(|err| err.to_string())?;
                    }
                }
            }
            writeln!(
                out,
                "Reconciled {orphaned} orphaned worktree(s); pruned git metadata in {pruned_repos} repo(s)."
            )
            .map_err(|e| e.to_string())
        }
    }
}

fn repo_or_cwd(repo: Option<&Path>) -> Result<PathBuf, String> {
    match repo {
        Some(r) => Ok(r.to_path_buf()),
        None => std::env::current_dir().map_err(|e| e.to_string()),
    }
}

fn worktree_slug(text: &str) -> Result<WorktreeSlug, String> {
    WorktreeSlug::from_title(text)
        .ok_or_else(|| format!("'{text}' has no letters or digits to name a worktree"))
}

fn pr_cell(repo: &Path, branch: &str) -> String {
    match branch_pr(repo, branch) {
        Ok(Some(pr)) => format!("  PR #{} {:?}, checks {:?}", pr.number, pr.state, pr.checks),
        Ok(None) => "  no PR".into(),
        Err(e) => format!("  ({e})"),
    }
}

fn short_sha(sha: &str) -> &str {
    &sha[..sha.len().min(9)]
}
