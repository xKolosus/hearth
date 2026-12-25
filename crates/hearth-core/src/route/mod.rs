//! Route picking: which model on which account (route) should do a role's work right now.
//!
//! A role (lead, deep, implementer-hard, ...) has an ordered list of `{model, route, effort?}` entries in the
//! config. [`pick`] returns the first entry whose route is installed and logged in, has quota above its floor and is
//! allowed for the project, and says why every earlier entry was skipped. Nothing about roles, models or floors is
//! hardcoded here: the seed lists in [`config::seed_roles`] are only the defaults a fresh config starts with.
//!
//! The selection takes its facts from a [`RouteSources`], so tests inject providers, quota and project privacy and
//! never read the real machine. [`live::LiveSources`] is the real one.

pub mod config;
pub mod live;

#[cfg(test)]
mod tests;

pub use config::{ClaudeWithoutReading, RoleEntry, RoleList, RouteConfig};
pub use live::{pick_live, LiveSources};

use crate::Provider;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};

/// The account that pays for a model call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Route {
    ClaudePlan,
    Agy,
    GoogleApi,
    OpenRouter,
    Groq,
    Mistral,
    OpenCode,
    Vercel,
    Local,
    /// A platform the person added.
    Added(crate::platforms::PlatformId),
}

impl Route {
    pub const ALL: &'static [Route] = &[
        Route::ClaudePlan,
        Route::Agy,
        Route::GoogleApi,
        Route::OpenRouter,
        Route::Groq,
        Route::Mistral,
        Route::OpenCode,
        Route::Vercel,
        Route::Local,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Route::ClaudePlan => "claude-plan",
            Route::Agy => "agy",
            Route::GoogleApi => "google-api",
            Route::OpenRouter => "openrouter",
            Route::Groq => "groq",
            Route::Mistral => "mistral",
            Route::OpenCode => "opencode",
            Route::Vercel => "vercel",
            Route::Local => "local",
            Route::Added(p) => p.db_text(),
        }
    }

    pub fn parse(s: &str) -> Option<Route> {
        let s = s.trim().to_ascii_lowercase();
        Route::ALL.iter().copied().find(|r| r.name() == s).or_else(|| crate::platforms::PlatformId::parse(&s).map(Route::Added))
    }

    /// The route that pays for `provider`'s models.
    pub fn of(provider: Provider) -> Route {
        match provider {
            Provider::Anthropic => Route::ClaudePlan,
            Provider::Google => Route::Agy,
            Provider::GoogleApi => Route::GoogleApi,
            Provider::Vercel => Route::Vercel,
            Provider::Added(p) => Route::Added(p),
            Provider::OpenRouter => Route::OpenRouter,
            Provider::Groq => Route::Groq,
            Provider::Mistral => Route::Mistral,
            Provider::OpenCode => Route::OpenCode,
        }
    }

    /// Whose models this route runs; `None` for the ones of this PC.
    pub fn provider(self) -> Option<Provider> {
        Some(match self {
            Route::ClaudePlan => Provider::Anthropic,
            Route::Agy => Provider::Google,
            Route::GoogleApi => Provider::GoogleApi,
            Route::OpenRouter => Provider::OpenRouter,
            Route::Groq => Provider::Groq,
            Route::Mistral => Provider::Mistral,
            Route::OpenCode => Provider::OpenCode,
            Route::Vercel => Provider::Vercel,
            Route::Added(p) => Provider::Added(p),
            Route::Local => return None,
        })
    }

    /// The provider name `hearth env` lists for this route (E0's `ProviderProbe::provider`). `local` has no probe.
    pub fn provider_name(self) -> Option<&'static str> {
        match self {
            Route::ClaudePlan => Some("claude"),
            Route::Agy => Some("agy"),
            Route::GoogleApi => Some("google-api"),
            Route::OpenRouter => Some("openrouter"),
            Route::Groq => Some("groq"),
            Route::Mistral => Some("mistral"),
            Route::OpenCode => Some("opencode"),
            Route::Vercel => Some("vercel"),
            Route::Local => None,
            Route::Added(p) => Some(p.db_text()),
        }
    }

    pub fn names() -> Vec<&'static str> {
        Route::ALL.iter().map(|r| r.name()).collect()
    }

    /// Free or third-party routes: a private project, or no project at all, refuses them. google-api counts as
    /// third-party too: Hearth cannot tell whether a given key is on the free tier, so it fails closed.
    pub fn is_third_party(self) -> bool {
        matches!(self, Route::OpenRouter | Route::Groq | Route::Mistral | Route::OpenCode | Route::GoogleApi | Route::Vercel | Route::Added(_))
    }

    /// Routes that are an API key rather than an installed program.
    pub fn is_key_route(self) -> bool {
        matches!(self, Route::GoogleApi | Route::OpenRouter | Route::Groq | Route::Mistral | Route::Vercel | Route::Added(_))
    }
}

