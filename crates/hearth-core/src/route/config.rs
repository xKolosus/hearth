//! The role lists, floors and per-project overrides, as the config file holds them. Every field has a serde
//! default, so a config written before routes existed (or with only some of the fields) still loads.

use serde::{Deserialize, Serialize};

use super::Route;

/// One choice in a role's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleEntry {
    pub model: String,
    /// A route name (`claude-plan`, `agy`, ...). Kept as text so a typo skips that entry instead of failing the
    /// whole config load.
    pub route: String,
    #[serde(default)]
    pub effort: Option<String>,
    /// This entry's own floor in percent, above the route's: e.g. Opus at high effort on agy kept for when
    /// more of the shared Claude quota is left than Sonnet needs. `None` uses the route's floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_percent: Option<u32>,
}

impl RoleEntry {
    pub fn new(model: &str, route: Route, effort: Option<&str>) -> Self {
        Self { model: model.into(), route: route.name().into(), effort: effort.map(Into::into), floor_percent: None }
    }

    pub fn with_floor(mut self, percent: u32) -> Self {
        self.floor_percent = Some(percent);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleList {
    pub role: String,
    pub entries: Vec<RoleEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProjectRoutes {
    pub project: String,
    /// A role listed here replaces the global list for that role in this project.
    pub roles: Vec<RoleList>,
}

/// What a Claude plan route does with no fresh statusline percentage and no plan-limit hit in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClaudeWithoutReading {
    /// The route qualifies, with a note. The default: the plan is used fully until a limit is hit.
    #[default]
    Pass,
    /// The route is skipped ("no quota reading").
    Skip,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RouteConfig {
    pub roles: Vec<RoleList>,
    pub projects: Vec<ProjectRoutes>,
    /// Remaining quota (percent) below which a route is skipped, unless the route has its own floor.
    pub default_floor_percent: u32,
    /// Per-route floors by route name, in percent.
    pub floors: std::collections::BTreeMap<String, u32>,
    /// A quota reading older than this many minutes counts as no reading, and the route is skipped.
    pub quota_max_age_minutes: u32,
    /// `"pass"` (default) or `"skip"`: claude-plan with no fresh statusline reading and no limit hit in force.
    pub claude_without_reading: ClaudeWithoutReading,
    /// A Claude plan reading older than this many minutes leaves the plan uncertain (agy routes are preferred),
    /// unless its 5-hour window has reset since and its weekly window is above the floor. Default 120: the hub
    /// reports usage every two hours.
    pub claude_uncertain_after_minutes: u32,
    /// A Claude plan reading with the 5-hour window used above this percent leaves the plan uncertain until that
    /// window resets. Default 80.
    pub claude_uncertain_five_hour_used_percent: u32,
}

impl Default for RouteConfig {
    fn default() -> Self {
        Self {
            roles: seed_roles(),
            projects: Vec::new(),
            default_floor_percent: 15,
            floors: Default::default(),
            quota_max_age_minutes: 60,
            claude_without_reading: ClaudeWithoutReading::Pass,
            claude_uncertain_after_minutes: 120,
            claude_uncertain_five_hour_used_percent: 80,
        }
    }
}

impl RouteConfig {
    /// Errors for what the lenient serde load cannot catch: a floor for a route that does not exist.
    pub fn validate(&self) -> Result<(), String> {
        for name in self.floors.keys() {
            if Route::parse(name).is_none() {
                return Err(format!("routes.floors names unknown route '{name}' (routes: {})", Route::names().join(", ")));
            }
        }
        if self.claude_uncertain_five_hour_used_percent > 100 {
            return Err(format!(
                "routes.claude_uncertain_five_hour_used_percent is {}: a percent from 0 to 100",
                self.claude_uncertain_five_hour_used_percent
            ));
        }
        Ok(())
    }

    pub fn floor_percent(&self, route: Route) -> i64 {
        // Keys are matched the way `validate` accepts them (Route::parse), so "Agy" is the agy floor, not ignored.
        let set = self.floors.iter().find(|(k, _)| Route::parse(k) == Some(route)).map(|(_, v)| *v);
        i64::from(set.unwrap_or(self.default_floor_percent))
    }

    /// The floor for one entry: its own when set, else its route's.
    pub fn entry_floor_percent(&self, entry: &RoleEntry, route: Route) -> i64 {
        entry.floor_percent.map(i64::from).unwrap_or_else(|| self.floor_percent(route))
    }

    fn project_roles(&self, project: Option<&str>) -> Option<&ProjectRoutes> {
        let p = project?;
        self.projects.iter().find(|x| x.project.eq_ignore_ascii_case(p))
    }

    /// The list for `role`: the project's override when it has one, else the global list.
    pub fn entries_for(&self, role: &str, project: Option<&str>) -> Option<&[RoleEntry]> {
        fn find<'a>(lists: &'a [RoleList], role: &str) -> Option<&'a [RoleEntry]> {
            lists.iter().find(|l| l.role.eq_ignore_ascii_case(role)).map(|l| &l.entries[..])
        }
        self.project_roles(project).and_then(|p| find(&p.roles, role)).or_else(|| find(&self.roles, role))
    }

    /// Role names in config order, with any a project adds.
    pub fn role_names(&self, project: Option<&str>) -> Vec<String> {
        let mut names: Vec<String> = self.roles.iter().map(|l| l.role.clone()).collect();
        if let Some(p) = self.project_roles(project) {
            for l in &p.roles {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&l.role)) {
                    names.push(l.role.clone());
                }
            }
        }
        names
    }
}

/// The lists a fresh config starts with. Defaults only: the person edits them, and the selection reads the config.
/// They name families, never a version, so a new release needs no change here: the Claude plan's entries are Claude
/// Code's own aliases, and an Antigravity one is the newest model with those words on agy's list
/// ([`crate::model_lists::newest_model`]); one agy does not list shows as unverified. No effort means high there, so the
/// everyday kinds of work ask for medium: they come often, and high uses up the plan.
pub fn seed_roles() -> Vec<RoleList> {
    use Route::{Agy, ClaudePlan};
    let list = |role: &str, entries: Vec<RoleEntry>| RoleList { role: role.into(), entries };
    vec![
        list(
            "lead",
            vec![RoleEntry::new("opus", ClaudePlan, Some("high")), RoleEntry::new("Gemini Neon", Agy, None)],
        ),
        list(
            "deep",
            vec![
                RoleEntry::new("fable", ClaudePlan, Some("high")),
                RoleEntry::new("opus", ClaudePlan, Some("high")),
                RoleEntry::new("Claude Opus", Agy, None),
            ],
        ),
        list(
            "implementer-hard",
            vec![
                RoleEntry::new("opus", ClaudePlan, None),
                RoleEntry::new("Gemini Neon", Agy, None),
                RoleEntry::new("Claude Opus", Agy, None),
            ],
        ),
        list(
            "implementer-easy",
            vec![
                RoleEntry::new("sonnet", ClaudePlan, None),
                RoleEntry::new("Gemini Helium", Agy, Some("medium")),
                RoleEntry::new("Claude Sonnet", Agy, Some("medium")),
            ],
        ),
        list("docs", vec![RoleEntry::new("Gemini Helium", Agy, Some("medium")), RoleEntry::new("sonnet", ClaudePlan, None)]),
        list("chores", vec![RoleEntry::new("haiku", ClaudePlan, None), RoleEntry::new("Gemini Helium", Agy, Some("medium"))]),
    ]
}
