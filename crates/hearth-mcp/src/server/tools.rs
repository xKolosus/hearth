use super::{opt_provider, opt_str, parse_provider, req_str, tool_result};
use chrono::Utc;
use hearth_core::{
    build_handoff_prompt, build_snapshot, detect_overlaps, format_ago, format_duration,
    format_tokens, format_until, truncate_clean, ClaimOverlap, HearthPaths, Ledger, Provider,
    SessionRecord,
};
use serde_json::{Map, Value};

fn repo_matches(repo: &str, filter: Option<&str>) -> bool {
    match filter {
        None => true,
        Some(f) => repo.eq_ignore_ascii_case(f),
    }
}

fn format_session_line(s: &SessionRecord, now: chrono::DateTime<Utc>) -> String {
    let turn_str = s
        .last_turn_secs
        .map(|secs| format!("last {}", format_duration(secs)))
        .unwrap_or_else(|| format!("active {}", format_duration(s.active_secs)));
    format!(
        "  - [{}] {} {} | {} | {}t, {}, {} | {} | {}",
        s.provider.short(),
        s.short_id(),
        s.status.badge(),
        s.model,
        s.turn_count,
        turn_str,
        format_tokens(s.tokens.total()),
        format_ago(s.updated_at, now),
        truncate_clean(&s.title, 70),
    )
}

fn format_overlap_line(o: &ClaimOverlap) -> String {
    format!(
        "  ! OVERLAP in {}: {} ({}, '{}') <-> {} ({}, '{}')",
        o.repo,
        o.claim_a,
        o.provider_a.short(),
        o.area_a,
        o.claim_b,
        o.provider_b.short(),
        o.area_b,
    )
}

pub(super) fn tool_status(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    let snap = crate::read_tools::snapshot(paths);
    let now = snap.generated_at;
    let mut out = String::new();

    let filtered_sessions: Vec<&SessionRecord> = snap
        .all_sessions
        .iter()
        .filter(|s| repo_matches(&s.repo, repo_filter))
        .collect();

    let g_active = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google && s.status.is_active())
        .count();
    let g_total = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google)
        .count();
    let a_active = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic && s.status.is_active())
        .count();
    let a_total = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic)
        .count();

    let g_toks: u64 = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Google)
        .map(|s| s.tokens.total())
        .sum();
    let a_toks: u64 = filtered_sessions
        .iter()
        .filter(|s| s.provider == Provider::Anthropic)
        .map(|s| s.tokens.total())
        .sum();
    let o_active = filtered_sessions
        .iter()
        .filter(|s| {
            !matches!(s.provider, Provider::Google | Provider::Anthropic) && s.status.is_active()
        })
        .count();
    let o_total = filtered_sessions
        .iter()
        .filter(|s| !matches!(s.provider, Provider::Google | Provider::Anthropic))
        .count();
    let o_toks: u64 = filtered_sessions
        .iter()
        .filter(|s| !matches!(s.provider, Provider::Google | Provider::Anthropic))
        .map(|s| s.tokens.total())
        .sum();

    if let Some(rf) = repo_filter {
        out.push_str(&format!("Hearth Status (repo: {rf})\n"));
    } else {
        out.push_str("Hearth Status\n");
    }
    out.push_str(&format!(
        "Sessions: Google {g_active}/{g_total} active ({} tok) | Anthropic {a_active}/{a_total} active ({} tok)",
        format_tokens(g_toks),
        format_tokens(a_toks),
    ));
    if o_total > 0 {
        out.push_str(&format!(
            " | Other {o_active}/{o_total} active ({} tok)",
            format_tokens(o_toks),
        ));
    }
    out.push('\n');

    // Build lock
    match &snap.build_lock {
        None => out.push_str("Build lock: FREE\n"),
        Some(lock) => {
            let prov = lock.provider.map(|p| p.short()).unwrap_or("NONE");
            out.push_str(&format!(
                "Build lock: HELD by {} ({prov}) on {} — '{}' (pid {}, {})\n",
                lock.holder,
                lock.repo,
                lock.command,
                lock.pid,
                format_ago(Some(lock.acquired_at), now),
            ));
        }
    }

    // Quota
    if !snap.quota.is_empty() {
        out.push_str("Quota:\n");
        for q in &snap.quota {
            let pct = (q.remaining_fraction * 100.0).round() as i64;
            out.push_str(&format!(
                "  - {} [{}] {}: {pct}% remaining (resets in {})\n",
                q.provider.short(),
                q.window,
                q.name,
                format_until(q.reset_time, now),
            ));
        }
    }

    // Repos & sessions
    let matching_repos: Vec<_> = snap
        .repos
        .iter()
        .filter(|rg| {
            repo_matches(&rg.name, repo_filter) && (rg.total_sessions() > 0 || !rg.claims.is_empty())
        })
        .collect();

    if matching_repos.is_empty() {
        out.push_str("Repos: none with active sessions or claims.\n");
    } else {
        out.push_str("Repos:\n");
        // Asked about one project, all of it; else enough to choose one, as every word here is read by an agent.
        let (most_repos, max_per_repo) = if repo_filter.is_some() { (usize::MAX, 8) } else { (12, 3) };
        let rest: Vec<&str> = matching_repos.iter().skip(most_repos).map(|rg| rg.name.as_str()).collect();
        for rg in matching_repos.into_iter().take(most_repos) {
            if rg.other_sessions.is_empty() {
                out.push_str(&format!(
                    "* {} (Google {}/{}, Anthropic {}/{}, {} tok)\n",
                    rg.name,
                    rg.active_google,
                    rg.google_sessions.len(),
                    rg.active_anthropic,
                    rg.anthropic_sessions.len(),
                    format_tokens(rg.total_tokens()),
                ));
            } else {
                out.push_str(&format!(
                    "* {} (Google {}/{}, Anthropic {}/{}, Other {}/{}, {} tok)\n",
                    rg.name,
                    rg.active_google,
                    rg.google_sessions.len(),
                    rg.active_anthropic,
                    rg.anthropic_sessions.len(),
                    rg.active_other,
                    rg.other_sessions.len(),
                    format_tokens(rg.total_tokens()),
                ));
            }
            let mut shown = 0usize;
            for s in rg
                .google_sessions
                .iter()
                .chain(rg.anthropic_sessions.iter())
                .chain(rg.other_sessions.iter())
            {
                if shown < max_per_repo || s.status.is_active() {
                    out.push_str(&format_session_line(s, now));
                    out.push('\n');
                    shown += 1;
                }
            }
            let total = rg.total_sessions();
            if total > shown {
                out.push_str(&format!("  ... and {} more sessions\n", total - shown));
            }
        }
        if !rest.is_empty() {
            out.push_str(&format!("... and {} more: {}. Name one with 'repo'.\n", rest.len(), rest.join(", ")));
        }
    }

    // Claims & overlaps
    let claims: Vec<_> = snap
        .claims
        .iter()
        .filter(|c| repo_matches(&c.repo, repo_filter))
        .collect();
    let overlaps: Vec<_> = snap
        .overlaps
        .iter()
        .filter(|o| repo_matches(&o.repo, repo_filter))
        .collect();

    if claims.is_empty() {
        out.push_str("Claims: none\n");
    } else {
        out.push_str(&format!("Claims ({}):\n", claims.len()));
        for c in &claims {
            out.push_str(&format!(
                "  - {} | {} '{}' | {} | {} ({})\n",
                c.id,
                c.repo,
                c.area,
                c.provider.short(),
                c.purpose,
                format_ago(Some(c.created_at), now),
            ));
        }
    }

    if !overlaps.is_empty() {
        out.push_str(&format!("OVERLAP WARNINGS ({}):\n", overlaps.len()));
        for o in overlaps {
            out.push_str(&format_overlap_line(o));
            out.push('\n');
        }
    }

    tool_result(out.trim_end(), false)
}