/// The note a claude-plan route qualifies with when there is no usable percentage and no limit hit in force.
pub(crate) const CLAUDE_PASS_NOTE: &str =
    "claude-plan: no percentage reading (desktop sessions don't run the statusline); no limit hit in force";

/// What the machine says about one route's provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderStatus {
    /// The provider is switched off in the config.
    Disabled,
    /// The program is not installed, or the API key is not there.
    Missing,
    /// `logged_in` is `None` when Hearth cannot tell.
    Present { logged_in: Option<bool> },
}

/// One quota window: remaining share, 0.0 to 1.0.
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaWindow {
    pub label: String,
    pub remaining: f64,
}

impl QuotaWindow {
    pub fn new(label: &str, remaining: f64) -> Self {
        Self { label: label.to_string(), remaining }
    }
}

/// What a route's quota source says for one model.
#[derive(Debug, Clone, PartialEq)]
pub enum QuotaReading {
    /// The route has no quota to read (an API key). Passes the floor.
    NoSource,
    /// There is no number to check, and the route qualifies anyway; the text is the whole note.
    PassNoted(String),
    /// There is a source and no usable reading: the text finishes "<route>: ...", e.g. "no quota reading".
    Unavailable(String),
    /// A reading `age_minutes` old. `windows` holds only the windows that have not reset since; empty means every
    /// window has.
    Read { age_minutes: i64, windows: Vec<QuotaWindow> },
}

/// One window of a Claude plan reading, as it was at the reading.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanWindow {
    /// Percent used at the reading, 0 to 100.
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
    /// The reset time has passed since the reading: the window counts as reset.
    pub reset_passed: bool,
}

/// A Claude plan percentage reading: the statusline's (`claude-quota.json`) or one a session reported
/// (`hearth quota report claude-plan`, `claude-plan-reading.json`). The newest of the two is the reading.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanReading {
    pub captured: DateTime<Utc>,
    pub age_minutes: i64,
    /// `None`: the statusline wrote it. `Some(who)`: a session reported it.
    pub source: Option<String>,
    pub five_hour: Option<PlanWindow>,
    pub weekly: Option<PlanWindow>,
}

impl PlanReading {
    /// The windows still ahead of their reset, as remaining fractions: what the floor is checked against.
    pub fn windows(&self) -> Vec<QuotaWindow> {
        [("5h", &self.five_hour), ("weekly", &self.weekly)]
            .into_iter()
            .filter_map(|(label, w)| w.as_ref().filter(|w| !w.reset_passed).map(|w| (label, w)))
            .map(|(label, w)| QuotaWindow::new(label, ((100.0 - w.used_percent) / 100.0).clamp(0.0, 1.0)))
            .collect()
    }

    /// "reported by hub" or "from Claude Code" (its statusline, or its answer when asked).
    pub fn origin(&self) -> String {
        match &self.source {
            Some(who) => format!("reported by {who}"),
            None => "from Claude Code".to_string(),
        }
    }

    /// "Claude plan (reported by hub, 37 min ago): 5h 93% used, resets 23:20; weekly 40% used, resets Fri 10:00".
    pub fn headline(&self) -> String {
        let now = self.captured + chrono::Duration::minutes(self.age_minutes);
        let window = |label: &str, w: &Option<PlanWindow>| {
            w.as_ref().map(|w| {
                let reset = match (w.reset_passed, w.resets_at) {
                    (true, _) => "reset since".to_string(),
                    (false, Some(at)) => format!("resets {}", clock(at, now)),
                    (false, None) => "reset time unknown".to_string(),
                };
                format!("{label} {} used, {reset}", pct(w.used_percent / 100.0))
            })
        };
        let parts: Vec<String> =
            [window("5h", &self.five_hour), window("weekly", &self.weekly)].into_iter().flatten().collect();
        format!("Claude plan ({}, {} min ago): {}", self.origin(), self.age_minutes, parts.join("; "))
    }
}

