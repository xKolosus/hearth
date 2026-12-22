//! The real sources: installed-binary and key-file existence (nothing is run, no secret is read), the Claude
//! statusline cache, the Claude plan reading a session reported, the cached agy usage and the config's project
//! list. Read-only.

use super::{
    pick, plan_uncertainty, ClaudeWithoutReading, PickOutcome, PlanReading, PlanWindow, ProviderStatus, QuotaReading,
    QuotaWindow, Route, RouteSources,
};
use crate::claude::{claude_limit_events_cached, LimitHit};
use crate::config::{resolve_binary, HearthConfig};
use crate::model::{Provider, QuotaBucket};
use crate::model_catalog::ModelOption;
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::Path;

struct AgyReading {
    age_minutes: i64,
    buckets: Vec<QuotaBucket>,
}

pub struct LiveSources {
    now: DateTime<Utc>,
    statuses: Vec<(Route, ProviderStatus)>,
    /// The newest Claude plan reading: the statusline's or a reported one.
    claude: Option<PlanReading>,
    /// Plan-limit hits from the transcripts that are still in force at `now`.
    hits: Vec<LimitHit>,
    /// `routes.quota_max_age_minutes`: a statusline reading older than this is stale.
    max_age_minutes: i64,
    /// `routes.claude_uncertain_after_minutes`: a reported reading older than this is stale.
    reported_max_age_minutes: i64,
    routes: super::RouteConfig,
    claude_without_reading: ClaudeWithoutReading,
    agy: Option<AgyReading>,
    projects: Vec<(String, bool)>,
    /// What Claude Code and agy last listed, and the families of the first.
    claude_models: Vec<ModelOption>,
    agy_models: Vec<ModelOption>,
    families: Vec<String>,
}

fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
        .or_else(|| {
            v.as_i64().and_then(|n| DateTime::from_timestamp(if n > 1_000_000_000_000 { n / 1000 } else { n }, 0))
        })
}

/// How old a reading is. A time more than `FUTURE_TOLERANCE_MIN` ahead of now (a bad `captured_at` or clock skew) is
/// no reading at all: clamping it to 0 would make it look fresh until that time came.
const FUTURE_TOLERANCE_MIN: i64 = 5;

fn age_minutes(now: DateTime<Utc>, then: DateTime<Utc>) -> Option<i64> {
    let age = (now - then).num_minutes();
    (age >= -FUTURE_TOLERANCE_MIN).then_some(age.max(0))
}

fn mtime(path: &Path) -> Option<DateTime<Utc>> {
    std::fs::metadata(path).ok()?.modified().ok().map(DateTime::<Utc>::from)
}

/// One Claude plan reading file. Age is its `captured_at` (else the file's mtime). A window whose `resets_at` has
/// passed counts as reset, and the reading stays a reading. A window with no `resets_at` is assumed reset once its
/// whole length has passed since the reading (5 hours, 7 days), so a reading without reset times does not count
/// forever. `reported`: the file a session wrote with `hearth quota report`, whose `source` names who.
fn read_claude_file(file: &Path, reported: bool, now: DateTime<Utc>) -> Option<PlanReading> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let captured = v.get("captured_at").and_then(parse_time).or_else(|| mtime(file))?;
    let window = |key: &str, length: chrono::Duration| {
        let obj = v.get(key)?;
        let used = obj.get("used_percentage").and_then(Value::as_f64).filter(|u| u.is_finite())?;
        let resets_at = obj.get("resets_at").and_then(parse_time);
        let reset_passed = resets_at.unwrap_or(captured + length) <= now;
        Some(PlanWindow { used_percent: used.clamp(0.0, 100.0), resets_at, reset_passed })
    };
    let (five_hour, weekly) = (window("five_hour", chrono::Duration::hours(5)), window("seven_day", chrono::Duration::days(7)));
    if five_hour.is_none() && weekly.is_none() {
        return None;
    }
    // Re-checked on read: the file may have been written by hand. A source that would not pass `--source` shows as
    // "unknown".
    let source = reported.then(|| match v.get("source").and_then(Value::as_str).map(str::trim) {
        Some(s) if crate::claude::source_is_displayable(s) => s.chars().take(crate::claude::MAX_SOURCE_CHARS).collect(),
        _ => "unknown".to_string(),
    });
    Some(PlanReading { captured, age_minutes: age_minutes(now, captured)?, source, five_hour, weekly })
}

/// The newest Claude plan reading: `<state>/claude-quota.json` (the statusline tee) or
/// `<state>/claude-plan-reading.json` (`hearth quota report claude-plan`). On a tie the reported one wins.
pub fn read_claude(state_dir: &Path, now: DateTime<Utc>) -> Option<PlanReading> {
    let statusline = read_claude_file(&state_dir.join(crate::claude::STATUSLINE_READING_FILE), false, now);
    let reported = read_claude_file(&state_dir.join(crate::claude::PLAN_READING_FILE), true, now);
    match (statusline, reported) {
        (Some(s), Some(r)) => Some(if s.captured > r.captured { s } else { r }),
        (s, r) => r.or(s),
    }
}

/// `<state>/quota-cache.json`, written by serve's refresher; its age is the file's mtime.
fn read_agy(paths: &HearthPaths, now: DateTime<Utc>) -> Option<AgyReading> {
    let file = paths.quota_cache_path();
    let at = mtime(&file)?;
    let buckets: Vec<QuotaBucket> = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
    let buckets = buckets
        .into_iter()
        .filter(|b| b.provider == Provider::Google && !crate::quota_policy::is_estimated_bucket(b))
        .collect::<Vec<_>>();
    let age_minutes = age_minutes(now, at)?;
    (!buckets.is_empty()).then(|| AgyReading { age_minutes, buckets })
}

/// "gemini-4-neon-high" and "Gemini Pro" are both the "gemini" family; agy's quota groups are per family.
fn family(model: &str) -> String {
    model.to_ascii_lowercase().split(['-', ' ', '_']).next().unwrap_or_default().to_string()
}

fn route_provider(route: Route) -> Option<Provider> {
    Some(match route {
        Route::ClaudePlan => Provider::Anthropic,
        Route::Agy => Provider::Google,
        Route::GoogleApi => Provider::GoogleApi,
        Route::Vercel => Provider::Vercel,
        Route::OpenRouter => Provider::OpenRouter,
        Route::Groq => Provider::Groq,
        Route::Mistral => Provider::Mistral,
        Route::OpenCode => Provider::OpenCode,
        Route::Local => return None,
        Route::Added(p) => Provider::Added(p),
    })
}

