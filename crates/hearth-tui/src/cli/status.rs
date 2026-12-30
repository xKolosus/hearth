use crate::follow::current_snapshot;
use crate::machine_lock::machine_lock;
use crate::state::{active_claim_overlaps, session_urgency, waits_for_person};
use chrono::{DateTime, Utc};
use hearth_core::{
    counting_windows, detect_overlaps, discover_repos, fmt_bytes, fmt_duration, fmt_relative, fmt_tokens,
    fmt_turn_secs, probe_diagnostics, updates, used_up, used_up_words, CliLogin, HearthConfig, HearthEngine,
    Provider, QuotaBucket, SessionStatus,
};
use serde_json::json;
use std::io::Write;

pub(super) fn cmd_gallery(
    engine: &HearthEngine,
    repo: Option<&str>,
    out: &mut impl Write,
) -> Result<(), String> {
    let snap = current_snapshot(engine);
    let mut count = 0;
    for a in snap
        .gallery
        .iter()
        .filter(|a| repo.map_or(true, |r| a.repo_name == r))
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

pub(super) fn cmd_status(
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
            s.repo_name.chars().take(18).collect::<String>(),
            s.model.chars().take(20).collect::<String>(),
            fmt_tokens(s.tokens.effective_total()),
            fmt_turn_secs(s.last_turn_secs),
            s.title.chars().take(36).collect::<String>(),
            fmt_relative(s.updated_at, now),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// "Claude plan (reported by hub, 37 min ago): 5h 93% used, resets 23:20; ...": the reading route picking uses.
pub(super) fn claude_plan_line(paths: &hearth_core::HearthPaths, now: DateTime<Utc>) -> String {
    match hearth_core::route::live::read_claude(&paths.hearth_state_dir, now) {
        Some(r) => r.headline(),
        None => "Claude plan: no reading (a session reports one with `hearth quota report claude-plan`)".to_string(),
    }
}

pub(super) fn cmd_usage_inner(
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
    let (paths, now) = (&engine.paths.raw, Utc::now());
    writeln!(out, "\n=== Claude Plan ===\n  {}", claude_plan_line(paths, now)).map_err(|e| e.to_string())?;
    let limits = hearth_core::provider_limits::read(paths, now);
    let silent = hearth_core::provider_limits::silent(paths, &HearthConfig::load(paths), now);
    if !limits.is_empty() || !silent.is_empty() {
        writeln!(out, "\n=== Other Providers ===").map_err(|e| e.to_string())?;
        for b in &limits {
            let note = b.description.as_deref().unwrap_or_default();
            writeln!(out, "  {:<24} {:<10} {:>5.1}%  {note}", b.provider.label(), b.window, b.remaining_fraction * 100.0)
                .map_err(|e| e.to_string())?;
        }
        for (provider, why) in &silent {
            writeln!(out, "  {:<24} {why}", provider.label()).map_err(|e| e.to_string())?;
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

/// The warning when there is nothing to work with. One assistant is enough: another that is missing is no trouble.
fn nothing_installed(agy: bool, claude: bool, opencode: bool) -> Option<&'static str> {
    (!agy && !claude && !opencode).then_some("no assistant is installed: Hearth works with Claude Code, Antigravity or OpenCode")
}

/// How Claude Code's sign-in is doing: the mark of its line, and the words.
fn claude_sign_in(login: Option<&CliLogin>, now: DateTime<Utc>) -> (&'static str, String) {
    let Some(login) = login else { return ("[INFO]", "Claude Code does not say".into()) };
    match (login.problem(now), login.expires) {
        (Some(problem), _) => ("[WARN]", format!("{problem} (`claude auth login` signs in)")),
        (None, Some(at)) => ("[OK]  ", format!("signed in until {}", at.with_timezone(&chrono::Local).format("%Y-%m-%d"))),
        (None, None) => ("[OK]  ", "signed in".into()),
    }
}

pub(super) fn cmd_doctor(
    engine: &HearthEngine,
    json_mode: bool,
    out: &mut impl Write,
) -> Result<(), String> {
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
    let cfg = HearthConfig::load(&engine.paths.raw);
    let diag = probe_diagnostics(&cfg, &engine.paths.raw);
    let keys_dir = cfg.effective_keys_dir();
    let key_found_files: Vec<String> = diag
        .key_statuses
        .iter()
        .filter(|k| k.found)
        .map(|k| k.place())
        .collect();
    let key_total = diag.key_statuses.len();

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

    let nothing = nothing_installed(
        agy_path.is_some() && cfg.google.enabled,
        claude_path.is_some() && cfg.anthropic.enabled,
        diag.opencode.binary_found && cfg.opencode.enabled,
    );
    // Only of the Claude Code this program found: the check may know another one.
    let claude_login = diag.anthropic.login.as_ref().filter(|_| claude_path.is_some());
    // Google's quota is Antigravity's: without it there is none to know.
    let quota_counts = agy_path.is_some() && cfg.google.enabled;
    // What the desktop's daily look found, if that is on. Good news, so no warning.
    let update = cfg.check_updates.then(|| updates::cached_update(state_dir, env!("CARGO_PKG_VERSION"))).flatten();

    let mut warnings: Vec<String> = Vec::new();
    if let Some(nothing) = nothing {
        warnings.push(nothing.into());
    }
    if let Some(problem) = claude_login.filter(|_| cfg.anthropic.enabled).and_then(|l| l.problem(now)) {
        warnings.push(format!("Claude Code: {problem}"));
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
    if quota_counts && !quota_fresh {
        warnings.push("cached Google quota missing or stale (>1h)".into());
    }
    let spent = if quota_counts { used_up_groups(&cached_quota, now) } else { Vec::new() };
    warnings.extend(spent.iter().map(|b| format!("{}: {}", b.group, used_up_words(b, now))));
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
                    "signed_in": claude_login.map(|l| l.signed_in),
                    "sign_in_ends": claude_login.and_then(|l| l.expires).map(|t| t.to_rfc3339()),
                },
                "opencode": {
                    "available": diag.opencode.binary_found,
                    "path": diag.opencode.resolved_binary,
                    "version": diag.opencode.version_line,
                },
            },
            "keys": {
                "dir": keys_dir.as_ref().map(|p| p.display().to_string()),
                "found_count": key_found_files.len(),
                "total_count": key_total,
                "found_files": key_found_files,
            },
            "lore": {
                "connected": diag.lore_status.is_connected(),
                "server_online": diag.lore_status.server_online,
                "server_addr": diag.lore_status.server_addr,
                "server_url_configured": diag.lore_status.server_url_configured,
                "badge": diag.lore_status.summary_badge(),
                "binary_path": diag.lore_status.binary_path.as_ref().map(|p| p.display().to_string()),
                "config_dir": diag.lore_status.config_dir.as_ref().map(|p| p.display().to_string()),
                "claude_mcp_linked": diag.lore_status.claude_mcp_linked,
                "agy_mcp_linked": diag.lore_status.agy_mcp_linked,
                "skills_installed": diag.lore_status.skills_installed,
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
            "update": update.map(|v| json!({ "version": updates::version_text(v), "url": updates::release_url(v) })),
            "google_quota": {
                "checked": quota_counts,
                "cached_buckets": cached_quota.len(),
                "updated_at": quota_updated_at.map(|t| t.to_rfc3339()),
                "age_secs": quota_age_secs,
                "fresh": quota_fresh,
                "used_up": spent.iter().map(|b| json!({
                    "group": b.group,
                    "window": b.window,
                    "resets_at": b.reset_time.map(|t| t.to_rfc3339()),
                })).collect::<Vec<_>>(),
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
    let missing = if nothing.is_some() { "MISS" } else { "INFO" };
    match &agy_path {
        Some(p) => writeln!(out, "  [OK]   agy binary     : {}", p.display()),
        None => writeln!(out, "  [{missing}] agy binary     : not found on PATH"),
    }
    .map_err(|e| e.to_string())?;
    match &claude_path {
        Some(p) => writeln!(out, "  [OK]   claude binary  : {}", p.display()),
        None => writeln!(out, "  [{missing}] claude binary  : not found on PATH"),
    }
    .map_err(|e| e.to_string())?;
    if claude_path.is_some() {
        let (mark, words) = claude_sign_in(claude_login, now);
        writeln!(out, "  {mark} claude sign-in : {words}").map_err(|e| e.to_string())?;
    }
    match &diag.opencode.resolved_binary {
        Some(p) => writeln!(out, "  [OK]   opencode bin   : {p}"),
        None => writeln!(out, "  [{missing}] opencode bin   : not found on PATH"),
    }
    .map_err(|e| e.to_string())?;
    let keys_dir_label = keys_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "not configured".into());
    let key_files_summary = if key_found_files.is_empty() {
        "none".into()
    } else {
        key_found_files.join(", ")
    };
    writeln!(
        out,
        "  [{}] API keys       : {}/{} found, keys folder {} ({})",
        if key_found_files.is_empty() { "INFO" } else { "OK  " },
        key_found_files.len(),
        key_total,
        keys_dir_label,
        key_files_summary
    )
    .map_err(|e| e.to_string())?;
    let lore = &diag.lore_status;
    let mut lore_parts = vec![lore.summary_badge()];
    if lore.claude_mcp_linked {
        lore_parts.push("claude-mcp".into());
    }
    if lore.agy_mcp_linked {
        lore_parts.push("agy-mcp".into());
    }
    if lore.skills_installed > 0 {
        lore_parts.push(format!("{} skill(s)", lore.skills_installed));
    }
    if !lore.server_addr.is_empty() {
        lore_parts.push(lore.server_addr.clone());
    }
    writeln!(
        out,
        "  [{}] lore bridge    : {}",
        match (lore.is_connected(), lore.server_down()) {
            (true, _) => "OK  ",
            (false, true) => "WARN",
            (false, false) => "INFO",
        },
        lore_parts.join(" · ")
    )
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
    if !quota_counts {
        writeln!(out, "  [INFO] google quota   : not checked, Antigravity is not in use").map_err(|e| e.to_string())?;
    } else if cached_quota.is_empty() {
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
    for b in &spent {
        writeln!(out, "  [WARN] google quota   : {}: {}", b.group, used_up_words(b, now)).map_err(|e| e.to_string())?;
    }
    if let Some(v) = update {
        writeln!(out, "  [INFO] update         : Hearth {} is out: {}", updates::version_text(v), updates::release_url(v))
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

/// The groups of Google's models with nothing left, each by the window that stops it: Gemini can go on while Claude and
/// GPT there cannot.
fn used_up_groups(quota: &[QuotaBucket], now: DateTime<Utc>) -> Vec<QuotaBucket> {
    let groups: std::collections::BTreeSet<&str> =
        quota.iter().filter(|b| b.provider == Provider::Google).map(|b| b.group.as_str()).collect();
    let of = |group: &str| {
        let own: Vec<QuotaBucket> = quota.iter().filter(|b| b.provider == Provider::Google && b.group == group).cloned().collect();
        used_up(&counting_windows(&own, |_| None, now), Provider::Google).cloned()
    };
    groups.into_iter().filter_map(of).collect()
}

pub(super) fn cmd_triage(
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
    let now = Utc::now();
    let mut urgent: Vec<_> = snap.sessions.iter().filter(|s| waits_for_person(s, now)).collect();
    let working = snap.sessions.iter().filter(|s| matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_))).count();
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
            "working": working,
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

    writeln!(
        out,
        "HEARTH TRIAGE · {} attention session(s) · {working} working · {} claim overlap(s) · lock {}",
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
                s.repo_name.chars().take(16).collect::<String>(),
                s.short_id(),
                title_cut,
                fmt_relative(s.updated_at, now),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pc_without_any_assistant_is_warned_about() {
        assert!(nothing_installed(false, false, false).unwrap().starts_with("no assistant is installed"));
        for (agy, claude, opencode) in [(true, false, false), (false, true, false), (false, false, true), (true, true, true)] {
            assert_eq!(nothing_installed(agy, claude, opencode), None, "{agy} {claude} {opencode}");
        }
    }

    #[test]
    fn claudes_sign_in_is_said_in_words() {
        let now = Utc::now();
        let said = |signed_in, days: Option<i64>| {
            let (mark, words) = claude_sign_in(Some(&CliLogin { signed_in, expires: days.map(|d| now + chrono::Duration::days(d)) }), now);
            format!("{mark} {words}")
        };
        assert_eq!(said(true, None), "[OK]   signed in");
        assert!(said(true, Some(20)).starts_with("[OK]   signed in until 2"));
        assert!(said(true, Some(2)).starts_with("[WARN] sign-in ends in"));
        assert!(said(true, Some(-1)).starts_with("[WARN] sign-in has ended"));
        assert!(said(false, None).starts_with("[WARN] not signed in"));
        assert_eq!(claude_sign_in(None, now), ("[INFO]", "Claude Code does not say".to_string()));
    }
}