/// "18:00" in local time; with the weekday when it is more than a day from `near`.
pub(crate) fn clock(at: DateTime<Utc>, near: DateTime<Utc>) -> String {
    let local = at.with_timezone(&chrono::Local);
    if (at - near).num_hours().abs() >= 24 {
        local.format("%a %H:%M").to_string()
    } else {
        local.format("%H:%M").to_string()
    }
}

/// Why a Claude plan reading leaves the plan uncertain, or `None`. Uncertain: the reading is older than
/// `claude_uncertain_after_minutes`, unless its 5-hour window has reset since and the weekly is at or above the
/// floor (or has reset too, or the reading has no weekly window); or the 5-hour window was used above the threshold
/// at the reading and has not reset since. The threshold is `claude_uncertain_five_hour_used_percent`, raised to
/// `100 - floor` for an entry with its own `floor_percent` (a floor set on purpose is not overridden). `entry`
/// `None`: the claude-plan route's own floor and the config's threshold.
pub fn plan_uncertainty(cfg: &RouteConfig, r: &PlanReading, entry: Option<&RoleEntry>) -> Option<String> {
    let floor = match entry {
        Some(e) => cfg.entry_floor_percent(e, Route::ClaudePlan),
        None => cfg.floor_percent(Route::ClaudePlan),
    };
    let now = r.captured + chrono::Duration::minutes(r.age_minutes);
    let at = clock(r.captured, now);
    let five_reset = r.five_hour.as_ref().is_some_and(|w| w.reset_passed);
    // No weekly window in the reading is no reason to stay uncertain once the 5-hour window has reset.
    let weekly_ok = r.weekly.as_ref().is_none_or(|w| w.reset_passed || 100.0 - w.used_percent >= floor as f64);
    let max = i64::from(cfg.claude_uncertain_after_minutes);
    if r.age_minutes > max && !(five_reset && weekly_ok) {
        return Some(format!("reading {} min old ({} at {at}), over {max} min", r.age_minutes, r.origin()));
    }
    let own = entry.and_then(|e| e.floor_percent).map_or(0, |f| 100u32.saturating_sub(f));
    let limit = f64::from(cfg.claude_uncertain_five_hour_used_percent.max(own));
    match &r.five_hour {
        Some(w) if !w.reset_passed && w.used_percent > limit => {
            let reset = match w.resets_at {
                Some(t) => format!("resets {}", clock(t, now)),
                None => "reset time unknown".to_string(),
            };
            Some(format!("5h {} used at {at}, {reset}", pct(w.used_percent / 100.0)))
        }
        _ => None,
    }
}

