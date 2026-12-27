use super::{opt_str, parse_provider, req_str, tool_result};
use chrono::Utc;
use hearth_core::{
    detect_overlaps, format_ago, format_duration,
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

    // Quota (includes model group so multiple Google groups are unambiguous).
    if !snap.quota.is_empty() {
        out.push_str("Quota:\n");
        for q in &snap.quota {
            let pct = (q.remaining_fraction * 100.0).round() as i64;
            let grp = if q.group.is_empty() { q.window.clone() } else { format!("{} · {}", q.group, q.window) };
            out.push_str(&format!(
                "  - {} [{}] {}: {pct}% remaining (resets in {})\n",
                q.provider.short(),
                grp,
                q.name,
                format_until(q.reset_time, now),
            ));
        }
    }

    // Repos & sessions
    let cutoff = now - chrono::Duration::hours(24);
    let all_matching_repos: Vec<_> = snap
        .repos
        .iter()
        .filter(|rg| {
            repo_matches(&rg.name, repo_filter) && (rg.total_sessions() > 0 || !rg.claims.is_empty())
        })
        .collect();
    let (matching_repos, stale_repo_count): (Vec<_>, usize) = if repo_filter.is_some() {
        (all_matching_repos, 0)
    } else {
        let mut recent = Vec::new();
        let mut stale = 0usize;
        for rg in all_matching_repos {
            let active_or_recent = rg.active_google > 0
                || rg.active_anthropic > 0
                || rg.active_other > 0
                || !rg.claims.is_empty()
                || rg.all_sessions().iter().any(|s| s.updated_at.is_some_and(|t| t >= cutoff));
            if active_or_recent {
                recent.push(rg);
            } else {
                stale += 1;
            }
        }
        (recent, stale)
    };

    if matching_repos.is_empty() && stale_repo_count == 0 {
        out.push_str("Repos: none with active sessions or claims.\n");
    } else {
        out.push_str("Repos:\n");
        // Asked about one project, all of it; else recent/active repos only, compact so every token counts.
        let (most_repos, max_per_repo) = if repo_filter.is_some() { (usize::MAX, 8) } else { (8, 3) };
        let hidden = matching_repos.len().saturating_sub(most_repos) + stale_repo_count;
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
        if hidden > 0 {
            out.push_str(&format!("... and {hidden} more repo(s). Pass 'repo' to inspect one.\n"));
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
                truncate_clean(&c.purpose, 100),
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