fn status_of(route: Route, config: &HearthConfig, paths: &HearthPaths, keys: &[crate::key_store::KeyFileStatus]) -> Option<ProviderStatus> {
    let provider = route_provider(route)?;
    let cfg = config.provider(provider);
    if !cfg.enabled {
        return Some(ProviderStatus::Disabled);
    }
    Some(if route.is_key_route() {
        match keys.iter().find(|k| k.provider == provider) {
            Some(k) if k.found || matches!(provider, Provider::Added(p) if p.is_local()) => ProviderStatus::Present { logged_in: Some(true) },
            _ => ProviderStatus::Missing,
        }
    } else {
        // Whether the program exists, without running it (no `--version` on a pick).
        let bin = match provider {
            Provider::OpenCode => resolve_binary(&cfg.binary_path).or_else(crate::opencode::resolve_opencode_binary),
            _ => resolve_binary(&cfg.binary_path),
        };
        if bin.is_none() {
            ProviderStatus::Missing
        } else {
            // Claude Code keeps its sign-in beside its projects folder; only the file's existence is looked at.
            let signed_in = route == Route::ClaudePlan
                && paths
                    .claude_projects_dir
                    .parent()
                    .is_some_and(|d| d.join(".credentials.json").is_file());
            ProviderStatus::Present { logged_in: signed_in.then_some(true) }
        }
    })
}

/// "18:00" in local time; with the weekday when it is more than a day away.
fn reset_text(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    super::clock(at, now)
}

/// Whether an id has the form of the Claude plan's exact ids, `claude-<family>-<major>-<minor>`. Checked by form and
/// not against a list, so a model that came out after the last list is known too.
fn is_claude_id(id: &str) -> bool {
    let mut parts = id.split('-');
    let number = |p: Option<&str>| p.is_some_and(|n| (1..=2).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()));
    parts.next() == Some("claude")
        && parts.next().is_some_and(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_lowercase()))
        && number(parts.next())
        && number(parts.next())
        && parts.next().is_none()
}

/// The families of Claude's models ("opus"), from the exact ids Claude Code last listed.
fn families_of(models: &[ModelOption]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in models.iter().map(|m| m.resolved.as_deref().unwrap_or(&m.id)) {
        let family = id.strip_prefix("claude-").and_then(|r| r.split('-').next()).unwrap_or_default();
        if family.len() > 1 && family.chars().all(|c| c.is_ascii_lowercase()) && !out.iter().any(|f| f == family) {
            out.push(family.to_string());
        }
    }
    out
}

fn family_in<'a>(s: &str, families: &'a [String]) -> Option<&'a str> {
    let s = s.to_ascii_lowercase();
    families.iter().map(String::as_str).find(|f| s.contains(f))
}

/// Whether a limit window bears on `model`. 5h and weekly are plan-wide. Any other window applies unless both it
/// and the model name a family and the families differ: an unknown window type, or a model with no recognisable
/// family (`best`, `default`), fails closed.
fn hit_applies(window: &str, model: &str, families: &[String]) -> bool {
    if window == "5h" || window == "weekly" {
        return true;
    }
    match (family_in(window, families), family_in(model, families)) {
        (Some(w), Some(m)) => w == m,
        _ => true,
    }
}

fn hit_text(h: &LimitHit, now: DateTime<Utc>) -> String {
    format!("{} limit hit, resets {}", h.window, reset_text(h.resets_at, now))
}

impl LiveSources {
    /// A hit is superseded when a fresh statusline reading, captured after the hit was seen, shows that window above
    /// 0: the window reset early or the plan was upgraded.
    fn superseded(&self, h: &LimitHit) -> bool {
        self.claude.as_ref().is_some_and(|c| {
            c.age_minutes <= self.claude_max_age(c)
                && c.captured > h.seen_at
                && c.windows().iter().any(|w| w.label == h.window && w.remaining > 0.0)
        })
    }

    /// How old a reading may be and still count as fresh: a reported one is meant to be up to
    /// `claude_uncertain_after_minutes` old.
    fn claude_max_age(&self, c: &PlanReading) -> i64 {
        if c.source.is_some() {
            self.reported_max_age_minutes.max(self.max_age_minutes)
        } else {
            self.max_age_minutes
        }
    }

    /// The hits in force that apply to `model`.
    fn hits_for(&self, model: &str) -> Vec<&LimitHit> {
        self.hits
            .iter()
            .filter(|h| h.resets_at > self.now && hit_applies(&h.window, model, &self.families) && !self.superseded(h))
            .collect()
    }

