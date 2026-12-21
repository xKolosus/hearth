//! `hearth artifacts`: the local artifacts index (plans, docs, HTML previews, data, images, diagrams any agent
//! produced, across providers). Listing reads the index only; `hearth artifacts reindex` runs one pass now. Files
//! stay where they are: nothing here uploads anything. The CLI is the user's own view and shows private projects'
//! rows too (marked); the MCP tool leaves them out.

use super::ArtifactsCmd;
use hearth_core::{artifacts_json, list_artifacts, reindex_artifacts, ArtifactQuery, HearthEngine};
use std::io::Write;

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub(super) struct ListArgs {
    pub session: Option<String>,
    pub project: Option<String>,
    pub search: Option<String>,
    pub limit: usize,
    pub json: bool,
}

pub(super) fn cmd_artifacts(
    engine: &HearthEngine,
    args: ListArgs,
    action: Option<ArtifactsCmd>,
    out: &mut impl Write,
) -> Result<(), String> {
    let paths = &engine.paths.raw;
    if let Some(ArtifactsCmd::Reindex { full, json }) = action {
        let report = reindex_artifacts(paths, full)?;
        if json {
            let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
            return writeln!(out, "{text}").map_err(io);
        }
        writeln!(
            out,
            "artifacts index: {} sessions scanned, {} files looked at, {} new or changed, {} vanished, {} removed{}",
            report.sessions_scanned,
            report.candidates,
            report.upserted,
            report.marked_missing,
            report.deleted,
            if report.interrupted {
                " (stopped early; the next pass continues)"
            } else if report.opencode_busy {
                " (OpenCode's store was busy; its sessions wait for the next pass)"
            } else if report.truncated {
                " (file budget reached; the next pass continues)"
            } else {
                ""
            }
        )
        .map_err(io)?;
        let per: Vec<String> = report.by_provider.iter().map(|(p, n)| format!("{p} {n}")).collect();
        return writeln!(out, "indexed: {} ({})", report.total, if per.is_empty() { "none".into() } else { per.join(", ") })
            .map_err(io);
    }

    let q = ArtifactQuery {
        session: args.session,
        project: args.project,
        search: args.search,
        limit: args.limit.clamp(1, 1000),
        include_missing: false,
        exclude_private: false,
    };
    if args.json {
        return writeln!(out, "{}", artifacts_json(paths, &q, true)?).map_err(io);
    }
    let listing = list_artifacts(paths, &q)?;
    if listing.artifacts.is_empty() {
        let hint = if listing.last_pass.is_none() { " (the index is empty: run `hearth artifacts reindex`)" } else { "" };
        return writeln!(out, "no artifacts{hint}").map_err(io);
    }
    for a in &listing.artifacts {
        let short: String = a.session_id.chars().take(8).collect();
        let project = a.project.as_deref().unwrap_or("-");
        let lock = if a.private { " [private]" } else { "" };
        let when = a.mtime.as_deref().map(|t| t.get(..16).unwrap_or(t)).unwrap_or("-");
        writeln!(out, "{:<7} {}  {}{lock}  {} {short}  {when}", a.kind, a.title, project, a.provider).map_err(io)?;
        writeln!(out, "        {}", a.path).map_err(io)?;
    }
    writeln!(out, "{} artifact(s)", listing.count).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run_cli, test_engine};
    use super::super::{ArtifactsCmd, Cli, Cmd};
    use clap::Parser;
    use std::fs;

    /// Not `TempDir::new()`: the index refuses files under dot-folders such as `.tmpXXXX`.
    fn tempdir() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("hearth-cli-art-").tempdir().unwrap()
    }

    #[test]
    fn cli_parses_list_filters_and_reindex() {
        match Cli::try_parse_from(["hearth", "artifacts", "--session", "s1", "--project", "hearth", "--search", "plan", "--json"])
            .unwrap()
            .command
        {
            Some(Cmd::Artifacts { session, project, search, limit, json, action: None }) => {
                assert_eq!(
                    (session.as_deref(), project.as_deref(), search.as_deref(), limit, json),
                    (Some("s1"), Some("hearth"), Some("plan"), 200, true)
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        match Cli::try_parse_from(["hearth", "artifacts", "--limit", "5"]).unwrap().command {
            Some(Cmd::Artifacts { limit: 5, .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
        match Cli::try_parse_from(["hearth", "artifacts", "reindex"]).unwrap().command {
            Some(Cmd::Artifacts { action: Some(ArtifactsCmd::Reindex { full: false, json: false }), .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
        match Cli::try_parse_from(["hearth", "artifacts", "reindex", "--full", "--json"]).unwrap().command {
            Some(Cmd::Artifacts { action: Some(ArtifactsCmd::Reindex { full: true, json: true }), .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reindex_then_list_human_and_json() {
        let tmp = tempdir();
        let engine = test_engine(&tmp);
        let empty = run_cli(&engine, &["hearth", "artifacts"]).unwrap();
        assert!(empty.contains("hearth artifacts reindex"), "{empty}");

        // A stored session that mentions a plan: the indexer reads sessions from hearth.db.
        let plan = tmp.path().join("code").join("proj").join("plan.md");
        fs::create_dir_all(plan.parent().unwrap()).unwrap();
        fs::write(&plan, "# Ship plan").unwrap();
        // And a note in a private project: the CLI (the user's own view) shows it, marked.
        let vault = tmp.path().join("code").join("vault");
        fs::create_dir_all(&vault).unwrap();
        fs::write(vault.join("ship-notes.md"), "# Private heading").unwrap();
        let mut cfg = hearth_core::HearthConfig::load(&engine.paths.raw);
        cfg.machine.projects.push(hearth_core::machine::MachineProject {
            path: vault.to_string_lossy().to_string(),
            private: true,
            ..Default::default()
        });
        cfg.save(&engine.paths.raw).unwrap();
        let mut snap = hearth_core::build_snapshot(&engine.paths.raw);
        let mut s = demo_session();
        s.last_message = format!("Wrote {}\n{}", plan.display(), vault.join("ship-notes.md").display());
        snap.all_sessions.push(s);
        let mut db = hearth_core::HearthDb::open(&engine.paths.raw).unwrap();
        db.sync_snapshot(&snap, &Default::default()).unwrap();
        drop(db);

        let report = run_cli(&engine, &["hearth", "artifacts", "reindex"]).unwrap();
        assert!(report.contains("indexed: 2 (google 2)"), "{report}");
        let human = run_cli(&engine, &["hearth", "artifacts", "--search", "ship"]).unwrap();
        assert!(human.contains("plan") && human.contains("Ship plan") && human.contains("2 artifact(s)"), "{human}");
        assert!(human.contains("ship-notes.md  vault [private]") && !human.contains("Private heading"), "{human}");
        let one = run_cli(&engine, &["hearth", "artifacts", "--limit", "1"]).unwrap();
        assert!(one.contains("1 artifact(s)"), "{one}");
        let json = run_cli(&engine, &["hearth", "artifacts", "--session", "cli-art-1", "--search", "plan", "--json"]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["count"], 1);
        assert_eq!(v["artifacts"][0]["title"], "Ship plan");
        assert_eq!(v, serde_json::from_str::<serde_json::Value>(
            &hearth_core::artifacts_json(&engine.paths.raw, &hearth_core::ArtifactQuery {
                session: Some("cli-art-1".into()),
                search: Some("plan".into()),
                ..Default::default()
            }, true).unwrap()
        ).unwrap(), "the CLI prints the shared function's JSON");
    }

    fn demo_session() -> hearth_core::SessionRecord {
        let now = chrono::Utc::now();
        hearth_core::SessionRecord {
            id: "cli-art-1".into(),
            provider: hearth_core::Provider::Google,
            model: "m".into(),
            title: "t".into(),
            repo: "proj".into(),
            cwd: None,
            branch: None,
            status: hearth_core::SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: Some(now),
            updated_at: Some(now),
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: Default::default(),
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
}
