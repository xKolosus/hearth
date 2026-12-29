use super::config::{ProjectRoutes, RoleList};
use super::*;
use std::collections::HashMap;

struct Fake {
    providers: HashMap<Route, ProviderStatus>,
    quota: HashMap<Route, QuotaReading>,
    projects: HashMap<String, bool>,
    unknown_models: Vec<String>,
    ids: HashMap<String, String>,
    plan: Option<PlanReading>,
}

impl Fake {
    fn none() -> Self {
        Fake { providers: HashMap::new(), quota: HashMap::new(), projects: HashMap::new(), unknown_models: vec![], ids: HashMap::new(), plan: None }
    }
    fn ready(routes: &[Route]) -> Self {
        let mut f = Fake::none();
        for r in routes {
            f.providers.insert(*r, ProviderStatus::Present { logged_in: Some(true) });
        }
        f
    }
    fn with_quota(mut self, r: Route, age: i64, w: &[(&str, f64)]) -> Self {
        let windows = w.iter().map(|(l, v)| QuotaWindow::new(l, *v)).collect();
        self.quota.insert(r, QuotaReading::Read { age_minutes: age, windows });
        self
    }
}

impl RouteSources for Fake {
    fn provider(&self, r: Route) -> ProviderStatus {
        self.providers.get(&r).copied().unwrap_or(ProviderStatus::Missing)
    }
    fn quota(&self, r: Route, _model: &str) -> QuotaReading {
        self.quota.get(&r).cloned().unwrap_or_else(|| {
            if matches!(r, Route::ClaudePlan | Route::Agy) {
                QuotaReading::Unavailable("no quota reading".into())
            } else {
                QuotaReading::NoSource
            }
        })
    }
    fn project_private(&self, p: &str) -> Option<bool> {
        self.projects.get(p).copied()
    }
    fn project_names(&self) -> Vec<String> {
        let mut v: Vec<_> = self.projects.keys().cloned().collect();
        v.sort();
        v
    }
    fn model_known(&self, _: Route, m: &str) -> bool {
        !self.unknown_models.iter().any(|u| u == m)
    }
    fn model_id(&self, _: Route, m: &str, _: Option<&str>) -> Option<String> {
        self.ids.get(m).cloned()
    }
    fn claude_reading(&self) -> Option<PlanReading> {
        self.plan.clone()
    }
}

fn cfg() -> RouteConfig {
    RouteConfig::default()
}

fn healthy() -> Fake {
    Fake::ready(&[Route::ClaudePlan, Route::Agy])
        .with_quota(Route::ClaudePlan, 5, &[("5h", 0.80), ("weekly", 0.60)])
        .with_quota(Route::Agy, 5, &[("Gemini 5h", 0.90)])
}

fn list(role: &str, entries: Vec<RoleEntry>) -> RoleList {
    RoleList { role: role.into(), entries }
}

#[test]
fn first_entry_wins_when_everything_is_fine() {
    let out = pick(&cfg(), &healthy(), "deep", None).unwrap();
    let p = out.pick.unwrap();
    assert_eq!(
        (p.model.as_str(), p.route.as_str(), p.effort.as_deref()),
        ("fable", "claude-plan", Some("high"))
    );
    assert!(out.skipped.is_empty());
    // claude's login was reported, so nothing to note.
    assert!(out.notes.is_empty(), "{:?}", out.notes);
}

#[test]
fn a_family_name_is_picked_as_the_model_it_is_today() {
    let mut c = cfg();
    c.roles = vec![list("docs", vec![RoleEntry::new("Claude Opus Medium", Route::Agy, None)])];
    let mut f = healthy();
    f.ids.insert("Claude Opus Medium".into(), "claude-opus-9-medium".into());
    let out = pick(&c, &f, "docs", None).unwrap();
    let p = out.pick.unwrap();
    assert_eq!((p.model.as_str(), p.unverified), ("claude-opus-9-medium", false));
    assert!(out.notes.iter().any(|n| n == "Claude Opus Medium on agy is claude-opus-9-medium today"), "{:?}", out.notes);
}

#[test]
fn distinct_reasons_for_not_installed_key_missing_and_disabled() {
    let mut c = cfg();
    c.roles = vec![list(
        "docs",
        vec![
            RoleEntry::new("a", Route::ClaudePlan, None),
            RoleEntry::new("b", Route::GoogleApi, None),
            RoleEntry::new("c", Route::Agy, None),
        ],
    )];
    let mut f = Fake::none();
    f.projects.insert("p".into(), false);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&c, &f, "docs", Some("p")).unwrap();
    let reasons: Vec<_> = out.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert_eq!(reasons, ["claude-plan: not installed", "google-api: API key missing", "agy: provider disabled in config"]);
}