    /// What `route list` says about where the Claude plan's quota comes from.
    pub fn claude_source_summary(&self) -> String {
        let live: Vec<&LimitHit> = self.hits.iter().filter(|h| h.resets_at > self.now && !self.superseded(h)).collect();
        let hits = if live.is_empty() {
            "no plan-limit hit in force".to_string()
        } else {
            live.iter()
                .map(|h| {
                    let scope = match family_in(&h.window, &self.families) {
                        Some(f) if h.window != "5h" && h.window != "weekly" => format!(" ({f} models; every model if its family is unknown)"),
                        _ => String::new(),
                    };
                    format!("{}{scope}", hit_text(h, self.now))
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        let source = match (&self.claude, self.claude_without_reading) {
            (Some(c), _) if c.source.is_some() => {
                format!("reading {} ({} min ago) plus transcript hits", c.origin(), c.age_minutes)
            }
            (Some(c), _) if c.age_minutes <= self.max_age_minutes => {
                format!("Claude Code's reading ({} min ago) plus transcript hits", c.age_minutes)
            }
            (Some(c), _) => format!(
                "stale reading from Claude Code ({} min old: still skips below the floor) plus transcript hits; otherwise claude_without_reading",
                c.age_minutes
            ),
            (None, ClaudeWithoutReading::Pass) => {
                "transcript hits only (no reading; passes unless a hit is in force)".to_string()
            }
            (None, ClaudeWithoutReading::Skip) => {
                "transcript hits only (no reading; skipped, claude_without_reading is skip)".to_string()
            }
        };
        let reading = match &self.claude {
            Some(c) => {
                let verdict = match plan_uncertainty(&self.routes, c, None) {
                    Some(why) => format!("uncertain ({why}): route pick prefers the other routes"),
                    None => "not uncertain".to_string(),
                };
                format!("{}\nclaude-plan for route pick: {verdict}\n", c.headline())
            }
            None => String::new(),
        };
        format!("claude-plan quota source: {source}\n{reading}claude-plan limits: {hits}\n")
    }

    pub fn load(paths: &HearthPaths, config: &HearthConfig) -> Self {
        Self::load_at(paths, config, Utc::now())
    }

    /// `now` is a parameter so tests can age the readings.
    pub fn load_at(paths: &HearthPaths, config: &HearthConfig, now: DateTime<Utc>) -> Self {
        let keys = crate::key_store::key_statuses(config);
        let added = config.providers().into_iter().filter_map(|p| match p {
            Provider::Added(id) => Some(Route::Added(id)),
            _ => None,
        });
        let claude_models = crate::model_lists::saved_models(&paths.hearth_state_dir, Provider::Anthropic);
        Self {
            now,
            statuses: Route::ALL.iter().copied().chain(added).filter_map(|r| status_of(r, config, paths, &keys).map(|s| (r, s))).collect(),
            // A stale reading is kept: its windows below the floor still skip (see `evaluate`).
            claude: read_claude(&paths.hearth_state_dir, now),
            hits: claude_limit_events_cached(&paths.claude_projects_dir, Some(&paths.hearth_state_dir), now),
            max_age_minutes: i64::from(config.routes.quota_max_age_minutes),
            reported_max_age_minutes: i64::from(config.routes.claude_uncertain_after_minutes),
            routes: config.routes.clone(),
            claude_without_reading: config.routes.claude_without_reading,
            agy: read_agy(paths, now),
            families: families_of(&claude_models),
            claude_models,
            agy_models: crate::model_lists::saved_models(&paths.hearth_state_dir, Provider::Google),
            projects: config.machine.projects.iter().map(|p| (p.display_name(), p.private)).collect(),
        }
    }
}

impl RouteSources for LiveSources {
    fn provider(&self, route: Route) -> ProviderStatus {
        self.statuses.iter().find(|(r, _)| *r == route).map(|(_, s)| *s).unwrap_or(ProviderStatus::Missing)
    }

    fn quota(&self, route: Route, model: &str) -> QuotaReading {
        let none = || QuotaReading::Unavailable("no quota reading".to_string());
        match route {
            Route::ClaudePlan => {
                // A hit in force is a known 0% reading: the route is skipped, whatever the statusline says.
                let hits = self.hits_for(model);
                if !hits.is_empty() {
                    let text: Vec<String> = hits.iter().map(|h| hit_text(h, self.now)).collect();
                    return QuotaReading::Unavailable(text.join("; "));
                }
                match (&self.claude, self.claude_without_reading) {
                    (Some(c), _) => QuotaReading::Read { age_minutes: c.age_minutes, windows: c.windows() },
                    (None, ClaudeWithoutReading::Skip) => none(),
                    (None, ClaudeWithoutReading::Pass) => QuotaReading::PassNoted(super::CLAUDE_PASS_NOTE.to_string()),
                }
            }
            Route::Agy => {
                let Some(a) = &self.agy else { return none() };
                // The entry's own model group: Gemini's quota says nothing about Claude on agy.
                let fam = family(&self.model_id(route, model, None).unwrap_or_else(|| model.to_string()));
                let in_group: Vec<&QuotaBucket> =
                    a.buckets.iter().filter(|b| !fam.is_empty() && b.group.to_ascii_lowercase().contains(&fam)).collect();
                if in_group.is_empty() {
                    return QuotaReading::Unavailable(format!("no quota reading for {model}'s group"));
                }
                let windows = in_group
                    .iter()
                    .filter(|b| b.reset_time.is_none_or(|t| t > self.now))
                    .map(|b| QuotaWindow::new(&format!("{} {}", b.group, b.window), b.remaining_fraction.clamp(0.0, 1.0)))
                    .collect();
                QuotaReading::Read { age_minutes: a.age_minutes, windows }
            }
            _ => QuotaReading::NoSource,
        }
    }

    fn project_private(&self, project: &str) -> Option<bool> {
        let mut found = false;
        let mut private = false;
        for (n, p) in &self.projects {
            if n.eq_ignore_ascii_case(project) {
                found = true;
                private |= *p;
            }
        }
        found.then_some(private)
    }

    fn project_names(&self) -> Vec<String> {
        self.projects.iter().map(|(n, _)| n.clone()).collect()
    }

    fn claude_reading(&self) -> Option<PlanReading> {
        self.claude.clone()
    }

    fn model_id(&self, route: Route, model: &str, effort: Option<&str>) -> Option<String> {
        // Claude Code resolves its own aliases.
        (route == Route::Agy).then(|| crate::model_lists::newest_model(&self.agy_models, model, effort)).flatten()
    }

    fn model_known(&self, route: Route, model: &str) -> bool {
        let listed = |models: &[ModelOption]| models.iter().any(|m| m.id == model);
        match route {
            // Before Claude Code's first list there is nothing to check an alias against.
            Route::ClaudePlan => is_claude_id(model) || self.claude_models.is_empty() || listed(&self.claude_models),
            Route::Agy => listed(&self.agy_models),
            // No catalog for the other routes, so nothing to check against.
            _ => true,
        }
    }
}

/// The one function the CLI and the MCP tool share: strict config load, live sources, pick.
pub fn pick_live(paths: &HearthPaths, role: &str, project: Option<&str>) -> Result<PickOutcome, String> {
    let config = HearthConfig::load_strict(paths)?;
    let sources = LiveSources::load(paths, &config);
    pick(&config.routes, &sources, role, project)
}

/// Same sources, for `route list`.
pub fn list_live(paths: &HearthPaths, role: Option<&str>, project: Option<&str>) -> Result<String, String> {
    let config = HearthConfig::load_strict(paths)?;
    let sources = LiveSources::load(paths, &config);
    let mut out = super::format_list(&config.routes, &sources, role, project)?;
    if lists_agy(&config.routes, role, project) {
        out.push_str(crate::agy_box::AGY_BOX_NOTE);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&sources.claude_source_summary());
    Ok(out)
}

/// Whether the roles listed (one, or all) name an agy route.
fn lists_agy(routes: &super::RouteConfig, role: Option<&str>, project: Option<&str>) -> bool {
    let names = match role {
        Some(r) => vec![r.to_string()],
        None => routes.role_names(project),
    };
    names
        .iter()
        .filter_map(|n| routes.entries_for(n, project))
        .flatten()
        .any(|e| Route::parse(&e.route) == Some(Route::Agy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{MachineConfig, MachineProject};
    use crate::route::config::RoleEntry;
    use chrono::Duration;
    use tempfile::TempDir;

    struct Fix {
        tmp: TempDir,
        paths: HearthPaths,
        config: HearthConfig,
    }

    /// Everything under a temp dir: a dummy `claude` file as the binary, no other provider enabled.
    fn fix() -> Fix {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("state"),
            code_roots: vec![],
        };
        std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
        std::fs::create_dir_all(root.join("keys")).unwrap();
        let claude: Vec<ModelOption> = ["opus", "sonnet", "haiku", "fable"]
            .iter()
            .map(|a| ModelOption { resolved: Some(format!("claude-{a}-5-5")), ..ModelOption::new(a, a) })
            .collect();
        crate::model_lists::save_models(&paths.hearth_state_dir, Provider::Anthropic, &claude, Utc::now()).unwrap();
        let agy = [ModelOption::new("gemini-4-neon-high", "Gemini Neon (High)")];
        crate::model_lists::save_models(&paths.hearth_state_dir, Provider::Google, &agy, Utc::now()).unwrap();
        let bin = root.join("fake-claude");
        std::fs::write(&bin, b"").unwrap();
        let mut c = HearthConfig::default();
        for p in [&mut c.google, &mut c.opencode, &mut c.openrouter, &mut c.mistral, &mut c.groq, &mut c.google_api, &mut c.vercel] {
            p.enabled = false;
        }
        c.anthropic.binary_path = bin.to_string_lossy().to_string();
        c.keys_dir = Some(root.join("keys").to_string_lossy().to_string());
        Fix { tmp, paths, config: c }
    }

    fn write_claude(f: &Fix, captured: DateTime<Utc>, five_used: f64, week_used: f64, five_reset: DateTime<Utc>) {
        let v = serde_json::json!({
            "captured_at": captured.to_rfc3339(),
            "five_hour": {"used_percentage": five_used, "resets_at": five_reset.to_rfc3339()},
            "seven_day": {"used_percentage": week_used},
        });
        std::fs::write(f.paths.hearth_state_dir.join("claude-quota.json"), v.to_string()).unwrap();
    }

    fn windows(r: QuotaReading) -> (i64, Vec<(String, f64)>) {
        match r {
            QuotaReading::Read { age_minutes, windows } => (age_minutes, windows.into_iter().map(|w| (w.label, w.remaining)).collect()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn claude_reading_has_its_age_and_drops_reset_windows() {
        let f = fix();
        let now = Utc::now();
        write_claude(&f, now - Duration::minutes(12), 20.0, 40.0, now + Duration::hours(2));
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let (age, w) = windows(s.quota(Route::ClaudePlan, "x"));
        assert_eq!(age, 12);
        assert_eq!(w.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["5h", "weekly"]);
        assert!((w[0].1 - 0.8).abs() < 1e-9 && (w[1].1 - 0.6).abs() < 1e-9);

        // The 5h window reset since the reading: dropped, the reading itself stays.
        write_claude(&f, now - Duration::minutes(12), 99.0, 40.0, now - Duration::minutes(1));
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let (age, w) = windows(s.quota(Route::ClaudePlan, "x"));
        assert_eq!((age, w.len()), (12, 1));
        assert_eq!(w[0].0, "weekly");
    }

    #[test]
    fn a_missing_claude_file_is_no_reading_and_age_grows_with_time() {
        let mut f = fix();
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Skip;
        let now = Utc::now();
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert_eq!(s.quota(Route::ClaudePlan, "x"), QuotaReading::Unavailable("no quota reading".into()));
        write_claude(&f, now, 10.0, 10.0, now + Duration::hours(1));
        let later = LiveSources::load_at(&f.paths, &f.config, now + Duration::minutes(40));
        assert_eq!(windows(later.quota(Route::ClaudePlan, "x")).0, 40);
        // Past the max age the reading is still returned (with its age); `evaluate` decides what a stale one means.
        let stale = LiveSources::load_at(&f.paths, &f.config, now + Duration::minutes(90));
        assert_eq!(windows(stale.quota(Route::ClaudePlan, "x")).0, 90);
    }

    #[test]
    fn a_future_dated_reading_is_no_reading_not_fresh_forever() {
        let mut f = fix();
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Skip;
        let now = Utc::now();
        write_claude(&f, now + Duration::days(30), 10.0, 10.0, now + Duration::hours(1));
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert_eq!(s.quota(Route::ClaudePlan, "x"), QuotaReading::Unavailable("no quota reading".into()));
        // A little clock skew is tolerated and reads as age 0.
        write_claude(&f, now + Duration::minutes(2), 10.0, 10.0, now + Duration::hours(1));
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert_eq!(windows(s.quota(Route::ClaudePlan, "x")).0, 0);
    }

    fn bucket(group: &str, window: &str, rem: f64, reset: Option<DateTime<Utc>>) -> QuotaBucket {
        QuotaBucket {
            provider: Provider::Google,
            group: group.into(),
            id: format!("{group}-{window}"),
            name: format!("{group} {window}"),
            window: window.into(),
            remaining_fraction: rem,
            reset_time: reset,
            description: None,
        }
    }

    #[test]
    fn agy_quota_is_the_entrys_own_group_and_named_in_the_window() {
        let mut f = fix();
        f.config.google.enabled = true;
        let now = Utc::now();
        let buckets = vec![
            bucket("Gemini Models", "5h", 0.05, Some(now + Duration::hours(1))),
            bucket("Claude Models", "5h", 0.70, Some(now + Duration::hours(1))),
        ];
        crate::ledger::Ledger::new(f.paths.clone()).write_cached_quota(&buckets).unwrap();
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let (_, w) = windows(s.quota(Route::Agy, "claude-opus-5-5-high"));
        assert_eq!(w, vec![("Claude Models 5h".to_string(), 0.70)]);
        let (age, w) = windows(s.quota(Route::Agy, "Gemini Pro"));
        assert_eq!(w, vec![("Gemini Models 5h".to_string(), 0.05)]);
        assert!(age <= 1, "{age}");
        // No group for the model: no reading, not somebody else's quota.
        assert_eq!(s.quota(Route::Agy, "Helium"), QuotaReading::Unavailable("no quota reading for Helium's group".into()));
        // A bucket whose reset has passed is dropped, the reading stays.
        let s = LiveSources::load_at(&f.paths, &f.config, now + Duration::hours(2));
        let (age, w) = windows(s.quota(Route::Agy, "Gemini Pro"));
        assert!(w.is_empty() && age >= 119, "{age}");
    }

    #[test]
    fn agy_real_group_names_keep_a_spent_weekly_even_with_a_null_reset_5h() {
        // The shape agy reported on 20 Dec: "Claude and GPT models" weekly spent, its 5h at 1.0 with no reset time.
        let mut f = fix();
        f.config.google.enabled = true;
        let now = Utc::now();
        let buckets = vec![
            bucket("Gemini Models", "weekly", 0.087, Some(now + Duration::days(5))),
            bucket("Gemini Models", "5h", 0.79, Some(now + Duration::hours(1))),
            bucket("Claude and GPT models", "weekly", 0.0, Some(now + Duration::hours(8))),
            bucket("Claude and GPT models", "5h", 1.0, None),
        ];
        crate::ledger::Ledger::new(f.paths.clone()).write_cached_quota(&buckets).unwrap();
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let (_, w) = windows(s.quota(Route::Agy, "claude-opus-5-5-high"));
        assert_eq!(w.len(), 2);
        assert!(w.iter().any(|(label, rem)| label.contains("weekly") && *rem == 0.0), "{w:?}");
        let (_, w) = windows(s.quota(Route::Agy, "gemini-4-neon-high"));
        assert!(w.iter().all(|(label, _)| label.starts_with("Gemini Models")), "{w:?}");
    }

    #[test]
    fn a_missing_agy_cache_is_no_reading() {
        let mut f = fix();
        f.config.google.enabled = true;
        let s = LiveSources::load_at(&f.paths, &f.config, Utc::now());
        assert_eq!(s.quota(Route::Agy, "gemini-4-neon-high"), QuotaReading::Unavailable("no quota reading".into()));
    }

    #[test]
    fn privacy_comes_from_the_config_and_any_private_duplicate_wins() {
        let mut f = fix();
        f.config.machine = MachineConfig {
            projects: vec![
                MachineProject { path: "D:/code/a/app".into(), private: false, ..Default::default() },
                MachineProject { path: "D:/code/b/app".into(), private: true, ..Default::default() },
                MachineProject { path: "D:/code/open".into(), private: false, ..Default::default() },
            ],
            ..Default::default()
        };
        let s = LiveSources::load_at(&f.paths, &f.config, Utc::now());
        assert_eq!(s.project_private("app"), Some(true));
        assert_eq!(s.project_private("OPEN"), Some(false));
        assert_eq!(s.project_private("nope"), None);
        assert_eq!(s.project_names(), ["app", "app", "open"]);
    }

    #[test]
    fn provider_status_never_runs_anything_and_tells_the_causes_apart() {
        let f = fix();
        let s = LiveSources::load_at(&f.paths, &f.config, Utc::now());
        assert_eq!(s.provider(Route::ClaudePlan), ProviderStatus::Present { logged_in: None });
        assert_eq!(s.provider(Route::Agy), ProviderStatus::Disabled);
        assert_eq!(s.provider(Route::OpenRouter), ProviderStatus::Disabled);
        // The sign-in file beside the projects folder is what makes claude "logged in".
        let dir = f.paths.claude_projects_dir.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(".credentials.json"), b"{}").unwrap();
        let s = LiveSources::load_at(&f.paths, &f.config, Utc::now());
        assert_eq!(s.provider(Route::ClaudePlan), ProviderStatus::Present { logged_in: Some(true) });
        // Enabled, but no key file: the key is missing.
        let mut c = f.config.clone();
        c.groq.enabled = true;
        c.anthropic.binary_path = f.tmp.path().join("absent").to_string_lossy().to_string();
        let s = LiveSources::load_at(&f.paths, &c, Utc::now());
        assert_eq!(s.provider(Route::Groq), ProviderStatus::Missing);
        assert_eq!(s.provider(Route::ClaudePlan), ProviderStatus::Missing);
    }

    #[test]
    fn model_ids_are_checked_exactly() {
        let f = fix();
        let s = LiveSources::load_at(&f.paths, &f.config, Utc::now());
        assert!(s.model_known(Route::ClaudePlan, "claude-fable-5-2"));
        assert!(s.model_known(Route::ClaudePlan, "opus"));
        assert!(s.model_known(Route::ClaudePlan, "claude-opus-5-6"));
        assert!(s.model_known(Route::ClaudePlan, "claude-sonnet-7-0"), "a later release needs no change");
        for wrong in ["claude-made-up-9", "claude-opus", "claude-opus-5", "claude-opus-5-5-high", "claude-opus-x-5", "opus-5-5"] {
            assert!(!s.model_known(Route::ClaudePlan, wrong), "{wrong}");
        }
        assert!(s.model_known(Route::Agy, "gemini-4-neon-high"));
        assert_eq!(s.model_id(Route::Agy, "Gemini Neon", None).as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(s.model_id(Route::ClaudePlan, "opus", None), None, "Claude Code resolves its own aliases");
        assert!(!s.model_known(Route::Agy, "Gemini Pro"));
        assert!(!s.model_known(Route::Agy, "Helium"));
    }

    #[test]
    fn end_to_end_pick_through_injected_files() {
        let mut f = fix();
        let now = Utc::now();
        write_claude(&f, now - Duration::minutes(5), 95.0, 30.0, now + Duration::hours(1));
        f.config.routes.roles = vec![crate::route::RoleList {
            role: "lead".into(),
            entries: vec![RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, None)],
        }];
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let out = pick(&f.config.routes, &s, "lead", None).unwrap();
        assert_eq!(out.skipped[0].reason, "claude-plan: 5h 5% < floor 15%");
        write_claude(&f, now - Duration::minutes(5), 50.0, 30.0, now + Duration::hours(1));
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert_eq!(pick(&f.config.routes, &s, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
        // A stale reading with every live window above the floor: skip mode skips, pass mode passes with the note.
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Skip;
        let s = LiveSources::load_at(&f.paths, &f.config, now + Duration::hours(2));
        assert_eq!(
            pick(&f.config.routes, &s, "lead", None).unwrap().skipped[0].reason,
            "claude-plan: no quota reading newer than 60 min"
        );
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Pass;
        let s = LiveSources::load_at(&f.paths, &f.config, now + Duration::hours(2));
        assert!(pick(&f.config.routes, &s, "lead", None).unwrap().pick.is_some());
    }

    #[test]
    fn a_stale_reading_below_the_floor_still_skips() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        // Weekly 95% used, 65 minutes ago, its window not reset: still 5% left, below the 15% floor.
        write_claude(&f, now - Duration::minutes(65), 10.0, 95.0, now + Duration::hours(1));
        for mode in [ClaudeWithoutReading::Pass, ClaudeWithoutReading::Skip] {
            f.config.routes.claude_without_reading = mode;
            assert_eq!(reason_of(&f, now).unwrap_err(), "claude-plan: weekly 5% < floor 15% (reading 65 min old)");
        }
        // A stale reading that is fine falls to the switch.
        write_claude(&f, now - Duration::minutes(65), 10.0, 20.0, now + Duration::hours(1));
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Pass;
        assert!(reason_of(&f, now).unwrap().contains("no percentage reading"));
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Skip;
        assert_eq!(reason_of(&f, now).unwrap_err(), "claude-plan: no quota reading newer than 60 min");
    }

    #[test]
    fn a_broken_config_is_an_error_not_the_defaults() {
        let f = fix();
        std::fs::write(HearthConfig::config_path(&f.paths), "{ not json").unwrap();
        let err = pick_live(&f.paths, "lead", None).unwrap_err();
        assert!(err.contains("does not parse"), "{err}");
        assert!(list_live(&f.paths, None, None).is_err());
        std::fs::write(HearthConfig::config_path(&f.paths), r#"{"routes":{"floors":{"claude":10}}}"#).unwrap();
        assert!(pick_live(&f.paths, "lead", None).unwrap_err().contains("unknown route 'claude'"));
        std::fs::remove_file(HearthConfig::config_path(&f.paths)).unwrap();
        assert!(HearthConfig::load_strict(&f.paths).is_ok());
    }

    #[test]
    fn the_list_says_how_agy_runs_are_boxed_only_under_roles_that_route_to_agy() {
        let mut f = fix();
        f.config.routes.roles = vec![
            crate::route::RoleList { role: "lead".into(), entries: vec![RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, None)] },
            crate::route::RoleList { role: "chores".into(), entries: vec![RoleEntry::new("Helium", Route::Agy, None)] },
        ];
        f.config.save(&f.paths).unwrap();
        let note = crate::agy_box::AGY_BOX_NOTE;
        assert!(!list_live(&f.paths, Some("lead"), None).unwrap().contains(note));
        let chores = list_live(&f.paths, Some("chores"), None).unwrap();
        assert!(chores.contains("Helium @ agy") && chores.contains(note), "{chores}");
        assert_eq!(list_live(&f.paths, None, None).unwrap().matches(note).count(), 1, "one line");
    }

    fn write_transcript(f: &Fix, rel: &str, lines: &[String]) -> std::path::PathBuf {
        let p = f.paths.claude_projects_dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        p
    }

    fn hit_line(kind: &str, resets: i64) -> String {
        hit_line_at(kind, resets, Utc::now())
    }

    fn hit_line_at(kind: &str, resets: i64, seen: DateTime<Utc>) -> String {
        let ts = seen.to_rfc3339();
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","message":{{"x":1}},"rate_limit_info":{{"status":"rejected","resetsAt":{resets},"rateLimitType":"{kind}","overageStatus":"rejected","isUsingOverage":false}}}}"#
        )
    }

    fn lead(f: &mut Fix) {
        f.config.routes.roles = vec![crate::route::RoleList {
            role: "lead".into(),
            entries: vec![RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, None)],
        }];
    }

    fn reason_of(f: &Fix, now: DateTime<Utc>) -> Result<String, String> {
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let out = pick(&f.config.routes, &s, "lead", None).unwrap();
        match out.pick {
            Some(_) => Ok(out.notes.join(" | ")),
            None => Err(out.skipped[0].reason.clone()),
        }
    }

    #[test]
    fn a_hit_in_force_blocks_the_route_and_an_expired_one_is_ignored() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        write_transcript(&f, "proj/s1.jsonl", &[hit_line("five_hour", (now + Duration::hours(2)).timestamp())]);
        let why = reason_of(&f, now).unwrap_err();
        assert!(why.starts_with("claude-plan: 5h limit hit, resets "), "{why}");
        // Past its reset the hit is ignored, and the route passes again.
        let later = reason_of(&f, now + Duration::hours(3));
        assert!(later.is_ok(), "{later:?}");
        // An expired hit written alone is ignored too.
        write_transcript(&f, "proj/s1.jsonl", &[hit_line("seven_day", (now - Duration::hours(1)).timestamp())]);
        assert!(reason_of(&f, now).is_ok());
    }

    #[test]
    fn the_latest_hit_per_window_wins_across_files_and_subfolders() {
        let f = fix();
        let now = Utc::now();
        write_transcript(&f, "p/a.jsonl", &[hit_line("five_hour", (now + Duration::hours(1)).timestamp())]);
        write_transcript(&f, "p/sub/b.jsonl", &[hit_line("five_hour", (now + Duration::hours(4)).timestamp())]);
        write_transcript(&f, "q/c.jsonl", &[hit_line("seven_day", (now + Duration::days(2)).timestamp())]);
        // Four folder levels down is out of reach.
        write_transcript(&f, "p/a/b/c/d.jsonl", &[hit_line("five_hour", (now + Duration::hours(9)).timestamp())]);
        let hits = crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now);
        assert_eq!(hits.len(), 2, "{hits:?}");
        let five = hits.iter().find(|h| h.window == "5h").unwrap();
        assert_eq!(five.resets_at.timestamp(), (now + Duration::hours(4)).timestamp());
        assert!(hits.iter().any(|h| h.window == "weekly"));
    }

    #[test]
    fn garbage_truncated_lines_and_big_files_are_handled() {
        let f = fix();
        let now = Utc::now();
        let good = hit_line("five_hour", (now + Duration::hours(2)).timestamp());
        let cut = &good[..good.len() - 30];
        let lines = vec![
            "not json \"rate_limit_info\" at all".to_string(),
            cut.to_string(),
            r#"{"rate_limit_info":"oops"}"#.to_string(),
            r#"{"rate_limit_info":{"status":"allowed_warning","resetsAt":9999999999,"rateLimitType":"five_hour"}}"#.to_string(),
            r#"{"rate_limit_info":{"status":"rejected","resetsAt":"soon","rateLimitType":"five_hour"}}"#.to_string(),
            "\u{fffd}\u{0}".to_string(),
        ];
        write_transcript(&f, "g/garbage.jsonl", &lines);
        assert!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).is_empty());
        // The hit sits at the end of a file over 512 KB: found. One pushed out of the tail window: not read.
        let filler = format!("{{\"pad\":\"{}\"}}", "x".repeat(1000));
        let mut big: Vec<String> = (0..700).map(|_| filler.clone()).collect();
        big.push(good.clone());
        write_transcript(&f, "g/big.jsonl", &big);
        let hits = crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now);
        assert_eq!(hits.len(), 1, "{hits:?}");
        let mut old_first = vec![hit_line("seven_day", (now + Duration::days(1)).timestamp())];
        old_first.extend((0..700).map(|_| filler.clone()));
        write_transcript(&f, "g/big.jsonl", &old_first);
        assert!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).is_empty());
    }

    #[test]
    fn a_file_untouched_for_more_than_8_days_is_not_looked_at() {
        let f = fix();
        let now = Utc::now();
        let p = write_transcript(&f, "o/old.jsonl", &[hit_line("five_hour", (now + Duration::hours(2)).timestamp())]);
        assert_eq!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).len(), 1);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 86_400);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        assert!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).is_empty());
    }

    #[test]
    fn pass_and_skip_with_no_reading_and_no_hit() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        let note = reason_of(&f, now).unwrap();
        assert!(note.contains(
            "claude-plan: no percentage reading (desktop sessions don't run the statusline); no limit hit in force"
        ));
        f.config.routes.claude_without_reading = ClaudeWithoutReading::Skip;
        assert_eq!(reason_of(&f, now).unwrap_err(), "claude-plan: no quota reading");
    }

    #[test]
    fn a_statusline_reading_plus_a_hit_skips_for_that_window() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        write_claude(&f, now - Duration::minutes(3), 10.0, 20.0, now + Duration::hours(1));
        assert!(reason_of(&f, now).is_ok());
        write_transcript(&f, "p/a.jsonl", &[hit_line("seven_day", (now + Duration::days(1)).timestamp())]);
        let why = reason_of(&f, now).unwrap_err();
        assert!(why.starts_with("claude-plan: weekly limit hit, resets "), "{why}");
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let summary = s.claude_source_summary();
        assert!(summary.contains("Claude Code's reading (3 min ago)") && summary.contains("weekly limit hit"), "{summary}");
    }

    #[test]
    fn subagent_transcripts_are_scanned() {
        let f = fix();
        let now = Utc::now();
        write_transcript(
            &f,
            "proj/0b1c2d3e-uuid/subagents/agent-a1.jsonl",
            &[hit_line("seven_day", (now + Duration::days(2)).timestamp())],
        );
        let hits = crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].window, "weekly");
    }

    #[test]
    fn only_the_known_places_count_and_far_future_resets_and_odd_names_are_handled() {
        let f = fix();
        let now = Utc::now();
        let soon = (now + Duration::hours(2)).timestamp();
        let nested = format!(
            r#"{{"a":{{"b":{{"rate_limit_info":{{"status":"rejected","resetsAt":{soon},"rateLimitType":"five_hour"}}}}}}}}"#
        );
        let api = format!(
            r#"{{"apiErrorParams":{{"rate_limit_info":{{"status":"rejected","resetsAt":{soon},"rateLimitType":"seven_day"}}}}}}"#
        );
        let far = (now + Duration::days(30)).timestamp();
        let far_line = format!(r#"{{"rate_limit_info":{{"status":"rejected","resetsAt":{far},"rateLimitType":"seven_day_opus"}}}}"#);
        let odd = format!(
            r#"{{"rate_limit_info":{{"status":"rejected","resetsAt":{soon},"rateLimitType":"weird\u0007{}"}}}}"#,
            "y".repeat(80)
        );
        write_transcript(&f, "x/a.jsonl", &[nested, api, far_line, odd]);
        let hits = crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now);
        let names: Vec<&str> = hits.iter().map(|h| h.window.as_str()).collect();
        assert!(names.contains(&"weekly") && !names.contains(&"5h") && !names.contains(&"seven_day_opus"), "{names:?}");
        let weird = hits.iter().find(|h| h.window.starts_with("weird")).unwrap();
        assert_eq!(weird.window.chars().count(), 32);
        assert!(weird.window.chars().all(|c| !c.is_control()));
    }

    #[test]
    fn unknown_window_types_and_unknown_model_families_fail_closed() {
        let mut f = fix();
        let now = Utc::now();
        let soon = (now + Duration::hours(2)).timestamp();
        write_transcript(&f, "x/a.jsonl", &[hit_line("seven_day_opus", soon), hit_line("mystery_limit", soon)]);
        f.config.routes.roles = vec![crate::route::RoleList {
            role: "r".into(),
            entries: vec![
                RoleEntry::new("claude-sonnet-5-5", Route::ClaudePlan, None),
                RoleEntry::new("best", Route::ClaudePlan, None),
            ],
        }];
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        // The unknown window type applies to everything, so both entries are skipped.
        let out = pick(&f.config.routes, &s, "r", None).unwrap();
        assert!(out.pick.is_none() && out.skipped.iter().all(|k| k.reason.contains("mystery_limit limit hit")), "{out:?}");
        // With only the per-model hit: opus is blocked, sonnet is not, an alias with no family is.
        write_transcript(&f, "x/a.jsonl", &[hit_line("seven_day_opus", soon)]);
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert!(matches!(s.quota(Route::ClaudePlan, "claude-opus-5-5"), QuotaReading::Unavailable(_)));
        assert!(matches!(s.quota(Route::ClaudePlan, "claude-sonnet-5-5"), QuotaReading::PassNoted(_)));
        assert!(matches!(s.quota(Route::ClaudePlan, "best"), QuotaReading::Unavailable(_)));
        let summary = s.claude_source_summary();
        assert!(summary.contains("seven_day_opus limit hit") && summary.contains("opus models"), "{summary}");
    }

    #[test]
    fn a_newer_fresh_reading_showing_the_window_above_zero_beats_an_older_hit() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        let resets = (now + Duration::hours(3)).timestamp();
        write_claude(&f, now - Duration::minutes(2), 10.0, 20.0, now + Duration::hours(1));
        // Hit seen before the reading: the reading wins.
        write_transcript(&f, "p/a.jsonl", &[hit_line_at("five_hour", resets, now - Duration::minutes(30))]);
        assert!(reason_of(&f, now).is_ok());
        // Hit seen after the reading: the hit stands.
        write_transcript(&f, "p/a.jsonl", &[hit_line_at("five_hour", resets, now - Duration::minutes(1))]);
        assert!(reason_of(&f, now).unwrap_err().contains("5h limit hit"));
    }

    #[test]
    fn a_line_starting_exactly_at_the_tail_boundary_is_kept_and_a_single_huge_line_is_skipped() {
        let f = fix();
        let now = Utc::now();
        let hit = hit_line("five_hour", (now + Duration::hours(2)).timestamp());
        let tail = 512 * 1024;
        let rest = tail - (hit.len() + 1);
        let mut body = String::from("{\"head\":1}\n");
        body.push_str(&hit);
        body.push('\n');
        body.push_str(&"z".repeat(rest));
        let p = f.paths.claude_projects_dir.join("t/a.jsonl");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &body).unwrap();
        assert_eq!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).len(), 1);
        // One line over 512 KB with no newline: nothing to read, no panic.
        std::fs::write(&p, format!("{hit}{}", "z".repeat(600 * 1024))).unwrap();
        assert!(crate::claude::claude_limit_events(&f.paths.claude_projects_dir, now).is_empty());
    }

    #[test]
    fn the_cache_follows_growth_and_a_corrupt_cache_is_a_full_scan() {
        let f = fix();
        let now = Utc::now();
        let state = f.paths.hearth_state_dir.clone();
        let scan = || crate::claude::claude_limit_events_cached(&f.paths.claude_projects_dir, Some(&state), now);
        let p = write_transcript(&f, "c/a.jsonl", &[hit_line("seven_day", (now + Duration::days(1)).timestamp())]);
        assert_eq!(scan().len(), 1);
        let cache = std::fs::read_to_string(state.join("claude-limit-hits.json")).unwrap();
        assert!(cache.contains("weekly"), "{cache}");
        // The file grows: the new hit is picked up on top of the cached one.
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str(&hit_line("five_hour", (now + Duration::hours(2)).timestamp()));
        text.push('\n');
        std::fs::write(&p, text).unwrap();
        let names: Vec<String> = scan().into_iter().map(|h| h.window).collect();
        assert_eq!(names, ["5h", "weekly"]);
        // A corrupt cache is a full scan; a deleted file drops out.
        std::fs::write(state.join("claude-limit-hits.json"), "{ not json").unwrap();
        assert_eq!(scan().len(), 2);
        std::fs::remove_file(&p).unwrap();
        assert!(scan().is_empty());
    }

    #[test]
    fn an_old_config_without_the_switch_loads_as_pass_and_bad_values_are_rejected() {
        let f = fix();
        let cfg = HearthConfig::config_path(&f.paths);
        std::fs::write(&cfg, r#"{"routes":{"default_floor_percent":10}}"#).unwrap();
        let c = HearthConfig::load_strict(&f.paths).unwrap();
        assert_eq!(c.routes.claude_without_reading, ClaudeWithoutReading::Pass);
        for (v, ok) in [("pass", true), ("skip", true), ("maybe", false), ("Pass", false)] {
            std::fs::write(&cfg, format!(r#"{{"routes":{{"claude_without_reading":"{v}"}}}}"#)).unwrap();
            assert_eq!(HearthConfig::load_strict(&f.paths).is_ok(), ok, "{v}");
        }
        let default_json = serde_json::to_string(&HearthConfig::default()).unwrap();
        assert!(default_json.contains(r#""claude_without_reading":"pass""#));
    }

    fn report(f: &Fix, at: DateTime<Utc>, five_used: f64, five_reset: DateTime<Utc>, week_used: f64) {
        let r = crate::claude::PlanReport::new(five_used, week_used, five_reset, at + Duration::days(3), "hub", at).unwrap();
        crate::claude::write_plan_reading(&f.paths.hearth_state_dir, &r, at).unwrap();
    }

    fn lead_with_agy(f: &mut Fix) {
        f.config.routes.roles = vec![crate::route::RoleList {
            role: "lead".into(),
            entries: vec![
                RoleEntry::new("claude-opus-5-5", Route::ClaudePlan, None),
                RoleEntry::new("gemini-4-neon-high", Route::Agy, None),
            ],
        }];
        f.config.google.enabled = true;
        // agy needs a binary and a reading of its own.
        let bin = f.tmp.path().join("fake-agy");
        std::fs::write(&bin, b"").unwrap();
        f.config.google.binary_path = bin.to_string_lossy().to_string();
        let b = vec![bucket("Gemini Models", "5h", 0.9, Some(Utc::now() + Duration::hours(3)))];
        crate::ledger::Ledger::new(f.paths.clone()).write_cached_quota(&b).unwrap();
    }

    #[test]
    fn a_reported_reading_drives_the_pick_end_to_end() {
        let mut f = fix();
        lead_with_agy(&mut f);
        let now = Utc::now();
        // Fresh and under 80%: claude first, with the reading shown.
        report(&f, now - Duration::minutes(20), 50.0, now + Duration::hours(2), 40.0);
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let out = pick(&f.config.routes, &s, "lead", None).unwrap();
        assert_eq!(out.pick.as_ref().unwrap().route, "claude-plan");
        assert!(out.reading.as_deref().unwrap().starts_with("Claude plan (reported by hub, 20 min ago): 5h 50% used"), "{out:?}");
        // Over 80%: agy.
        report(&f, now - Duration::minutes(20), 84.0, now + Duration::hours(2), 40.0);
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let out = pick(&f.config.routes, &s, "lead", None).unwrap();
        assert_eq!(out.pick.as_ref().unwrap().route, "agy", "{out:?}");
        assert!(out.skipped[0].reason.starts_with("claude-plan: uncertain: 5h 84% used at "), "{out:?}");
        // Past its reset, the same reading is fine again.
        let later = now + Duration::hours(2) + Duration::minutes(1);
        let s = LiveSources::load_at(&f.paths, &f.config, later);
        assert_eq!(pick(&f.config.routes, &s, "lead", None).unwrap().pick.unwrap().route, "claude-plan");
        // Stale, with the 5h window not reset: uncertain.
        report(&f, now - Duration::minutes(150), 20.0, now + Duration::hours(2), 40.0);
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let out = pick(&f.config.routes, &s, "lead", None).unwrap();
        assert_eq!(out.pick.as_ref().unwrap().route, "agy");
        assert!(out.skipped[0].reason.contains("reading 150 min old (reported by hub at "), "{out:?}");
    }

    #[test]
    fn a_limit_hit_wins_over_a_good_report_made_before_it() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        report(&f, now - Duration::minutes(30), 20.0, now + Duration::hours(2), 30.0);
        assert!(reason_of(&f, now).is_ok());
        // The hit came after the report: it stands, whatever the report says.
        write_transcript(&f, "p/a.jsonl", &[hit_line_at("five_hour", (now + Duration::hours(2)).timestamp(), now - Duration::minutes(5))]);
        let why = reason_of(&f, now).unwrap_err();
        assert!(why.starts_with("claude-plan: 5h limit hit, resets "), "{why}");
        // A report made after the hit, with room in the window, supersedes it, even 90 minutes on.
        report(&f, now - Duration::minutes(1), 20.0, now + Duration::hours(2), 30.0);
        assert!(reason_of(&f, now).is_ok());
        assert!(reason_of(&f, now + Duration::minutes(90)).is_ok());
    }

    #[test]
    fn the_newer_of_the_statusline_and_the_report_is_the_reading() {
        let f = fix();
        let now = Utc::now();
        write_claude(&f, now - Duration::minutes(5), 10.0, 10.0, now + Duration::hours(1));
        report(&f, now - Duration::minutes(50), 70.0, now + Duration::hours(2), 20.0);
        let r = read_claude(&f.paths.hearth_state_dir, now).unwrap();
        assert_eq!((r.source, r.age_minutes), (None, 5));
        report(&f, now - Duration::minutes(2), 70.0, now + Duration::hours(2), 20.0);
        let r = read_claude(&f.paths.hearth_state_dir, now).unwrap();
        assert_eq!((r.source.as_deref(), r.age_minutes), (Some("hub"), 2));
        // The summary that route list, `hearth quota` and hearth_quota end with names it.
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let summary = s.claude_source_summary();
        assert!(summary.contains("claude-plan quota source: reading reported by hub (2 min ago) plus transcript hits"), "{summary}");
        assert!(summary.contains("Claude plan (reported by hub, 2 min ago): 5h 70% used, resets "), "{summary}");
        assert!(summary.contains("claude-plan for route pick: not uncertain"), "{summary}");
        // A broken report file is no reading; the statusline's still counts.
        std::fs::write(f.paths.hearth_state_dir.join(crate::claude::PLAN_READING_FILE), "{ nope").unwrap();
        assert_eq!(read_claude(&f.paths.hearth_state_dir, now).unwrap().source, None);
    }

    #[test]
    fn route_list_shows_the_report_with_its_age_and_source() {
        let mut f = fix();
        lead(&mut f);
        let now = Utc::now();
        report(&f, now - Duration::minutes(4), 84.0, now + Duration::hours(2), 30.0);
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        let text = crate::route::format_list(&f.config.routes, &s, Some("lead"), None).unwrap() + &s.claude_source_summary();
        assert!(text.contains("claude-opus-5-5 @ claude-plan  5h 16%, weekly 70% (floor 15%, read 4 min ago, reported by hub) [uncertain: 5h 84% used at "), "{text}");
        assert!(text.contains("claude-plan for route pick: uncertain (5h 84% used at "), "{text}");
    }
}