/// Where the selection gets its facts. Tests implement it; [`live::LiveSources`] reads the machine.
pub trait RouteSources {
    fn provider(&self, route: Route) -> ProviderStatus;
    fn quota(&self, route: Route, model: &str) -> QuotaReading;
    /// `None`: the project is not on this machine's list. With duplicate names, private if any is.
    fn project_private(&self, project: &str) -> Option<bool>;
    fn project_names(&self) -> Vec<String>;
    /// Whether Hearth knows `model` as an id on `route`. Unknown ids are marked "unverified", not refused.
    fn model_known(&self, route: Route, model: &str) -> bool;
    /// The id `model` stands for on `route` today, when the entry names a family ("Claude Opus" on agy).
    fn model_id(&self, _route: Route, _model: &str, _effort: Option<&str>) -> Option<String> {
        None
    }
    /// The newest Claude plan reading (statusline or reported), for the uncertainty rule. `None`: no reading.
    fn claude_reading(&self) -> Option<PlanReading> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Picked {
    pub model: String,
    pub route: String,
    pub effort: Option<String>,
    pub unverified: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skipped {
    pub model: String,
    pub route: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickOutcome {
    pub role: String,
    pub pick: Option<Picked>,
    pub skipped: Vec<Skipped>,
    /// Things worth saying about the pick itself (no quota source, login not verified, unverified model).
    pub notes: Vec<String>,
    /// The Claude plan reading the pick used ([`PlanReading::headline`]), when the list has a claude-plan entry.
    pub reading: Option<String>,
}

impl PickOutcome {
    /// The one JSON answer the CLI and the MCP tool both print.
    pub fn to_json(&self) -> Value {
        json!({
            "role": self.role,
            "pick": self.pick,
            "skipped": self.skipped,
            "notes": self.notes,
            "claude_plan_reading": self.reading,
        })
    }

    pub fn format_text(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        match &self.pick {
            Some(p) => {
                let effort = p.effort.as_deref().map(|e| format!(" (effort {e})")).unwrap_or_default();
                let unv = if p.unverified { " [unverified model id]" } else { "" };
                let _ = writeln!(s, "{}: {} on {}{effort}{unv}", self.role, p.model, p.route);
            }
            None => {
                let _ = writeln!(s, "{}: no route qualifies", self.role);
            }
        }
        for n in &self.notes {
            let _ = writeln!(s, "  note: {n}");
        }
        if let Some(r) = &self.reading {
            let _ = writeln!(s, "  reading: {r}");
        }
        for k in &self.skipped {
            let _ = writeln!(s, "  skipped {}: {}", k.model, k.reason);
        }
        s
    }
}

/// 12, or 14.5: whole numbers stay whole, fractions keep one decimal so a 14.5% reading never reads as the floor.
fn pct(fraction: f64) -> String {
    let p = fraction * 100.0;
    if (p - p.round()).abs() < 0.05 {
        format!("{}%", p.round() as i64)
    } else {
        format!("{p:.1}%")
    }
}

fn windows_text(w: &[QuotaWindow]) -> String {
    w.iter().map(|w| format!("{} {}", w.label, pct(w.remaining))).collect::<Vec<_>>().join(", ")
}

enum Verdict {
    Skip(String),
    /// claude-plan with an uncertain reading: skipped while anything else in the list qualifies.
    Uncertain { reason: String, notes: Vec<String> },
    /// `checked`: the route's quota was read and is above its floor (not an API key with no quota source).
    Ok { notes: Vec<String>, checked: bool },
}

fn evaluate(cfg: &RouteConfig, src: &dyn RouteSources, entry: &RoleEntry, private: Option<(bool, &str)>) -> Verdict {
    let Some(route) = Route::parse(&entry.route) else {
        return Verdict::Skip(format!("unknown route '{}' (routes: {})", entry.route, Route::names().join(", ")));
    };
    let name = route.name();
    // `private`: None means no project was given. Either way a third-party route is refused.
    if route.is_third_party() {
        match private {
            None => {
                return Verdict::Skip(format!("{name}: no project given: third-party routes refused (pass --project)"))
            }
            Some((true, project)) => {
                return Verdict::Skip(format!(
                    "{name}: refused, project {project} is private and {name} is a third-party route"
                ))
            }
            Some((false, _)) => {}
        }
    }
    if route == Route::Local {
        return Verdict::Skip("local: no probe yet".to_string());
    }
    let mut notes = Vec::new();
    match src.provider(route) {
        ProviderStatus::Disabled => return Verdict::Skip(format!("{name}: provider disabled in config")),
        ProviderStatus::Missing if route.is_key_route() => return Verdict::Skip(format!("{name}: API key missing")),
        ProviderStatus::Missing => return Verdict::Skip(format!("{name}: not installed")),
        ProviderStatus::Present { logged_in: Some(false) } => return Verdict::Skip(format!("{name}: not logged in")),
        ProviderStatus::Present { logged_in: None } => notes.push(format!("{name}: login not verified")),
        ProviderStatus::Present { logged_in: Some(true) } => {}
    }
    let mut checked = false;
    match src.quota(route, &entry.model) {
        QuotaReading::NoSource => notes.push(format!("{name}: no quota source (API key), so the floor cannot be checked")),
        QuotaReading::PassNoted(note) => notes.push(note),
        QuotaReading::Unavailable(why) => return Verdict::Skip(format!("{name}: {why}")),
        QuotaReading::Read { age_minutes, windows } => {
            let max = i64::from(cfg.quota_max_age_minutes);
            let plan = if route == Route::ClaudePlan { src.claude_reading() } else { None };
            // A reported reading ages through the uncertainty rule (it may be up to two hours old by design), never
            // through `quota_max_age_minutes` and the claude_without_reading switch.
            let reported = plan.as_ref().and_then(|p| p.source.as_deref());
            let old_report = reported.is_some() && age_minutes > i64::from(cfg.claude_uncertain_after_minutes);
            let stale = reported.is_none() && age_minutes > max;
            if stale && route != Route::ClaudePlan {
                return Verdict::Skip(format!("{name}: no quota reading newer than {max} min"));
            }
            let floor = cfg.entry_floor_percent(entry, route);
            // A stale claude-plan reading still counts for the windows that have not reset: one below the floor
            // skips. Only a stale reading with every window at or above the floor falls to the config switch.
            if let Some(worst) = windows.iter().min_by(|a, b| a.remaining.total_cmp(&b.remaining)) {
                // Fractions, not rounded percents: 14.5% fails a 15% floor.
                if worst.remaining < floor as f64 / 100.0 {
                    let old = if stale || old_report { format!(" (reading {age_minutes} min old)") } else { String::new() };
                    return Verdict::Skip(format!("{name}: {} {} < floor {floor}%{old}", worst.label, pct(worst.remaining)));
                }
            } else if !stale {
                notes.push(format!("{name}: every quota window has reset since the reading"));
            }
            if cfg.claude_without_reading == ClaudeWithoutReading::Skip && (stale || old_report) {
                // Skip mode: a reading past its age counts as no reading, reported or not.
                let max = if stale { max } else { i64::from(cfg.claude_uncertain_after_minutes) };
                return Verdict::Skip(format!("{name}: no quota reading newer than {max} min"));
            }
            if stale {
                notes.push(CLAUDE_PASS_NOTE.to_string());
            }
            if let Some(why) = plan.as_ref().and_then(|p| plan_uncertainty(cfg, p, Some(entry))) {
                return Verdict::Uncertain { reason: format!("{name}: uncertain: {why}"), notes };
            }
            checked = true;
            if let (true, Some(who)) = (old_report, reported) {
                notes.push(format!(
                    "{name}: reading {age_minutes} min old (reported by {who}); its 5h window has reset since and the weekly was above the floor"
                ));
            }
        }
    }
    Verdict::Ok { notes, checked }
}

/// Picks the entry for `role`: the first one that qualifies, in list order. `Err` is a request that cannot be
/// answered at all (unknown or empty role or project); "nothing qualifies" is an `Ok` outcome with `pick: None`
/// and every reason.
pub fn pick(
    cfg: &RouteConfig,
    src: &dyn RouteSources,
    role: &str,
    project: Option<&str>,
) -> Result<PickOutcome, String> {
    let project = match project {
        None => None,
        Some(p) if p.trim().is_empty() => {
            return Err("project must not be empty (leave it out to pick without a project)".to_string())
        }
        Some(p) => Some(p.trim()),
    };
    let entries = cfg.entries_for(role, project).ok_or_else(|| {
        format!("no role named '{role}' (roles: {})", cfg.role_names(project).join(", "))
    })?;
    let private = match project {
        None => None,
        Some(p) => Some((
            src.project_private(p).ok_or_else(|| {
                let names = src.project_names();
                let valid = if names.is_empty() { "none yet: `hearth env project add <path>`".to_string() } else { names.join(", ") };
                format!("project '{p}' is not on this machine's list (projects: {valid})")
            })?,
            p,
        )),
    };
    let reading = entries
        .iter()
        .any(|e| Route::parse(&e.route) == Some(Route::ClaudePlan))
        .then(|| src.claude_reading().map(|r| r.headline()))
        .flatten();
    let outcome = |e: &RoleEntry, mut notes: Vec<String>, skipped: Vec<Skipped>| {
        let route = Route::parse(&e.route).expect("a qualifying entry has a valid route");
        let model = src.model_id(route, &e.model, e.effort.as_deref()).unwrap_or_else(|| e.model.clone());
        if model != e.model {
            notes.push(format!("{} on {} is {model} today", e.model, route.name()));
        }
        let unverified = !src.model_known(route, &model);
        if unverified {
            notes.push(format!("{} is not a model id Hearth knows on {}: unverified", e.model, route.name()));
        }
        let pick = Picked { model, route: e.route.clone(), effort: e.effort.clone(), unverified };
        PickOutcome { role: role.to_string(), pick: Some(pick), skipped, notes, reading: reading.clone() }
    };
    let mut skipped = Vec::new();
    // The first uncertain entry: its place in `skipped`, the entry, its notes and the reason.
    let mut uncertain: Option<(usize, &RoleEntry, Vec<String>, String)> = None;
    // Later entries that qualify but whose quota cannot be checked (API keys): they do not beat an uncertain plan.
    let mut unchecked: Vec<&RoleEntry> = Vec::new();
    for e in entries {
        match evaluate(cfg, src, e, private) {
            Verdict::Skip(reason) => skipped.push(Skipped { model: e.model.clone(), route: e.route.clone(), reason }),
            Verdict::Uncertain { reason, notes } => {
                if uncertain.is_none() {
                    uncertain = Some((skipped.len(), e, notes, reason.clone()));
                }
                skipped.push(Skipped { model: e.model.clone(), route: e.route.clone(), reason });
            }
            // An uncertain plan gives way only to an entry whose quota was read and is above its floor.
            Verdict::Ok { notes, checked } if uncertain.is_none() || checked => return Ok(outcome(e, notes, skipped)),
            Verdict::Ok { .. } => unchecked.push(e),
        }
    }
    // Second pass: nothing with a checked quota qualifies, so the uncertain claude-plan entry is allowed, with a note.
    if let Some((at, e, mut notes, reason)) = uncertain {
        skipped.remove(at);
        let why = if unchecked.is_empty() {
            "nothing else in the role's list qualifies".to_string()
        } else {
            let others: Vec<String> = unchecked.iter().map(|u| format!("{} @ {}", u.model, u.route)).collect();
            format!("the other qualifying entries have no quota to check ({})", others.join(", "))
        };
        notes.insert(0, format!("{reason}; picked anyway: {why}"));
        return Ok(outcome(e, notes, skipped));
    }
    Ok(PickOutcome { role: role.to_string(), pick: None, skipped, notes: Vec::new(), reading })
}

/// `hearth route list`: each role's list with the live quota beside each route.
pub fn format_list(
    cfg: &RouteConfig,
    src: &dyn RouteSources,
    role: Option<&str>,
    project: Option<&str>,
) -> Result<String, String> {
    use std::fmt::Write;
    let names: Vec<String> = match role {
        Some(r) => vec![r.to_string()],
        None => cfg.role_names(project),
    };
    let mut s = String::new();
    for name in names {
        let entries = cfg.entries_for(&name, project).ok_or_else(|| {
            format!("no role named '{name}' (roles: {})", cfg.role_names(project).join(", "))
        })?;
        let _ = writeln!(s, "{name}");
        for (i, e) in entries.iter().enumerate() {
            let effort = e.effort.as_deref().map(|x| format!(" ({x})")).unwrap_or_default();
            let quota = match Route::parse(&e.route) {
                None => "unknown route".to_string(),
                Some(r) => match src.quota(r, &e.model) {
                    QuotaReading::NoSource => "no quota source".to_string(),
                    QuotaReading::PassNoted(note) => note,
                    QuotaReading::Unavailable(why) => why,
                    QuotaReading::Read { age_minutes, windows } => {
                        let w = if windows.is_empty() { "all windows reset".to_string() } else { windows_text(&windows) };
                        let floor = cfg.entry_floor_percent(e, r);
                        let plan = if r == Route::ClaudePlan { src.claude_reading() } else { None };
                        let who = match plan.as_ref().and_then(|p| p.source.as_deref()) {
                            Some(who) => format!(", reported by {who}"),
                            None => String::new(),
                        };
                        let uncertain = match plan.as_ref().and_then(|p| plan_uncertainty(cfg, p, Some(e))) {
                            Some(why) => format!(" [uncertain: {why}]"),
                            None => String::new(),
                        };
                        format!("{w} (floor {floor}%, read {age_minutes} min ago{who}){uncertain}")
                    }
                },
            };
            let _ = writeln!(s, "  {}. {} @ {}{effort}  {quota}", i + 1, e.model, e.route);
        }
    }
    Ok(s)
}
