//! `hearth route`: pick the model and route for a role, and list the role lists with live quota.

use super::RouteCmd;
use hearth_core::route::live::{list_live, pick_live};
use hearth_core::HearthEngine;
use std::io::Write;

pub(super) fn cmd_route(engine: &HearthEngine, action: RouteCmd, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match action {
        RouteCmd::Pick { role, project, json } => {
            let outcome = pick_live(&engine.paths.raw, &role, project.as_deref())?;
            if json {
                let text = serde_json::to_string_pretty(&outcome.to_json()).map_err(|e| e.to_string())?;
                writeln!(out, "{text}").map_err(w)?;
            } else {
                write!(out, "{}", outcome.format_text()).map_err(w)?;
            }
            // Never a silent pick: with nothing left the exit code is non-zero, after every reason is printed.
            if outcome.pick.is_none() {
                return Err(format!("no route qualifies for role '{role}'"));
            }
            Ok(())
        }
        RouteCmd::List { role, project } => {
            let text = list_live(&engine.paths.raw, role.as_deref(), project.as_deref())?;
            write!(out, "{text}").map_err(w)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_engine;
    use super::super::{execute_with_engine, Cli};
    use clap::Parser;
    use hearth_core::route::{pick_live, RoleEntry, RoleList, Route};
    use hearth_core::{HearthConfig, HearthEngine};
    use tempfile::TempDir;

    /// Hermetic: a dummy file stands in for the claude program, every other provider is disabled, the key folder
    /// is a temp dir, and the quota is a statusline cache written here. Nothing real is read or run.
    fn fixture(tmp: &TempDir, five_hour_used: f64) -> HearthEngine {
        let engine = test_engine(tmp);
        let paths = engine.paths.raw.clone();
        std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
        let keys = tmp.path().join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        let bin = tmp.path().join("fake-claude");
        std::fs::write(&bin, b"").unwrap();
        let mut c = HearthConfig::default();
        for p in [&mut c.google, &mut c.opencode, &mut c.openrouter, &mut c.mistral, &mut c.groq, &mut c.google_api, &mut c.vercel] {
            p.enabled = false;
        }
        c.anthropic.binary_path = bin.to_string_lossy().to_string();
        c.keys_dir = Some(keys.to_string_lossy().to_string());
        c.routes.roles = vec![RoleList {
            role: "lead".into(),
            entries: vec![
                RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, Some("high")),
                RoleEntry::new("gemini-4-neon-high", Route::Agy, None),
            ],
        }];
        c.save(&paths).unwrap();
        let cache = serde_json::json!({
            "captured_at": chrono::Utc::now().to_rfc3339(),
            "five_hour": {"used_percentage": five_hour_used},
            "seven_day": {"used_percentage": 30.0},
        });
        std::fs::write(paths.hearth_state_dir.join("claude-quota.json"), cache.to_string()).unwrap();
        engine
    }

    fn run(engine: &HearthEngine, args: &[&str]) -> (Result<(), String>, String) {
        let mut argv = vec!["hearth"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv).unwrap();
        let mut out = Vec::new();
        let r = execute_with_engine(cli, engine.clone(), &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn pick_json_is_what_the_shared_function_returns() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 20.0);
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead", "--json"]);
        r.unwrap();
        let got: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(got, pick_live(&engine.paths.raw, "lead", None).unwrap().to_json());
        let want = serde_json::json!({"model": "claude-opus-5-5", "route": "claude-plan", "effort": "high", "unverified": false});
        assert_eq!(got["pick"], want);
    }

    #[test]
    fn pick_text_names_the_pick_and_each_skipped_entry() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 95.0);
        // claude-plan is below its floor; agy is disabled in the fixture, so nothing qualifies.
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead"]);
        assert!(r.is_err());
        assert!(out.contains("skipped claude-opus-5-5: claude-plan: 5h 5% < floor 15%"), "{out}");
        assert!(out.contains("skipped gemini-4-neon-high: agy: provider disabled in config"), "{out}");
        let engine = fixture(&tmp, 20.0);
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead"]);
        r.unwrap();
        assert!(out.starts_with("lead: claude-opus-5-5 on claude-plan (effort high)"), "{out}");
        assert!(out.contains("note: claude-plan: login not verified"), "{out}");
    }

    #[test]
    fn nothing_qualifying_prints_every_reason_and_fails() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 95.0);
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead"]);
        assert_eq!(r.unwrap_err(), "no route qualifies for role 'lead'");
        assert!(out.contains("no route qualifies"), "{out}");
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead", "--json"]);
        assert!(r.is_err());
        let j: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(j["pick"].is_null());
        assert_eq!(j["skipped"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn an_empty_project_and_a_broken_config_are_errors() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 20.0);
        let (r, _) = run(&engine, &["route", "pick", "--role", "lead", "--project", ""]);
        assert!(r.unwrap_err().contains("project must not be empty"));
        std::fs::write(HearthConfig::config_path(&engine.paths.raw), "{ nope").unwrap();
        let (r, _) = run(&engine, &["route", "pick", "--role", "lead"]);
        assert!(r.unwrap_err().contains("does not parse"));
    }

    #[test]
    fn pick_and_list_show_a_reported_reading_its_age_and_source() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 20.0);
        let now = chrono::Utc::now();
        let (five, week) = ((now + chrono::Duration::hours(2)).to_rfc3339(), (now + chrono::Duration::days(3)).to_rfc3339());
        let report = [
            "quota", "report", "claude-plan", "--five-hour-used", "84", "--weekly-used", "30", "--five-hour-resets", &five,
            "--weekly-resets", &week, "--source", "hub",
        ];
        run(&engine, &report).0.unwrap();
        // agy is disabled in the fixture, so the uncertain plan is still picked, with a note.
        let (r, out) = run(&engine, &["route", "pick", "--role", "lead"]);
        r.unwrap();
        assert!(out.starts_with("lead: claude-opus-5-5 on claude-plan (effort high)"), "{out}");
        assert!(out.contains("note: claude-plan: uncertain: 5h 84% used at "), "{out}");
        assert!(out.contains("picked anyway: nothing else in the role's list qualifies"), "{out}");
        assert!(out.contains("reading: Claude plan (reported by hub, 0 min ago): 5h 84% used"), "{out}");
        let (r, out) = run(&engine, &["route", "list", "--role", "lead"]);
        r.unwrap();
        assert!(out.contains("5h 16%, weekly 70% (floor 15%, read 0 min ago, reported by hub) [uncertain: 5h 84% used at "), "{out}");
        assert!(out.contains("claude-plan quota source: reading reported by hub (0 min ago) plus transcript hits"), "{out}");
    }

    #[test]
    fn list_shows_each_role_with_quota_state() {
        let tmp = TempDir::new().unwrap();
        let engine = fixture(&tmp, 20.0);
        let (r, out) = run(&engine, &["route", "list", "--role", "lead"]);
        r.unwrap();
        assert!(out.starts_with("lead\n"), "{out}");
        assert!(out.contains("claude-opus-5-5 @ claude-plan (high)  5h 80%, weekly 70% (floor 15%, read 0 min ago)"), "{out}");
        assert!(out.contains("gemini-4-neon-high @ agy  no quota reading"), "{out}");
        assert!(run(&engine, &["route", "list", "--role", "nope"]).0.is_err());
    }
}
