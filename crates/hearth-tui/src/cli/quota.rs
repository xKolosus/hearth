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
            let reset = |flag: &str, t: &str| parse_reset_time(t, now).map_err(|e| format!("--{flag}: {e}"));
            let five = reset("five-hour-resets", &five_hour_resets)?;
            let weekly = reset("weekly-resets", &weekly_resets)?;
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

    /// Reset times in RFC 3339, so the tests do not depend on the local clock: 43 min and 3 days ahead.
    fn resets() -> (String, String) {
        let now = chrono::Utc::now();
        ((now + chrono::Duration::minutes(43)).to_rfc3339(), (now + chrono::Duration::days(3)).to_rfc3339())
    }

    #[test]
    fn report_stores_the_reading_and_prints_it() {
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let state = engine.paths.raw.hearth_state_dir.clone();
        assert!(state.starts_with(tmp.path()), "tests never touch the real ~/.hearth");
        let (five, week) = resets();
        let (r, out) = run(
            &engine,
            &["quota", "report", "claude-plan", "--five-hour-used", "93", "--weekly-used", "40.5%", "--five-hour-resets", &five, "--weekly-resets", "2099-01-01T00:00:00Z", "--source", "hub"],
        );
        // A weekly reset decades ahead is refused, and nothing is written.
        assert!(r.unwrap_err().contains("more than"), "{out}");
        assert!(!state.join(PLAN_READING_FILE).exists());

        let (r, out) = run(
            &engine,
            &["quota", "report", "claude-plan", "--five-hour-used", "93", "--weekly-used", "40.5%", "--five-hour-resets", &five, "--weekly-resets", &week, "--source", "hub"],
        );
        r.unwrap();
        let file = state.join(PLAN_READING_FILE);
        assert!(out.starts_with(&format!("Stored in {}:", file.display())), "{out}");
        assert!(out.contains("Claude plan (reported by hub, 0 min ago): 5h 93% used, resets "), "{out}");
        let stored: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(stored["five_hour"]["used_percentage"], 93.0);
        assert_eq!(stored["seven_day"]["used_percentage"], 40.5);
        assert_eq!(stored["source"], "hub");
        assert!(stored["five_hour"]["resets_at"].is_string() && stored["seven_day"]["resets_at"].is_string());

        // `hearth quota` and `hearth usage` show it.
        let (r, out) = run(&engine, &["quota"]);
        r.unwrap();
        let usage = super::super::status::claude_plan_line(&engine.paths.raw, chrono::Utc::now());
        assert!(usage.starts_with("Claude plan (reported by hub, 0 min ago): 5h 93% used, resets "), "{usage}");
        assert!(out.contains("Claude plan (reported by hub, 0 min ago)"), "{out}");
        assert!(out.contains("claude-plan for route pick: uncertain (5h 93% used at "), "{out}");
        // Without --source it is the CLI's.
        let (r, _) = run(
            &engine,
            &["quota", "report", "claude-plan", "--five-hour-used", "10", "--weekly-used", "20", "--five-hour-resets", &five, "--weekly-resets", &week],
        );
        r.unwrap();
        assert!(run(&engine, &["quota"]).1.contains("Claude plan (reported by cli, 0 min ago): 5h 10% used, resets "));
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
        let r = ["--five-hour-resets", "23:00", "--weekly-resets", "Fri 10:00"];
        let with = |a: &[&'static str]| -> Vec<&'static str> { a.iter().chain(r.iter()).copied().collect() };
        for (args, want) in [
            (with(&["quota", "report", "claude-plan", "--five-hour-used", "101", "--weekly-used", "2"]), "from 0 to 100"),
            (with(&["quota", "report", "claude-plan", "--five-hour-used", "x", "--weekly-used", "2"]), "is not a percent"),
            (with(&["quota", "report", "claude-plan", "--five-hour-used", "5"]), "--weekly-used"),
            (with(&["quota", "report", "agy", "--five-hour-used", "5", "--weekly-used", "2"]), "claude-plan"),
            // Both reset times are required.
            (vec!["quota", "report", "claude-plan", "--five-hour-used", "5", "--weekly-used", "2", "--weekly-resets", "Fri 10:00"], "--five-hour-resets"),
            (vec!["quota", "report", "claude-plan", "--five-hour-used", "5", "--weekly-used", "2", "--five-hour-resets", "23:00"], "--weekly-resets"),
        ] {
            let err = parse_err(&args);
            assert!(err.contains(want), "{args:?}: {err}");
        }
        let tmp = TempDir::new().unwrap();
        let engine = test_engine(&tmp);
        let (five, week) = resets();
        let base = ["quota", "report", "claude-plan", "--five-hour-used", "5", "--weekly-used", "2"];
        for (extra, want) in [
            (["--five-hour-resets", "soon", "--weekly-resets", week.as_str()], "--five-hour-resets: 'soon' is not a reset time"),
            (["--five-hour-resets", five.as_str(), "--weekly-resets", "2001-01-01T00:00:00Z"], "already passed"),
        ] {
            let mut args = base.to_vec();
            args.extend_from_slice(&extra);
            let (r, _) = run(&engine, &args);
            assert!(r.unwrap_err().contains(want), "{extra:?}");
        }
        for (source, want) in [("  ", "source must not be empty"), ("hub\u{202E}evil", "bidi")] {
            let mut args = base.to_vec();
            args.extend_from_slice(&["--five-hour-resets", five.as_str(), "--weekly-resets", week.as_str(), "--source", source]);
            let (r, _) = run(&engine, &args);
            assert!(r.unwrap_err().contains(want), "{source:?}");
        }
        assert!(!engine.paths.raw.hearth_state_dir.join(PLAN_READING_FILE).exists());
    }
}
