//! `hearth quota`: the Claude plan reading route picking uses; `hearth quota report claude-plan` stores one a session
//! read (desktop sessions don't run the statusline, so nothing else gives Hearth a percentage for the plan).

use super::QuotaCmd;
use chrono::{DateTime, Utc};
use hearth_core::claude::{parse_reset_time, write_plan_reading, PlanReport};
use hearth_core::route::live::read_claude;
use hearth_core::route::LiveSources;
use hearth_core::{HearthConfig, HearthPaths};
use std::io::Write;

pub(super) fn cmd_quota(
    paths: &HearthPaths,
    action: Option<QuotaCmd>,
    now: DateTime<Utc>,
    out: &mut impl Write,
) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match action {
        None => {
            if read_claude(&paths.hearth_state_dir, now).is_none() {
                writeln!(
                    out,
                    "Claude plan: no reading (desktop sessions don't run the statusline; a session reports one with `hearth quota report claude-plan`)"
                )
                .map_err(w)?;
            }
            let config = HearthConfig::load(paths);
            write!(out, "{}", LiveSources::load_at(paths, &config, now).claude_source_summary()).map_err(w)
        }
        Some(QuotaCmd::Report { route: _, five_hour_used, weekly_used, five_hour_resets, weekly_resets, source }) => {
            let reset = |flag: &str, v: Option<String>| -> Result<Option<DateTime<Utc>>, String> {
                v.map(|t| parse_reset_time(&t, now).map_err(|e| format!("--{flag}: {e}"))).transpose()
            };
            let five = reset("five-hour-resets", five_hour_resets)?;
            let weekly = reset("weekly-resets", weekly_resets)?;
            let report = PlanReport::new(five_hour_used, weekly_used, five, weekly, source.as_deref().unwrap_or("cli"), now)?;
            let (path, stored) = write_plan_reading(&paths.hearth_state_dir, &report, now)?;
            writeln!(out, "Stored in {}:", path.display()).map_err(w)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?).map_err(w)?;
            if let Some(r) = read_claude(&paths.hearth_state_dir, now) {
                writeln!(out, "{}", r.headline()).map_err(w)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_engine;
    use super::super::{execute_with_engine, Cli};
    use clap::Parser;
    use hearth_core::claude::PLAN_READING_FILE;
    use hearth_core::HearthEngine;
    use tempfile::TempDir;

    fn run(engine: &HearthEngine, args: &[&str]) -> (Result<(), String>, String) {
        let mut argv = vec!["hearth"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv).unwrap();
        let mut out = Vec::new();
        let r = execute_with_engine(cli, engine.clone(), &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    fn parse_err(args: &[&str]) -> String {
        let mut argv = vec!["hearth"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).unwrap_err().to_string()
    }

    #[test]
    fn report_stores_the_reading_and_prints_it() {
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let state = engine.paths.raw.hearth_state_dir.clone();
        assert!(state.starts_with(tmp.path()), "tests never touch the real ~/.hearth");
        let (r, out) = run(
            &engine,
            &["quota", "report", "claude-plan", "--five-hour-used", "93", "--weekly-used", "40.5%", "--weekly-resets", "2099-01-01T00:00:00Z", "--source", "hub"],
        );
        // A weekly reset decades ahead is refused, and nothing is written.
        assert!(r.unwrap_err().contains("more than"), "{out}");
        assert!(!state.join(PLAN_READING_FILE).exists());

        let five = (chrono::Utc::now() + chrono::Duration::minutes(43)).to_rfc3339();
        let (r, out) = run(
            &engine,
            &["quota", "report", "claude-plan", "--five-hour-used", "93", "--weekly-used", "40.5%", "--five-hour-resets", &five, "--source", "hub"],
        );
        r.unwrap();
        let file = state.join(PLAN_READING_FILE);
        assert!(out.starts_with(&format!("Stored in {}:", file.display())), "{out}");
        assert!(out.contains("Claude plan (reported by hub, 0 min ago): 5h 93% used, resets "), "{out}");
        let stored: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(stored["five_hour"]["used_percentage"], 93.0);
        assert_eq!(stored["seven_day"]["used_percentage"], 40.5);
        assert_eq!(stored["source"], "hub");
        assert!(stored["seven_day"].get("resets_at").is_none());

        // `hearth quota` and `hearth usage` show it.
        let (r, out) = run(&engine, &["quota"]);
        r.unwrap();
        let usage = super::super::status::claude_plan_line(&engine.paths.raw, chrono::Utc::now());
        assert!(usage.starts_with("Claude plan (reported by hub, 0 min ago): 5h 93% used, resets "), "{usage}");
        assert!(out.contains("Claude plan (reported by hub, 0 min ago)"), "{out}");
        assert!(out.contains("claude-plan for route pick: uncertain (5h 93% used at "), "{out}");
        // Without --source it is the CLI's.
        let (r, _) = run(&engine, &["quota", "report", "claude-plan", "--five-hour-used", "10", "--weekly-used", "20"]);
        r.unwrap();
        assert!(run(&engine, &["quota"]).1.contains("Claude plan (reported by cli, 0 min ago): 5h 10% used, reset time unknown"));
    }

    #[test]
    fn no_reading_says_so() {
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let (r, out) = run(&engine, &["quota"]);
        r.unwrap();
        assert!(out.starts_with("Claude plan: no reading"), "{out}");
    }

    #[test]
    fn bad_values_are_refused_before_anything_is_written() {
        for (args, want) in [
            (vec!["quota", "report", "claude-plan", "--five-hour-used", "101", "--weekly-used", "2"], "from 0 to 100"),
            (vec!["quota", "report", "claude-plan", "--five-hour-used", "x", "--weekly-used", "2"], "is not a percent"),
            (vec!["quota", "report", "claude-plan", "--five-hour-used", "5"], "--weekly-used"),
            (vec!["quota", "report", "agy", "--five-hour-used", "5", "--weekly-used", "2"], "claude-plan"),
        ] {
            let err = parse_err(&args);
            assert!(err.contains(want), "{args:?}: {err}");
        }
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let base = ["quota", "report", "claude-plan", "--five-hour-used", "5", "--weekly-used", "2"];
        for (extra, want) in [
            (["--five-hour-resets", "soon"], "--five-hour-resets: 'soon' is not a reset time"),
            (["--weekly-resets", "2001-01-01T00:00:00Z"], "already passed"),
            (["--source", "  "], "source must not be empty"),
        ] {
            let mut args = base.to_vec();
            args.extend_from_slice(&extra);
            let (r, _) = run(&engine, &args);
            assert!(r.unwrap_err().contains(want), "{extra:?}");
        }
        assert!(!engine.paths.raw.hearth_state_dir.join(PLAN_READING_FILE).exists());
    }
}
