//! The real sources: installed-binary and key-file existence (nothing is run, no secret is read), the Claude
//! statusline cache, the cached agy usage and the config's project list. Read-only.

use super::{pick, PickOutcome, ProviderStatus, QuotaReading, QuotaWindow, Route, RouteSources};
use crate::config::{resolve_binary, HearthConfig};
use crate::model::{Provider, QuotaBucket};
use crate::paths::HearthPaths;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::Path;

/// Exact ids Hearth knows on the Claude plan, besides the model catalog's aliases.
const KNOWN_CLAUDE_IDS: &[&str] = &["claude-opus-5-5", "claude-fable-5-2", "claude-sonnet-5-5", "claude-haiku-5-5"];

/// One Claude reading: when it was captured and its windows still ahead of their reset.
struct ClaudeReading {
    age_minutes: i64,
    windows: Vec<QuotaWindow>,
}

struct AgyReading {
    age_minutes: i64,
    buckets: Vec<QuotaBucket>,
}

pub struct LiveSources {
    now: DateTime<Utc>,
    statuses: Vec<(Route, ProviderStatus)>,
    claude: Option<ClaudeReading>,
    agy: Option<AgyReading>,
    projects: Vec<(String, bool)>,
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

/// `<state>/claude-quota.json`, written by the statusline tee. Age is its `captured_at` (else the file's mtime).
/// A window whose `resets_at` has passed is dropped from the reading, which stays a reading.
fn read_claude(state_dir: &Path, now: DateTime<Utc>) -> Option<ClaudeReading> {
    let file = state_dir.join("claude-quota.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
    let captured = v.get("captured_at").and_then(parse_time).or_else(|| mtime(&file))?;
    let mut windows = Vec::new();
    let mut any = false;
    for (key, label) in [("five_hour", "5h"), ("seven_day", "weekly")] {
        let Some(obj) = v.get(key) else { continue };
        let Some(used) = obj.get("used_percentage").and_then(Value::as_f64) else { continue };
        any = true;
        if obj.get("resets_at").and_then(parse_time).is_some_and(|reset| reset <= now) {
            continue;
        }
        windows.push(QuotaWindow::new(label, ((100.0 - used) / 100.0).clamp(0.0, 1.0)));
    }
    let age_minutes = age_minutes(now, captured)?;
    any.then(|| ClaudeReading { age_minutes, windows })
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
        Route::OpenRouter => Provider::OpenRouter,
        Route::Groq => Provider::Groq,
        Route::Mistral => Provider::Mistral,
        Route::OpenCode => Provider::OpenCode,
        Route::Local => return None,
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
            Some(k) if k.found => ProviderStatus::Present { logged_in: Some(true) },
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

impl LiveSources {
    pub fn load(paths: &HearthPaths, config: &HearthConfig) -> Self {
        Self::load_at(paths, config, Utc::now())
    }

    /// `now` is a parameter so tests can age the readings.
    pub fn load_at(paths: &HearthPaths, config: &HearthConfig, now: DateTime<Utc>) -> Self {
        let keys = crate::key_store::scan_key_statuses(config.effective_keys_dir().as_deref());
        Self {
            now,
            statuses: Route::ALL.iter().filter_map(|r| status_of(*r, config, paths, &keys).map(|s| (*r, s))).collect(),
            claude: read_claude(&paths.hearth_state_dir, now),
            agy: read_agy(paths, now),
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
            Route::ClaudePlan => match &self.claude {
                Some(c) => QuotaReading::Read { age_minutes: c.age_minutes, windows: c.windows.clone() },
                None => none(),
            },
            Route::Agy => {
                let Some(a) = &self.agy else { return none() };
                // The entry's own model group: Gemini's quota says nothing about Claude on agy.
                let fam = family(model);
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

    fn model_known(&self, route: Route, model: &str) -> bool {
        use crate::model_catalog::builtin_models;
        let in_catalog = |p: Provider| builtin_models(p).iter().any(|m| m.id == model);
        match route {
            Route::ClaudePlan => KNOWN_CLAUDE_IDS.contains(&model) || in_catalog(Provider::Anthropic),
            Route::Agy => in_catalog(Provider::Google),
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
    super::format_list(&config.routes, &sources, role, project)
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
        let bin = root.join("fake-claude");
        std::fs::write(&bin, b"").unwrap();
        let mut c = HearthConfig::default();
        for p in [&mut c.google, &mut c.opencode, &mut c.openrouter, &mut c.mistral, &mut c.groq, &mut c.google_api] {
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
        let f = fix();
        let now = Utc::now();
        let s = LiveSources::load_at(&f.paths, &f.config, now);
        assert_eq!(s.quota(Route::ClaudePlan, "x"), QuotaReading::Unavailable("no quota reading".into()));
        write_claude(&f, now, 10.0, 10.0, now + Duration::hours(1));
        let later = LiveSources::load_at(&f.paths, &f.config, now + Duration::minutes(90));
        assert_eq!(windows(later.quota(Route::ClaudePlan, "x")).0, 90);
    }

    #[test]
    fn a_future_dated_reading_is_no_reading_not_fresh_forever() {
        let f = fix();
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
        assert!(!s.model_known(Route::ClaudePlan, "claude-made-up-9"));
        assert!(s.model_known(Route::Agy, "gemini-4-neon-high"));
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
        let s = LiveSources::load_at(&f.paths, &f.config, now + Duration::hours(2));
        assert_eq!(pick(&f.config.routes, &s, "lead", None).unwrap().skipped[0].reason, "claude-plan: no quota reading newer than 60 min");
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
}
