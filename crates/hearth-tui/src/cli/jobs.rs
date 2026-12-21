//! `hearth jobs`: the worktrees of boxed agy jobs, and their clean.

use super::JobsCmd;
use chrono::{DateTime, Duration, Utc};
use hearth_core::agy_box::jobs::{clean_jobs, load};
use hearth_core::HearthPaths;
use std::io::Write;

pub(super) fn cmd_jobs(paths: &HearthPaths, action: JobsCmd, now: DateTime<Utc>, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match action {
        JobsCmd::List => {
            let jobs = load(&paths.hearth_state_dir);
            if jobs.is_empty() {
                return writeln!(out, "No job worktrees.").map_err(w);
            }
            for j in jobs {
                let age = (now - j.created_at).num_hours();
                let state = if j.running.is_some() { ", running or cut off" } else { "" };
                writeln!(out, "{}  {}  (from {}, {age} h old{state})", j.slug, j.worktree.dir.display(), j.source.dir.display()).map_err(w)?;
            }
            Ok(())
        }
        JobsCmd::Clean { older_than_hours } => {
            if older_than_hours < 0 {
                return Err("--older-than-hours must not be negative".into());
            }
            let report = clean_jobs(paths, now, Duration::hours(older_than_hours))?;
            for line in report.lines() {
                writeln!(out, "{line}").map_err(w)?;
            }
            for (slug, why) in &report.kept {
                writeln!(out, "kept {slug}: {why}").map_err(w)?;
            }
            if report.removed.is_empty() {
                writeln!(out, "Nothing removed.").map_err(w)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run_cli, test_engine};
    use super::super::{Cli, Cmd, JobsCmd};
    use clap::Parser;
    use tempfile::TempDir;

    #[test]
    fn jobs_parse_and_an_empty_record_lists_and_cleans_nothing() {
        let cli = Cli::try_parse_from(["hearth", "jobs", "clean"]).unwrap();
        assert!(matches!(cli.command, Some(Cmd::Jobs { action: JobsCmd::Clean { older_than_hours: 48 } })));
        let cli = Cli::try_parse_from(["hearth", "jobs", "clean", "--older-than-hours", "2"]).unwrap();
        assert!(matches!(cli.command, Some(Cmd::Jobs { action: JobsCmd::Clean { older_than_hours: 2 } })));
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        assert_eq!(run_cli(&engine, &["hearth", "jobs", "list"]).unwrap(), "No job worktrees.\n");
        assert_eq!(run_cli(&engine, &["hearth", "jobs", "clean"]).unwrap(), "Nothing removed.\n");
        assert!(run_cli(&engine, &["hearth", "jobs", "clean", "--older-than-hours=-1"]).is_err());
    }
}