pub(super) fn tool_claim(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo = match req_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let area = match req_str(args, "area") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider_raw = match req_str(args, "provider") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider = match parse_provider(provider_raw) {
        Ok(p) => p,
        Err(e) => return tool_result(e, true),
    };
    let purpose = match req_str(args, "purpose") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let session_id = match opt_str(args, "session_id") {
        Ok(v) => v.map(str::to_string),
        Err(e) => return tool_result(e, true),
    };

    let ledger = Ledger::new(paths.clone());
    match ledger.add_claim(repo, area, provider, session_id, purpose) {
        Ok((claim, overlaps)) => {
            let mut out = format!(
                "Claim registered: {} | repo: {} | area: '{}' | provider: {} | purpose: {}",
                claim.id,
                claim.repo,
                claim.area,
                claim.provider.short(),
                claim.purpose,
            );
            if let Some(sid) = &claim.session_id {
                out.push_str(&format!(" | session: {sid}"));
            }
            let relevant: Vec<&ClaimOverlap> = overlaps
                .iter()
                .filter(|o| o.claim_a == claim.id || o.claim_b == claim.id)
                .collect();
            if !relevant.is_empty() {
                out.push_str(&format!("\nOVERLAP WARNING ({} conflict(s)):", relevant.len()));
                for o in relevant {
                    out.push('\n');
                    out.push_str(&format_overlap_line(o));
                }
            }
            tool_result(out, false)
        }
        Err(e) => tool_result(format!("Failed to register claim: {e}"), true),
    }
}