#[test]
fn skips_a_missing_login_and_notes_an_unverified_one() {
    let mut f = healthy();
    f.providers.insert(Route::ClaudePlan, ProviderStatus::Present { logged_in: Some(false) });
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: not logged in");
    assert_eq!(out.pick.unwrap().route, "agy");

    f.providers.insert(Route::ClaudePlan, ProviderStatus::Present { logged_in: None });
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.notes.iter().any(|n| n == "claude-plan: login not verified"), "{:?}", out.notes);
}

#[test]
fn skips_a_route_below_its_floor_naming_the_window() {
    let f = healthy().with_quota(Route::ClaudePlan, 5, &[("5h", 0.80), ("weekly", 0.12)]);
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: weekly 12% < floor 15%");
    assert_eq!(out.pick.unwrap().route, "agy");
}

#[test]
fn the_floor_compares_fractions_not_rounded_percents() {
    let f = healthy().with_quota(Route::ClaudePlan, 5, &[("5h", 0.145)]);
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: 5h 14.5% < floor 15%");
    // Exactly at the floor passes; floors are per route.
    let f = healthy().with_quota(Route::ClaudePlan, 5, &[("5h", 0.15)]);
    assert_eq!(pick(&cfg(), &f, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    let mut c = cfg();
    c.floors.insert("claude-plan".into(), 20);
    assert_eq!(pick(&c, &f, "lead", None).unwrap().skipped[0].reason, "claude-plan: 5h 15% < floor 20%");
    // A key `validate` accepts is honoured the same way: "Claude-Plan" is the claude-plan floor.
    let mut c = cfg();
    c.floors.insert("Claude-Plan".into(), 20);
    assert!(c.validate().is_ok());
    assert_eq!(c.floor_percent(Route::ClaudePlan), 20);
}

#[test]
fn an_entry_floor_overrides_its_routes_floor_for_that_entry_only() {
    // Opus at high effort and Sonnet share agy's Claude quota: 25% left skips Opus (floor 30) and keeps Sonnet.
    let mut c = cfg();
    c.roles = vec![list(
        "work",
        vec![
            RoleEntry::new("claude-opus-5-5-high", Route::Agy, None).with_floor(30),
            RoleEntry::new("claude-sonnet-5-5-medium", Route::Agy, None),
        ],
    )];
    let f = healthy().with_quota(Route::Agy, 5, &[("5h", 0.25)]);
    let out = pick(&c, &f, "work", None).unwrap();
    assert_eq!(out.skipped[0].reason, "agy: 5h 25% < floor 30%");
    assert_eq!(out.pick.unwrap().model, "claude-sonnet-5-5-medium");
    // The list shows each entry's own floor.
    let shown = format_list(&c, &f, Some("work"), None).unwrap();
    assert!(shown.contains("(floor 30%"), "{shown}");
    assert!(shown.contains("(floor 15%"), "{shown}");
    // It survives the config round trip, and an entry without one writes no field.
    let json = serde_json::to_string(&c.roles[0]).unwrap();
    assert_eq!(json.matches("floor_percent").count(), 1, "{json}");
    let back: RoleList = serde_json::from_str(&json).unwrap();
    assert_eq!(back, c.roles[0]);
}

#[test]
fn a_stale_or_missing_reading_skips_the_route() {
    let mut skip = cfg();
    skip.claude_without_reading = crate::route::ClaudeWithoutReading::Skip;
    let f = healthy().with_quota(Route::ClaudePlan, 61, &[("5h", 0.9)]);
    // Default (pass): a stale reading that is fine qualifies with the note.
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert!(out.pick.is_some() && out.notes.iter().any(|n| n.contains("no percentage reading")), "{out:?}");
    let out = pick(&skip, &f, "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: no quota reading newer than 60 min");
    let f = healthy().with_quota(Route::ClaudePlan, 60, &[("5h", 0.9)]);
    assert_eq!(pick(&cfg(), &f, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    let mut c = skip.clone();
    c.quota_max_age_minutes = 10;
    let f = healthy().with_quota(Route::ClaudePlan, 11, &[("5h", 0.9)]);
    assert_eq!(pick(&c, &f, "lead", None).unwrap().skipped[0].reason, "claude-plan: no quota reading newer than 10 min");
    let mut f = healthy();
    f.quota.insert(Route::ClaudePlan, QuotaReading::Unavailable("no quota reading".into()));
    assert_eq!(pick(&cfg(), &f, "lead", None).unwrap().skipped[0].reason, "claude-plan: no quota reading");
}

#[test]
fn a_fresh_reading_whose_windows_have_all_reset_still_passes_with_a_note() {
    let mut f = healthy();
    f.quota.insert(Route::ClaudePlan, QuotaReading::Read { age_minutes: 3, windows: vec![] });
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.notes.iter().any(|n| n.contains("has reset")), "{:?}", out.notes);
}

#[test]
fn without_a_project_third_party_routes_are_refused() {
    let mut c = cfg();
    c.roles = vec![list("docs", vec![RoleEntry::new("m1", Route::OpenRouter, None), RoleEntry::new("m2", Route::GoogleApi, None)])];
    let f = Fake::ready(&[Route::OpenRouter, Route::GoogleApi]);
    let out = pick(&c, &f, "docs", None).unwrap();
    assert!(out.pick.is_none());
    assert_eq!(out.skipped.len(), 2);
    for s in &out.skipped {
        assert!(s.reason.contains("no project given: third-party routes refused (pass --project)"), "{}", s.reason);
    }
}

#[test]
fn an_empty_project_is_an_error() {
    let err = pick(&cfg(), &healthy(), "lead", Some("  ")).unwrap_err();
    assert!(err.contains("project must not be empty"), "{err}");
}

#[test]
fn private_projects_refuse_third_party_routes_google_api_included() {
    let mut c = cfg();
    c.roles = vec![list(
        "docs",
        vec![
            RoleEntry::new("m1", Route::OpenRouter, None),
            RoleEntry::new("m2", Route::Groq, None),
            RoleEntry::new("m3", Route::Mistral, None),
            RoleEntry::new("m4", Route::OpenCode, None),
            RoleEntry::new("m5", Route::GoogleApi, None),
            RoleEntry::new("m6", Route::Vercel, None),
            RoleEntry::new("m7", Route::Agy, None),
        ],
    )];
    let mut f = healthy();
    for r in [Route::OpenRouter, Route::Groq, Route::Mistral, Route::OpenCode, Route::GoogleApi, Route::Vercel] {
        f.providers.insert(r, ProviderStatus::Present { logged_in: Some(true) });
    }
    f.projects.insert("secret".into(), true);
    f.projects.insert("open".into(), false);
    let out = pick(&c, &f, "docs", Some("secret")).unwrap();
    assert_eq!(out.skipped.len(), 6);
    assert!(out.skipped.iter().all(|s| s.reason.contains("project secret is private")), "{:?}", out.skipped);
    assert_eq!(out.pick.unwrap().route, "agy");
    // A public project takes the first.
    let out = pick(&c, &f, "docs", Some("open")).unwrap();
    let p = out.pick.unwrap();
    assert_eq!(p.route, "openrouter");
    assert!(out.notes.iter().any(|n| n.contains("no quota source")));
}

#[test]
fn an_unknown_project_or_role_lists_the_valid_names() {
    let mut f = healthy();
    f.projects.insert("hearth".into(), false);
    let err = pick(&cfg(), &f, "lead", Some("nope")).unwrap_err();
    assert!(err.contains("project 'nope' is not on this machine's list") && err.contains("projects: hearth"), "{err}");
    let err = pick(&cfg(), &f, "wizard", None).unwrap_err();
    assert!(err.contains("no role named 'wizard'") && err.contains("implementer-hard"), "{err}");
}

#[test]
fn nothing_qualifying_gives_every_reason() {
    let f = Fake::ready(&[Route::Agy]).with_quota(Route::Agy, 1, &[("Gemini 5h", 0.05)]);
    let out = pick(&cfg(), &f, "deep", None).unwrap();
    assert!(out.pick.is_none());
    assert_eq!(out.skipped.len(), 3);
    assert_eq!(out.skipped[2].reason, "agy: Gemini 5h 5% < floor 15%");
    let json = out.to_json();
    assert!(json["pick"].is_null());
    assert_eq!(json["skipped"].as_array().unwrap().len(), 3);
}

#[test]
fn every_entry_before_the_pick_has_a_reason() {
    let f = Fake::ready(&[Route::Agy]).with_quota(Route::Agy, 1, &[("Claude 5h", 0.5)]);
    let out = pick(&cfg(), &f, "deep", None).unwrap();
    assert_eq!(out.pick.as_ref().unwrap().model, "Claude Opus");
    assert_eq!(out.skipped.len(), 2);
}

#[test]
fn local_is_skipped_until_it_has_a_probe() {
    let mut c = cfg();
    c.roles = vec![list("chores", vec![RoleEntry::new("llama", Route::Local, None)])];
    let out = pick(&c, &Fake::none(), "chores", None).unwrap();
    assert!(out.pick.is_none());
    assert_eq!(out.skipped[0].reason, "local: no probe yet");
}

#[test]
fn a_provider_and_its_route_name_each_other() {
    for route in Route::ALL.iter().copied().filter(|r| *r != Route::Local) {
        assert_eq!(Route::of(route.provider().unwrap()), route);
    }
    assert_eq!(Route::Local.provider(), None);
}

#[test]
fn an_unverified_model_is_picked_but_marked() {
    let mut f = healthy();
    f.unknown_models.push("Gemini Helium".into());
    let out = pick(&cfg(), &f, "docs", None).unwrap();
    let p = out.pick.unwrap();
    assert_eq!(p.model, "Gemini Helium");
    assert!(p.unverified);
    assert!(out.notes.iter().any(|n| n.contains("unverified")));
}

#[test]
fn an_unknown_route_name_skips_that_entry_and_lists_the_valid_ones() {
    let mut c = cfg();
    c.roles = vec![list("docs", vec![RoleEntry { model: "x".into(), route: "carrier-pigeon".into(), effort: None, floor_percent: None }, RoleEntry::new("y", Route::Agy, None)])];
    let out = pick(&c, &healthy(), "docs", None).unwrap();
    assert!(out.skipped[0].reason.starts_with("unknown route 'carrier-pigeon' (routes: claude-plan, agy, google-api"), "{}", out.skipped[0].reason);
    assert_eq!(out.pick.unwrap().model, "y");
}

#[test]
fn a_project_override_wins_for_its_role_only() {
    let mut c = cfg();
    c.projects.push(ProjectRoutes {
        project: "Hearth".into(),
        roles: vec![list("lead", vec![RoleEntry::new("gemini-4-neon-high", Route::Agy, None)])],
    });
    let mut f = healthy();
    f.projects.insert("hearth".into(), false);
    assert_eq!(pick(&c, &f, "lead", Some("hearth")).unwrap().pick.unwrap().route, "agy");
    assert_eq!(pick(&c, &f, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    // Roles the project does not override fall back to the global list.
    assert_eq!(pick(&c, &f, "deep", Some("hearth")).unwrap().pick.unwrap().model, "fable");
}

#[test]
fn old_configs_without_routes_load_with_the_seed_lists() {
    let c: crate::config::HearthConfig = serde_json::from_str(r#"{"poll_interval_secs": 7}"#).unwrap();
    assert_eq!(c.poll_interval_secs, 7);
    assert_eq!(c.routes, RouteConfig::default());
    assert_eq!(c.routes.roles.len(), 6);
    assert_eq!(c.routes.default_floor_percent, 15);
    assert_eq!(c.routes.quota_max_age_minutes, 60);
}

#[test]
fn partial_route_sections_load_too() {
    let c: crate::config::HearthConfig =
        serde_json::from_str(r#"{"routes": {"floors": {"agy": 30}, "roles": [{"role": "docs", "entries": [{"model": "m", "route": "local"}]}]}}"#).unwrap();
    assert_eq!(c.routes.floor_percent(Route::Agy), 30);
    assert_eq!(c.routes.floor_percent(Route::ClaudePlan), 15);
    assert_eq!(c.routes.roles.len(), 1);
    assert_eq!(c.routes.roles[0].entries[0].effort, None);
    c.routes.validate().unwrap();
}

#[test]
fn a_floor_for_an_unknown_route_is_invalid() {
    let c: crate::config::HearthConfig = serde_json::from_str(r#"{"routes": {"floors": {"claude": 30}}}"#).unwrap();
    let err = c.routes.validate().unwrap_err();
    assert!(err.contains("unknown route 'claude'") && err.contains("claude-plan"), "{err}");
}

#[test]
fn the_seed_lists_follow_the_brief() {
    let c = cfg();
    let names: Vec<_> = c.roles.iter().map(|r| r.role.as_str()).collect();
    assert_eq!(names, ["lead", "deep", "implementer-hard", "implementer-easy", "docs", "chores"]);
    let counts: Vec<_> = c.roles.iter().map(|r| r.entries.len()).collect();
    assert_eq!(counts, [2, 3, 3, 3, 2, 2]);
    assert_eq!(c.roles[5].entries[0].model, "haiku");
}

#[test]
fn antigravity_thinks_less_for_everyday_work_and_no_less_for_the_rest() {
    let c = cfg();
    for list in &c.roles {
        let everyday = ["implementer-easy", "docs", "chores"].contains(&list.role.as_str());
        let on_agy: Vec<_> = list.entries.iter().filter(|e| e.route == Route::Agy.name()).collect();
        assert!(!on_agy.is_empty(), "{}", list.role);
        for e in on_agy {
            assert_eq!(e.effort.as_deref(), everyday.then_some("medium"), "{}: {}", list.role, e.model);
        }
    }
    let docs = pick(&c, &healthy(), "docs", None).unwrap().pick.unwrap();
    assert_eq!((docs.route.as_str(), docs.effort.as_deref()), ("agy", Some("medium")), "it is asked for with the pick");
}

#[test]
fn a_saved_list_keeps_the_effort_it_has() {
    let saved = r#"{"routes": {"roles": [{"role": "docs", "entries": [{"model": "Gemini Helium", "route": "agy", "effort": null}]}]}}"#;
    let c: crate::config::HearthConfig = serde_json::from_str(saved).unwrap();
    assert_eq!(c.routes.entries_for("docs", None).unwrap(), [RoleEntry::new("Gemini Helium", Route::Agy, None)]);
}

#[test]
fn route_names_map_to_e0_providers() {
    assert_eq!(Route::ALL.len(), 9);
    for r in Route::ALL {
        assert_eq!(Route::parse(r.name()), Some(*r));
    }
    assert_eq!(Route::ClaudePlan.provider_name(), Some("claude"));
    assert_eq!(Route::Agy.provider_name(), Some("agy"));
    assert_eq!(Route::Local.provider_name(), None);
    let e0: Vec<_> = crate::model::Provider::ALL.iter().map(|p| p.cli_name()).collect();
    for r in Route::ALL {
        if let Some(n) = r.provider_name() {
            assert!(e0.contains(&n), "{n}");
        }
    }
}

#[test]
fn list_shows_quota_and_its_age_beside_each_route() {
    let f = healthy().with_quota(Route::ClaudePlan, 7, &[("5h", 0.8), ("weekly", 0.12)]);
    let text = format_list(&cfg(), &f, Some("lead"), None).unwrap();
    assert!(text.contains("1. opus @ claude-plan (high)  5h 80%, weekly 12% (floor 15%, read 7 min ago)"), "{text}");
    assert!(text.contains("2. Gemini Neon @ agy  Gemini 5h 90% (floor 15%, read 5 min ago)"), "{text}");
    let all = format_list(&cfg(), &Fake::none(), None, None).unwrap();
    assert!(all.contains("chores") && all.contains("no quota reading"), "{all}");
    assert!(format_list(&cfg(), &f, Some("nope"), None).is_err());
}

#[test]
fn json_shape_matches_the_brief() {
    let f = healthy().with_quota(Route::ClaudePlan, 5, &[("weekly", 0.12)]);
    let j = pick(&cfg(), &f, "lead", None).unwrap().to_json();
    assert_eq!(j["role"], "lead");
    assert_eq!(j["pick"]["model"], "Gemini Neon");
    assert_eq!(j["pick"]["route"], "agy");
    assert!(j["pick"]["effort"].is_null());
    assert_eq!(j["pick"]["unverified"], false);
    assert_eq!(j["skipped"][0]["model"], "opus");
    assert_eq!(j["skipped"][0]["route"], "claude-plan");
    assert_eq!(j["skipped"][0]["reason"], "claude-plan: weekly 12% < floor 15%");
}

#[test]
fn text_output_has_one_line_per_skipped_entry() {
    let f = healthy().with_quota(Route::ClaudePlan, 5, &[("weekly", 0.12)]);
    let t = pick(&cfg(), &f, "lead", None).unwrap().format_text();
    assert!(t.starts_with("lead: Gemini Neon on agy"), "{t}");
    assert_eq!(t.lines().filter(|l| l.contains("skipped")).count(), 1);
    assert!(t.contains("skipped opus: claude-plan: weekly 12% < floor 15%"));
}

// ---- a reported Claude plan reading and the uncertainty rule ----

use chrono::{Duration, Utc};

/// A reading `age` minutes old, the 5h window `five_used`% used resetting `five_in` minutes after now (negative:
/// already reset), the weekly `week_used`% used three days out. `source` None is the statusline.
fn plan(age: i64, five_used: f64, five_in: i64, week_used: f64, source: Option<&str>) -> PlanReading {
    let now = Utc::now();
    let five_at = now + Duration::minutes(five_in);
    PlanReading {
        captured: now - Duration::minutes(age),
        age_minutes: age,
        source: source.map(Into::into),
        five_hour: Some(PlanWindow { used_percent: five_used, resets_at: Some(five_at), reset_passed: five_at <= now }),
        weekly: Some(PlanWindow { used_percent: week_used, resets_at: Some(now + Duration::days(3)), reset_passed: false }),
    }
}

impl Fake {
    /// The reading as `LiveSources` gives it: the windows through `quota`, the facts through `claude_reading`.
    fn with_plan(mut self, p: PlanReading) -> Self {
        self.quota.insert(Route::ClaudePlan, QuotaReading::Read { age_minutes: p.age_minutes, windows: p.windows() });
        self.plan = Some(p);
        self
    }
}

fn reported(age: i64, five_used: f64, five_in: i64, week_used: f64) -> Fake {
    healthy().with_plan(plan(age, five_used, five_in, week_used, Some("hub")))
}

#[test]
fn a_fresh_report_under_the_threshold_keeps_claude_first() {
    let out = pick(&cfg(), &reported(30, 60.0, 90, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.as_ref().unwrap().route, "claude-plan");
    assert!(out.skipped.is_empty() && out.notes.is_empty(), "{out:?}");
    let reading = out.reading.unwrap();
    assert!(reading.starts_with("Claude plan (reported by hub, 30 min ago): 5h 60% used, resets "), "{reading}");
    assert!(reading.contains("; weekly 40% used, resets "), "{reading}");
    // Exactly at the threshold is not above it.
    assert_eq!(pick(&cfg(), &reported(30, 80.0, 90, 40.0), "lead", None).unwrap().pick.unwrap().route, "claude-plan");
}

#[test]
fn a_fresh_report_over_the_threshold_prefers_agy() {
    let p = plan(37, 84.0, 43, 40.0, Some("hub"));
    let at = super::clock(p.captured, Utc::now());
    let resets = super::clock(p.five_hour.as_ref().unwrap().resets_at.unwrap(), Utc::now());
    let out = pick(&cfg(), &healthy().with_plan(p), "lead", None).unwrap();
    assert_eq!(out.pick.as_ref().unwrap().route, "agy");
    assert_eq!(out.skipped[0].reason, format!("claude-plan: uncertain: 5h 84% used at {at}, resets {resets}"));
    let j = out.to_json();
    assert!(j["claude_plan_reading"].as_str().unwrap().contains("reported by hub"), "{j}");
    let t = out.format_text();
    assert!(t.starts_with("lead: Gemini Neon on agy"), "{t}");
    assert!(t.contains("  reading: Claude plan (reported by hub, 37 min ago)"), "{t}");
}

#[test]
fn an_uncertain_plan_is_still_picked_when_nothing_else_qualifies_with_a_note() {
    let mut f = reported(37, 84.0, 43, 40.0);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(out.skipped[0].reason, "agy: provider disabled in config");
    assert!(out.notes[0].starts_with("claude-plan: uncertain: 5h 84% used at "), "{:?}", out.notes);
    assert!(out.notes[0].ends_with("; picked anyway: nothing else in the role's list qualifies"), "{:?}", out.notes);
    // With two claude-plan entries and nothing else, the first one is the one allowed.
    let mut f = reported(37, 84.0, 43, 40.0);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&cfg(), &f, "deep", None).unwrap();
    assert_eq!(out.pick.unwrap().model, "fable");
    assert_eq!(out.skipped.iter().map(|k| k.model.as_str()).collect::<Vec<_>>(), ["opus", "Claude Opus"]);
}

#[test]
fn a_stale_report_is_uncertain_unless_the_5h_window_reset_since() {
    let out = pick(&cfg(), &reported(130, 20.0, 60, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "agy");
    let why = &out.skipped[0].reason;
    assert!(why.starts_with("claude-plan: uncertain: reading 130 min old (reported by hub at "), "{why}");
    assert!(why.ends_with("), over 120 min"), "{why}");
    // At 120 minutes it is not yet stale.
    assert_eq!(pick(&cfg(), &reported(120, 20.0, 60, 40.0), "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    // The threshold is the config's.
    let mut c = cfg();
    c.claude_uncertain_after_minutes = 30;
    assert_eq!(pick(&c, &reported(31, 20.0, 60, 40.0), "lead", None).unwrap().pick.unwrap().route, "agy");
}

#[test]
fn a_reset_passed_since_the_reading_counts_as_reset() {
    // 93% at the reading, but the 5h window has reset since: no longer uncertain, and it is not checked against
    // the floor either.
    let out = pick(&cfg(), &reported(50, 93.0, -5, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.reading.unwrap().contains("5h 93% used, reset since"));
    // Stale too, yet the 5h reset passed and the weekly is above the floor: claude stays first, with a note.
    let out = pick(&cfg(), &reported(200, 93.0, -5, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.notes.iter().any(|n| n.contains("reading 200 min old (reported by hub)") && n.contains("has reset since")), "{:?}", out.notes);
    // Stale with the weekly below the floor: the floor skips it outright, never a second-pass pick.
    let mut f = reported(200, 10.0, -5, 90.0);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert!(out.pick.is_none());
    assert_eq!(out.skipped[0].reason, "claude-plan: weekly 10% < floor 15% (reading 200 min old)");
}

#[test]
fn a_reported_window_below_the_floor_skips_like_a_statusline_one() {
    let out = pick(&cfg(), &reported(10, 97.0, 60, 40.0), "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: 5h 3% < floor 15%");
    assert_eq!(out.pick.unwrap().route, "agy");
}

#[test]
fn a_reported_reading_never_falls_to_the_claude_without_reading_switch() {
    // 90 minutes is past quota_max_age_minutes (60) but within the 120 a report is good for.
    let mut c = cfg();
    c.claude_without_reading = ClaudeWithoutReading::Skip;
    let out = pick(&c, &reported(90, 20.0, 60, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.notes.is_empty(), "{:?}", out.notes);
}

#[test]
fn the_rule_applies_to_a_statusline_reading_too() {
    let out = pick(&cfg(), &healthy().with_plan(plan(3, 85.0, 60, 10.0, None)), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "agy");
    assert!(out.skipped[0].reason.starts_with("claude-plan: uncertain: 5h 85% used at "));
    assert!(out.reading.unwrap().starts_with("Claude plan (from Claude Code, 3 min ago)"));
    // A stale statusline reading in skip mode is still skipped outright, as before.
    let mut c = cfg();
    c.claude_without_reading = ClaudeWithoutReading::Skip;
    let out = pick(&c, &healthy().with_plan(plan(130, 20.0, 60, 10.0, None)), "lead", None).unwrap();
    assert_eq!(out.skipped[0].reason, "claude-plan: no quota reading newer than 60 min");
}

#[test]
fn the_five_hour_threshold_is_the_configs_and_is_validated() {
    let mut c = cfg();
    c.claude_uncertain_five_hour_used_percent = 85;
    assert_eq!(pick(&c, &reported(10, 84.0, 60, 40.0), "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    c.claude_uncertain_five_hour_used_percent = 101;
    assert!(c.validate().unwrap_err().contains("claude_uncertain_five_hour_used_percent"));
    let old: crate::config::HearthConfig = serde_json::from_str(r#"{"routes": {"default_floor_percent": 10}}"#).unwrap();
    assert_eq!((old.routes.claude_uncertain_after_minutes, old.routes.claude_uncertain_five_hour_used_percent), (120, 80));
}

#[test]
fn list_shows_the_report_its_source_and_whether_it_is_uncertain() {
    let text = format_list(&cfg(), &reported(37, 84.0, 43, 40.0), Some("lead"), None).unwrap();
    assert!(text.contains("1. opus @ claude-plan (high)  5h 16%, weekly 60% (floor 15%, read 37 min ago, reported by hub) [uncertain: 5h 84% used at "), "{text}");
    let text = format_list(&cfg(), &reported(5, 20.0, 43, 40.0), Some("lead"), None).unwrap();
    assert!(text.contains("5h 80%, weekly 60% (floor 15%, read 5 min ago, reported by hub)\n"), "{text}");
}

#[test]
fn no_reading_keeps_todays_behaviour() {
    let mut f = healthy();
    f.quota.insert(Route::ClaudePlan, QuotaReading::PassNoted(CLAUDE_PASS_NOTE.into()));
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert_eq!(out.notes, [CLAUDE_PASS_NOTE]);
    assert!(out.reading.is_none());
}

// ---- review fixes ----

#[test]
fn a_reading_without_a_weekly_window_is_not_stuck_uncertain_once_its_5h_window_reset() {
    let mut p = plan(200, 50.0, -5, 0.0, Some("hub"));
    p.weekly = None;
    let out = pick(&cfg(), &healthy().with_plan(p), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan", "{:?}", out.skipped);
    // Without a weekly window and with the 5h window not reset, a stale reading is still uncertain.
    let mut p = plan(200, 50.0, 30, 0.0, Some("hub"));
    p.weekly = None;
    assert_eq!(pick(&cfg(), &healthy().with_plan(p), "lead", None).unwrap().pick.unwrap().route, "agy");
}

#[test]
fn skip_mode_counts_a_report_past_its_age_as_no_reading() {
    let mut c = cfg();
    c.claude_without_reading = ClaudeWithoutReading::Skip;
    let mut f = reported(130, 20.0, 60, 40.0);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&c, &f, "lead", None).unwrap();
    assert!(out.pick.is_none(), "never a second-pass pick in skip mode: {out:?}");
    assert_eq!(out.skipped[0].reason, "claude-plan: no quota reading newer than 120 min");
    // Even when its 5h window has reset since (which pass mode accepts).
    let mut f = reported(130, 20.0, -5, 40.0);
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    assert_eq!(pick(&c, &f, "lead", None).unwrap().skipped[0].reason, "claude-plan: no quota reading newer than 120 min");
    assert_eq!(pick(&cfg(), &f, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
}

#[test]
fn an_uncertain_plan_gives_way_only_to_a_route_whose_quota_was_checked() {
    let mut c = cfg();
    c.roles = vec![list(
        "easy",
        vec![RoleEntry::new("claude-sonnet-5-5", Route::ClaudePlan, None), RoleEntry::new("x", Route::OpenRouter, None)],
    )];
    let mut f = reported(30, 84.0, 60, 40.0);
    f.providers.insert(Route::OpenRouter, ProviderStatus::Present { logged_in: Some(true) });
    f.projects.insert("open".into(), false);
    let out = pick(&c, &f, "easy", Some("open")).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan", "an API key with no quota source does not beat it");
    assert!(out.skipped.is_empty(), "{:?}", out.skipped);
    assert!(
        out.notes[0].ends_with("; picked anyway: the other qualifying entries have no quota to check (x @ openrouter)"),
        "{:?}",
        out.notes
    );
    // With agy (a read quota above its floor) after the key route, agy wins.
    c.roles[0].entries.push(RoleEntry::new("gemini-4-neon-high", Route::Agy, None));
    let out = pick(&c, &f, "easy", Some("open")).unwrap();
    assert_eq!(out.pick.unwrap().route, "agy");
    assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
}

#[test]
fn an_entry_floor_set_on_purpose_raises_the_5h_threshold() {
    let mut c = cfg();
    c.roles = vec![list(
        "lead",
        vec![RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, None).with_floor(5), RoleEntry::new("gemini-4-neon-high", Route::Agy, None)],
    )];
    // Floor 5: the threshold is 95, so 90% used is fine and the plan is used down to its floor.
    let out = pick(&c, &reported(10, 90.0, 60, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    // 95% used is 5% left: at the floor, not above the threshold.
    assert_eq!(pick(&c, &reported(10, 95.0, 60, 40.0), "lead", None).unwrap().pick.unwrap().route, "claude-plan");
    // The threshold is the larger of the config's and 100 - the entry floor.
    c.roles[0].entries[0].floor_percent = Some(30);
    c.claude_uncertain_five_hour_used_percent = 60;
    let out = pick(&c, &reported(10, 65.0, 60, 40.0), "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan", "threshold max(60, 70) = 70");
    // The list uses the entry's threshold too.
    c.roles[0].entries[0].floor_percent = Some(5);
    let text = format_list(&c, &reported(10, 90.0, 60, 40.0), Some("lead"), None).unwrap();
    assert!(!text.contains("uncertain"), "{text}");
}

#[test]
fn a_stale_statusline_picked_in_the_second_pass_keeps_the_pass_note() {
    let mut f = healthy().with_plan(plan(130, 20.0, 60, 10.0, None));
    f.providers.insert(Route::Agy, ProviderStatus::Disabled);
    let out = pick(&cfg(), &f, "lead", None).unwrap();
    assert_eq!(out.pick.unwrap().route, "claude-plan");
    assert!(out.notes[0].contains("uncertain: reading 130 min old (from Claude Code at "), "{:?}", out.notes);
    assert!(out.notes.iter().any(|n| n == CLAUDE_PASS_NOTE), "{:?}", out.notes);
}