pub(super) fn tool_unclaim(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let claim_id = match req_str(args, "claim_id") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let ledger = Ledger::new(paths.clone());
    match ledger.remove_claim(claim_id) {
        Ok(true) => tool_result(format!("Released claim '{claim_id}'."), false),
        Ok(false) => tool_result(format!("No active claim matching '{claim_id}'."), true),
        Err(e) => tool_result(format!("Failed to release claim: {e}"), true),
    }
}

pub(super) fn tool_claims(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    let now = Utc::now();
    let ledger = Ledger::new(paths.clone());
    let claims: Vec<_> = ledger
        .list_claims()
        .into_iter()
        .filter(|c| repo_matches(&c.repo, repo_filter))
        .collect();

    if claims.is_empty() {
        let suffix = repo_filter
            .map(|r| format!(" for repo '{r}'"))
            .unwrap_or_default();
        return tool_result(format!("No active claims{suffix}."), false);
    }

    let overlaps = detect_overlaps(&claims);
    let mut out = format!("Active claims ({}):\n", claims.len());
    for c in &claims {
        let sid = c
            .session_id
            .as_deref()
            .map(|s| format!(" [session {s}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- {} | {} '{}' | {} | {}{} ({})\n",
            c.id,
            c.repo,
            c.area,
            c.provider.short(),
            c.purpose,
            sid,
            format_ago(Some(c.created_at), now),
        ));
    }

    if !overlaps.is_empty() {
        out.push_str(&format!("OVERLAP WARNINGS ({}):\n", overlaps.len()));
        for o in &overlaps {
            out.push_str(&format_overlap_line(o));
            out.push('\n');
        }
    }

    tool_result(out.trim_end(), false)
}

pub(super) fn tool_lock_status(paths: &HearthPaths) -> Value {
    let ledger = Ledger::new(paths.clone());
    match hearth_core::serve::effective_build_lock(paths, ledger.read_build_lock()) {
        None => tool_result("Build lock is FREE.", false),
        Some(lock) => {
            let prov = lock.provider.map(|p| p.short()).unwrap_or("MACHINE");
            tool_result(
                format!(
                    "Build lock is HELD by {} ({}) | repo: {} | command: '{}' | pid: {} | acquired: {}",
                    lock.holder,
                    prov,
                    lock.repo,
                    lock.command,
                    lock.pid,
                    format_ago(Some(lock.acquired_at), Utc::now()),
                ),
                false,
            )
        }
    }
}

pub(super) fn tool_lock_acquire(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo = match req_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let command = match req_str(args, "command") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let provider = match opt_provider(args, "provider") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let holder = match opt_str(args, "holder") {
        Ok(Some(h)) => h.to_string(),
        Ok(None) => provider
            .map(|p| p.cli_name().to_string())
            .unwrap_or_else(|| "mcp-client".to_string()),
        Err(e) => return tool_result(e, true),
    };
    let pid: u32 = match args.get("pid") {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => match n.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(p) => p,
            None => return tool_result("Argument 'pid' must be a non-negative 32-bit integer.", true),
        },
        Some(_) => return tool_result("Argument 'pid' must be an integer.", true),
    };

    // Refuse acquiring Hearth's legacy lock if the real machine build.lock is held.
    if let Some(ext) = hearth_core::serve::effective_build_lock(paths, None) {
        return tool_result(
            format!(
                "Build lock CONFLICT: machine build.lock is held by {} on {} ('{}'). Queue heavy work via hearth_request_slot instead.",
                ext.holder, ext.repo, ext.command
            ),
            true,
        );
    }

    let ledger = Ledger::new(paths.clone());
    match ledger.acquire_build_lock(&holder, provider, repo, command, pid) {
        Ok(lock) => {
            crate::own_lock::remember(paths.build_lock_path(), lock.clone());
            let prov = lock.provider.map(|p| p.short()).unwrap_or("NONE");
            tool_result(
                format!(
                    "Build lock ACQUIRED by {} ({}) | repo: {} | command: '{}' | pid: {}",
                    lock.holder, prov, lock.repo, lock.command, lock.pid
                ),
                false,
            )
        }
        Err(existing) => {
            let prov = existing.provider.map(|p| p.short()).unwrap_or("NONE");
            tool_result(
                format!(
                    "Build lock CONFLICT: already held by {} ({}) | repo: {} | command: '{}' | pid: {} | acquired: {}",
                    existing.holder,
                    prov,
                    existing.repo,
                    existing.command,
                    existing.pid,
                    format_ago(Some(existing.acquired_at), Utc::now()),
                ),
                true,
            )
        }
    }
}

pub(super) fn tool_lock_release(paths: &HearthPaths) -> Value {
    use crate::own_lock::OwnRelease;
    let ledger = Ledger::new(paths.clone());
    match crate::own_lock::release(&ledger, paths.build_lock_path()) {
        Ok(OwnRelease::Released) => tool_result("Build lock RELEASED.", false),
        Ok(OwnRelease::AlreadyFree) => tool_result("Build lock was already free.", false),
        Ok(OwnRelease::NotOurs(lock)) => tool_result(
            format!(
                "Build lock is held by {} on {}, not by this session: only its holder releases it.",
                lock.holder, lock.repo
            ),
            true,
        ),
        Err(e) => tool_result(format!("Failed to release build lock: {e}"), true),
    }
}

pub(super) fn tool_handoff_context(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let session_id = match req_str(args, "session_id") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let instruction = match req_str(args, "instruction") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };

    // Reading every transcript is for a session that the list no longer has.
    let mut snap = crate::read_tools::snapshot(paths);
    if snap.find_session(session_id).is_none() {
        snap = build_snapshot(paths);
    }
    match snap.find_session(session_id) {
        Some(session) => tool_result(build_handoff_prompt(session, instruction), false),
        None => {
            let mut msg = format!("Session '{session_id}' not found.");
            if !snap.all_sessions.is_empty() {
                let ids: Vec<String> = snap
                    .all_sessions
                    .iter()
                    .take(6)
                    .map(|s| format!("{} ({}, {})", s.short_id(), s.provider.short(), s.repo))
                    .collect();
                msg.push_str(&format!(" Recent sessions: {}", ids.join(", ")));
            }
            tool_result(msg, true)
        }
    }
}

pub(super) fn tool_gallery(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let repo_filter = match opt_str(args, "repo") {
        Ok(v) => v,
        Err(e) => return tool_result(e, true),
    };
    let limit: usize = match args.get("limit") {
        None | Some(Value::Null) => 20,
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) if v >= 1 => (v as usize).min(100),
            _ => return tool_result("Argument 'limit' must be a positive integer.", true),
        },
        Some(_) => return tool_result("Argument 'limit' must be an integer.", true),
    };

    let snap = crate::read_tools::snapshot(paths);
    let now = snap.generated_at;
    let items: Vec<_> = snap
        .gallery
        .iter()
        .filter(|g| repo_matches(&g.repo, repo_filter))
        .take(limit)
        .collect();

    if items.is_empty() {
        let suffix = repo_filter
            .map(|r| format!(" for repo '{r}'"))
            .unwrap_or_default();
        return tool_result(format!("No gallery images found{suffix}."), false);
    }

    let mut out = format!("Gallery ({} image(s)):\n", items.len());
    for img in items {
        let short_sid: String = img.session_id.chars().take(8).collect();
        out.push_str(&format!(
            "- {} | {} | {} {} | {} | {}\n",
            img.name,
            img.repo,
            img.provider.short(),
            short_sid,
            format_ago(img.modified_at, now),
            img.path.display(),
        ));
        if !img.prompt.is_empty() {
            out.push_str(&format!("  prompt: {}\n", truncate_clean(&img.prompt, 100)));
        }
    }

    tool_result(out.trim_end(), false)
}

/// `hearth_artifacts`: the local artifacts index, read only (never runs a pass). The same JSON as
/// `hearth artifacts --json`, from the one shared function.
pub fn tool_artifacts(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let run = || -> Result<String, String> {
        let limit = match args.get("limit") {
            None | Some(Value::Null) => 100,
            Some(Value::Number(n)) => match n.as_u64() {
                Some(v) if v >= 1 => v.min(500) as usize,
                _ => return Err("Argument 'limit' must be a positive integer.".to_string()),
            },
            Some(_) => return Err("Argument 'limit' must be an integer.".to_string()),
        };
        let q = hearth_core::ArtifactQuery {
            session: opt_str(args, "session")?.map(str::to_string),
            project: opt_str(args, "project")?.map(str::to_string),
            search: opt_str(args, "search")?.map(str::to_string),
            limit,
            include_missing: false,
            // Never to an agent: rows of private projects stay with the user (the CLI shows them).
            exclude_private: true,
        };
        hearth_core::artifacts_json(paths, &q, false)
    };
    match run() {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    }
}

/// `hearth_route_pick`: the same answer as `hearth route pick --json`, from the one shared function. Nothing
/// qualifying is the same JSON with `isError: true`, as the CLI exits non-zero.
pub fn tool_route_pick(paths: &HearthPaths, args: &Map<String, Value>) -> Value {
    let run = || -> Result<(String, bool), String> {
        let role = req_str(args, "role")?;
        // Not opt_str: an empty project is an error here as in the CLI, never "no project".
        let project = match args.get("project") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Err("Argument 'project' must be a string.".to_string()),
        };
        let outcome = hearth_core::route::pick_live(paths, role, project)?;
        let text = serde_json::to_string_pretty(&outcome.to_json()).map_err(|e| e.to_string())?;
        Ok((text, outcome.pick.is_none()))
    };
    match run() {
        Ok((text, nothing)) => tool_result(text, nothing),
        Err(e) => tool_result(e, true),
    }
}
