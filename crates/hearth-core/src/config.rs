use crate::model::{hide_console_window, Provider};
use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TerminalPreference {
    #[default]
    Auto,
    WezTerm,
    PowerShell,
}

impl TerminalPreference {
    pub fn as_index(self) -> usize {
        match self {
            TerminalPreference::Auto => 0,
            TerminalPreference::WezTerm => 1,
            TerminalPreference::PowerShell => 2,
        }
    }

    pub fn from_index(idx: usize) -> Self {
        match idx {
            1 => TerminalPreference::WezTerm,
            2 => TerminalPreference::PowerShell,
            _ => TerminalPreference::Auto,
        }
    }

    pub fn labels() -> &'static [&'static str] {
        &["Auto (WezTerm if found)", "WezTerm", "PowerShell"]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub enabled: bool,
    pub binary_path: String,
    pub default_model: String,
    pub default_effort: String,
    pub skip_permissions_headless: bool,
}

/// What Windows tells about the sessions, from the tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoticeConfig {
    pub needs_you: bool,
    pub failed: bool,
    pub finished: bool,
    pub sound: bool,
    /// Nothing is told between `quiet_hours`, "HH:MM-HH:MM" in local time (may wrap past midnight).
    pub quiet: bool,
    pub quiet_hours: String,
}

impl Default for NoticeConfig {
    fn default() -> Self {
        Self { needs_you: true, failed: true, finished: true, sound: true, quiet: false, quiet_hours: "22:00-08:00".into() }
    }
}

impl NoticeConfig {
    /// Whether `time` is in the quiet hours. Hours that cannot be read are none.
    pub fn is_quiet(&self, time: chrono::NaiveTime) -> bool {
        self.quiet && crate::anvil::NightWindow::parse(&self.quiet_hours).is_some_and(|hours| hours.contains(time))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HearthConfig {
    pub google: ProviderConfig,
    pub anthropic: ProviderConfig,
    pub opencode: ProviderConfig,
    pub openrouter: ProviderConfig,
    pub mistral: ProviderConfig,
    pub groq: ProviderConfig,
    pub google_api: ProviderConfig,
    pub vercel: ProviderConfig,
    /// The OpenAI-compatible platforms the person added.
    pub platforms: Vec<crate::platforms::PlatformConfig>,
    pub keys_dir: Option<String>,
    /// The folders the projects are in; none set: found from the sessions (`HearthPaths::discover`).
    pub code_roots: Vec<String>,
    /// Projects left out of the desktop's lists, in lowercase. Only a filter: their sessions stay indexed.
    pub hidden_projects: Vec<String>,
    /// Folders the person chose to work in: listed as projects even with no Git in them.
    pub kept_projects: Vec<String>,
    /// The picture the person chose for a project, by its name in lowercase: where the image file is. A project without
    /// one shows the icon found in its folder.
    #[serde(default)]
    pub project_icons: BTreeMap<String, String>,
    pub poll_interval_secs: u64,
    pub terminal: TerminalPreference,
    /// Blank: found by itself (see [`HearthConfig::wezterm`]).
    pub wezterm_path: String,
    pub auto_refresh_quota_on_startup: bool,
    pub show_aux_pane_by_default: bool,
    /// The desktop's UI zoom (1.0 = 100%; Ctrl+= / Ctrl+- / Ctrl+0), kept between 0.8 and 1.5 by the desktop.
    pub ui_zoom: f32,
    /// The desktop's panel widths, dragged by their edge, in pixels at 100% zoom: the sessions sidebar, the Inspector
    /// and the changes dialog's file list. The desktop keeps them within its limits.
    pub ui_sidebar_w: f32,
    pub ui_inspector_w: f32,
    /// The Inspector's width while it shows a page.
    pub ui_pages_w: f32,
    pub ui_diff_files_w: f32,
    /// Websites opened in Hearth go through Microsoft's check for known bad sites (SmartScreen).
    pub check_websites: bool,
    /// Hearth looks once a day whether a newer one is out (`crate::updates`). Off until the person turns it on.
    #[serde(default)]
    pub check_updates: bool,
    /// Whether Anvil's page shows how it works beside the queue.
    pub ui_anvil_help: bool,
    /// Anvil's night window, "HH:MM-HH:MM" in local time (may wrap past midnight): long exclusive jobs wait for it.
    pub anvil_night_window: String,
    /// An exclusive job expected to run longer than this many minutes waits for the night window.
    pub anvil_long_exclusive_minutes: u32,
    /// Cores and memory Anvil's jobs never get: they stay for the person.
    pub anvil_keep_cores: u32,
    pub anvil_keep_ram_mb: u32,
    /// How many Claude Code programs wait for the next message after their answer, so that it begins at once. Read it
    /// with [`HearthConfig::warm_sessions_cap`]; 0: none waits.
    #[serde(default = "default_warm_sessions")]
    pub warm_sessions: u8,
    /// The tray keeps the PC from sleeping by itself while an agent or a job works.
    pub keep_awake: bool,
    pub notices: NoticeConfig,
    /// The assistant a new session starts with; `None`: the one used last.
    pub new_session_with: Option<Provider>,
    /// A message is sent with Ctrl+Enter, and Enter starts a new line.
    pub ctrl_enter_sends: bool,
    /// The size of a conversation's text at 100% zoom, in pixels; the desktop keeps it within its limits.
    pub ui_text: f32,
    /// Plans say how much of them is used, not how much is left.
    pub show_used: bool,
    /// Days without use before a session goes to the archived ones.
    pub archive_after_days: u32,
    /// What the names of new branches start with, for sessions with a copy of their own. Blank: "hearth/".
    pub branch_prefix: String,
    /// What they started with before, so branches made then are still known as Hearth's.
    pub earlier_branch_prefixes: Vec<String>,
    /// Where those copies are kept. Blank: `worktrees` in Hearth's folder.
    pub copies_folder: String,
    /// Where Android's own tools are, and its emulators. Blank: where they usually are.
    pub android_sdk: String,
    pub android_emulators: String,
    /// Agents may also use a real phone by cable, not only emulators. Off until the person turns it on.
    #[serde(default)]
    pub phone_usb_for_agents: bool,
    /// The editor code opens in, by name. Blank: what Windows has set, or one that is found.
    pub code_editor: String,
    /// This machine's identity: its name, the projects it offers and an optional session cap.
    pub machine: crate::machine::MachineConfig,
    /// The read-only LAN gateway: off by default.
    pub gateway: crate::gateway::GatewayConfig,
    /// Which projects a phone sees.
    pub phone: crate::gateway::PhoneConfig,
    /// Route picking: each role's ordered model/route list, quota floors and per-project overrides.
    pub routes: crate::route::RouteConfig,
}

fn default_warm_sessions() -> u8 {
    1
}

/// Each one keeps a few hundred MB.
pub const MOST_WARM_SESSIONS: u8 = 2;

impl Default for HearthConfig {
    fn default() -> Self {
        Self {
            google: ProviderConfig {
                enabled: true,
                binary_path: if cfg!(windows) {
                    "agy.exe".to_string()
                } else {
                    "agy".to_string()
                },
                // Blank: agy's own default.
                default_model: String::new(),
                default_effort: "high".to_string(),
                skip_permissions_headless: false,
            },
            anthropic: ProviderConfig {
                enabled: true,
                binary_path: if cfg!(windows) {
                    "claude.exe".to_string()
                } else {
                    "claude".to_string()
                },
                // Claude Code's own word for the account's model.
                default_model: "default".to_string(),
                default_effort: "high".to_string(),
                skip_permissions_headless: false,
            },
            opencode: ProviderConfig {
                enabled: true,
                binary_path: if cfg!(windows) {
                    "opencode.cmd".to_string()
                } else {
                    "opencode".to_string()
                },
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            openrouter: ProviderConfig {
                enabled: true,
                binary_path: String::new(),
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            mistral: ProviderConfig {
                enabled: true,
                binary_path: String::new(),
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            groq: ProviderConfig {
                enabled: true,
                binary_path: String::new(),
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            google_api: ProviderConfig {
                enabled: true,
                binary_path: String::new(),
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            vercel: ProviderConfig {
                enabled: true,
                binary_path: String::new(),
                default_model: String::new(),
                default_effort: String::new(),
                skip_permissions_headless: false,
            },
            platforms: Vec::new(),
            keys_dir: None,
            code_roots: Vec::new(),
            hidden_projects: Vec::new(),
            kept_projects: Vec::new(),
            project_icons: BTreeMap::new(),
            poll_interval_secs: 3,
            terminal: TerminalPreference::Auto,
            wezterm_path: String::new(),
            auto_refresh_quota_on_startup: true,
            show_aux_pane_by_default: true,
            ui_zoom: 1.0,
            ui_sidebar_w: 248.0,
            ui_inspector_w: 276.0,
            ui_pages_w: 560.0,
            ui_diff_files_w: 300.0,
            check_websites: true,
            check_updates: false,
            ui_anvil_help: true,
            anvil_night_window: crate::anvil::DEFAULT_NIGHT_WINDOW.to_string(),
            anvil_long_exclusive_minutes: crate::anvil::DEFAULT_LONG_EXCLUSIVE_MINUTES,
            anvil_keep_cores: crate::anvil::RESERVE_CORES,
            anvil_keep_ram_mb: crate::anvil::RESERVE_RAM_MB,
            warm_sessions: default_warm_sessions(),
            keep_awake: false,
            notices: NoticeConfig::default(),
            new_session_with: None,
            ctrl_enter_sends: false,
            ui_text: 15.0,
            show_used: false,
            archive_after_days: crate::model::ARCHIVE_AFTER_DAYS as u32,
            branch_prefix: String::new(),
            earlier_branch_prefixes: Vec::new(),
            copies_folder: String::new(),
            android_sdk: String::new(),
            android_emulators: String::new(),
            phone_usb_for_agents: false,
            code_editor: String::new(),
            machine: crate::machine::MachineConfig::default(),
            gateway: crate::gateway::GatewayConfig::default(),
            phone: crate::gateway::PhoneConfig::default(),
            routes: crate::route::RouteConfig::default(),
        }
    }
}

impl HearthConfig {
    pub fn config_path(paths: &HearthPaths) -> PathBuf {
        paths.hearth_state_dir.join("config.json")
    }

    pub fn load(paths: &HearthPaths) -> Self {
        let path = Self::config_path(paths);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let config = serde_json::from_str::<HearthConfig>(&raw).unwrap_or_default();
        crate::platforms::learn(&config.platforms);
        config
    }

    /// Like [`load`](Self::load), but a config that exists and does not parse (or has an invalid route section) is an
    /// error, never silently replaced by the defaults. A missing file is the defaults.
    pub fn load_strict(paths: &HearthPaths) -> Result<Self, String> {
        let path = Self::config_path(paths);
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("read {}: {e}", path.display())),
        };
        let config: HearthConfig =
            serde_json::from_str(&raw).map_err(|e| format!("{} does not parse: {e}", path.display()))?;
        // First: a role may name an added platform.
        crate::platforms::learn(&config.platforms);
        config.routes.validate().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(config)
    }

    pub fn save(&self, paths: &HearthPaths) -> Result<PathBuf, String> {
        fs::create_dir_all(&paths.hearth_state_dir)
            .map_err(|e| format!("create {}: {e}", paths.hearth_state_dir.display()))?;
        let dest = Self::config_path(paths);
        let tmp = dest.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
        crate::platforms::learn(&self.platforms);
        Ok(dest)
    }

    /// The image chosen for `project`, if one is.
    pub fn project_icon(&self, project: &str) -> Option<&Path> {
        self.project_icons.get(&project.to_lowercase()).map(|image| Path::new(image.as_str()))
    }

    /// Chooses `image` for `project`; `None` goes back to the one in its folder.
    pub fn set_project_icon(&mut self, project: &str, image: Option<&Path>) {
        let key = project.to_lowercase();
        match image {
            Some(image) => self.project_icons.insert(key, image.to_string_lossy().into_owned()),
            None => self.project_icons.remove(&key),
        };
    }

    /// How many programs may wait for the next message at once.
    pub fn warm_sessions_cap(&self) -> usize {
        usize::from(self.warm_sessions.min(MOST_WARM_SESSIONS))
    }

    /// What new branches start with.
    pub fn new_branch_prefix(&self) -> &str {
        Some(self.branch_prefix.trim()).filter(|p| !p.is_empty()).unwrap_or(crate::git::BRANCH_PREFIX)
    }

    /// New branches start with `prefix` from now on; those there are stay known.
    pub fn set_branch_prefix(&mut self, prefix: String) {
        let before = std::mem::replace(&mut self.branch_prefix, prefix);
        self.earlier_branch_prefixes.retain(|p| !p.is_empty() && *p != before && *p != self.branch_prefix);
        if !before.is_empty() && before != self.branch_prefix {
            self.earlier_branch_prefixes.push(before);
        }
    }

    /// Whether `branch` is named as Hearth names its own, now or before.
    pub fn is_own_branch(&self, branch: &str) -> bool {
        let earlier = self.earlier_branch_prefixes.iter().map(String::as_str);
        [crate::git::BRANCH_PREFIX, self.new_branch_prefix()].into_iter().chain(earlier).any(|p| !p.is_empty() && branch.starts_with(p))
    }

    /// The folder new copies go in, one folder in it for each project.
    pub fn copies_root(&self, paths: &HearthPaths) -> PathBuf {
        match self.copies_folder.trim() {
            "" => crate::git::copies_root(paths),
            folder => PathBuf::from(folder),
        }
    }

    pub fn provider(&self, provider: Provider) -> &ProviderConfig {
        match provider {
            Provider::Google => &self.google,
            Provider::Anthropic => &self.anthropic,
            Provider::OpenCode => &self.opencode,
            Provider::OpenRouter => &self.openrouter,
            Provider::Mistral => &self.mistral,
            Provider::Groq => &self.groq,
            Provider::GoogleApi => &self.google_api,
            Provider::Vercel => &self.vercel,
            Provider::Added(_) => {
                let found = self.platforms.iter().find(|p| p.provider() == Some(provider));
                found.map_or(&crate::platforms::REMOVED, |p| &p.settings)
            }
        }
    }

    /// Every provider: the built-in ones, then the added platforms in the order they were added.
    pub fn providers(&self) -> Vec<Provider> {
        Provider::ALL.iter().copied().chain(self.platforms.iter().filter_map(|p| p.provider())).collect()
    }

    /// WezTerm's program: the one set, else the one on PATH or where its installer puts it.
    pub fn wezterm(&self) -> Option<PathBuf> {
        let set = Some(self.wezterm_path.trim()).filter(|s| !s.is_empty()).map(PathBuf::from).filter(|p| p.is_file());
        set.or_else(|| resolve_binary("wezterm-gui").map(PathBuf::from)).or_else(|| {
            let installed = PathBuf::from(std::env::var_os("ProgramFiles")?).join("WezTerm").join("wezterm-gui.exe");
            installed.is_file().then_some(installed)
        })
    }

    pub fn effective_keys_dir(&self) -> Option<PathBuf> {
        if let Some(raw) = self.keys_dir.as_deref() {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        crate::key_store::default_keys_dir()
    }

    /// Where a new key file goes, on a system with no encrypted store: the keys folder, else `~/.hearth/keys`, which is
    /// found by itself from then on.
    pub fn keys_dir_to_write(&self) -> Option<PathBuf> {
        self.effective_keys_dir().or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
            Some(PathBuf::from(home).join(".hearth").join("keys"))
        })
    }

    pub fn apply_to_paths(&self, base: &HearthPaths) -> HearthPaths {
        let mut p = base.clone();
        let roots: Vec<PathBuf> = self
            .code_roots
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
        if !roots.is_empty() {
            p.code_roots = roots;
        }
        p
    }

    pub fn poll_ticks_at_500ms(&self) -> u32 {
        if self.poll_interval_secs == 0 {
            0 // manual only
        } else {
            ((self.poll_interval_secs * 1000) / 500).max(2) as u32
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProviderHealth {
    pub provider_name: String,
    pub binary_found: bool,
    pub resolved_binary: Option<String>,
    pub version_line: Option<String>,
    pub data_dir_exists: bool,
    pub data_dir: PathBuf,
    pub mcp_registered: Option<bool>,
    /// What the CLI says of its own sign-in; `None` when it cannot say.
    pub login: Option<CliLogin>,
}

/// A CLI's sign-in: Claude Code's ends after about 30 days and is not renewed, so the date matters as much.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliLogin {
    pub signed_in: bool,
    pub expires: Option<chrono::DateTime<chrono::Utc>>,
}

/// How long before a sign-in ends that Hearth starts warning.
pub const LOGIN_WARN_DAYS: i64 = 3;

impl CliLogin {
    /// What to tell the person, if anything: signed out, ended, or ending soon.
    pub fn problem(&self, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
        match self.expires {
            _ if !self.signed_in => Some("not signed in".into()),
            Some(at) if at <= now => Some("sign-in has ended".into()),
            Some(at) if at - now < chrono::Duration::days(LOGIN_WARN_DAYS) => {
                Some(format!("sign-in ends in {}", crate::model::format_until(Some(at), now)))
            }
            _ => None,
        }
    }
}

/// Claude Code's own answer to `claude auth status` (JSON, under a second). Only `loggedIn` and `loginExpiresAt` are
/// read: the rest names the account and is left alone.
pub fn probe_claude_login(bin: &str) -> Option<CliLogin> {
    let mut cmd = Command::new(bin);
    cmd.args(["auth", "status"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut out, 64 * 1024), &mut s);
        s
    });
    crate::os::wait_capped(&mut child, None, Some(std::time::Duration::from_secs(8))).ok()?;
    parse_claude_login(&reader.join().ok()?)
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn claude_says_whether_it_is_signed_in_and_until_when() {
        let now = chrono::Utc::now();
        let json = |t: chrono::DateTime<chrono::Utc>| format!(r#"{{"loggedIn": true, "email": "x", "loginExpiresAt": "{}"}}"#, t.to_rfc3339());
        let ok = parse_claude_login(&json(now + chrono::Duration::days(20))).unwrap();
        assert_eq!(ok.problem(now), None);
        assert!(parse_claude_login(&json(now + chrono::Duration::days(2))).unwrap().problem(now).unwrap().starts_with("sign-in ends in"));
        assert_eq!(parse_claude_login(&json(now - chrono::Duration::hours(1))).unwrap().problem(now).as_deref(), Some("sign-in has ended"));
        assert_eq!(parse_claude_login(r#"{"loggedIn": false}"#).unwrap().problem(now).as_deref(), Some("not signed in"));
        assert_eq!(parse_claude_login("Not logged in. Run claude auth login."), None);
    }
}

fn parse_claude_login(json: &str) -> Option<CliLogin> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    let signed_in = v.get("loggedIn")?.as_bool()?;
    let expires = v.get("loginExpiresAt").and_then(|e| e.as_str()).and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()).map(|t| t.to_utc());
    Some(CliLogin { signed_in, expires })
}

#[derive(Debug, Clone, Default)]
pub struct SystemDiagnostics {
    pub google: ProviderHealth,
    pub anthropic: ProviderHealth,
    pub opencode: ProviderHealth,
    pub key_statuses: Vec<crate::key_store::KeyFileStatus>,
    pub lore_status: crate::lore::LoreStatus,
    pub wezterm_found: bool,
    pub hearth_mcp_bin: Option<PathBuf>,
    pub config_path: PathBuf,
    pub config_exists: bool,
}

impl SystemDiagnostics {
    /// Whether an assistant in use was found and does not say that its sign-in is over or ends soon. One is enough to
    /// work with.
    pub fn assistants_ready(&self, cfg: &HearthConfig) -> bool {
        let now = chrono::Utc::now();
        let ready = |on: bool, health: &ProviderHealth| on && health.binary_found && health.login.as_ref().is_none_or(|l| l.problem(now).is_none());
        ready(cfg.google.enabled, &self.google) || ready(cfg.anthropic.enabled, &self.anthropic) || ready(cfg.opencode.enabled, &self.opencode)
    }

    /// Whether every enabled assistant was found and has no sign-in problem. Used by Settings to know when re-probing can
    /// be skipped.
    pub fn nothing_to_fix(&self, cfg: &HearthConfig) -> bool {
        let now = chrono::Utc::now();
        let ok = |on: bool, health: &ProviderHealth| !on || (health.binary_found && health.login.as_ref().is_none_or(|l| l.problem(now).is_none()));
        self.assistants_ready(cfg) && ok(cfg.google.enabled, &self.google) && ok(cfg.anthropic.enabled, &self.anthropic) && ok(cfg.opencode.enabled, &self.opencode)
    }
}

/// Zero-token read-only health check for subscriptions, OpenCode CLI, key files & local tooling.
pub fn probe_diagnostics(cfg: &HearthConfig, paths: &HearthPaths) -> SystemDiagnostics {
    let google_bin = resolve_binary(&cfg.google.binary_path);
    let claude_bin = resolve_binary(&cfg.anthropic.binary_path);
    let opencode_bin = resolve_binary(&cfg.opencode.binary_path)
        .or_else(crate::opencode::resolve_opencode_binary);

    let google_ver = google_bin.as_deref().and_then(|b| quick_version(b, &["--version"]));
    let claude_ver = claude_bin.as_deref().and_then(|b| quick_version(b, &["--version"]));
    let claude_login = claude_bin.as_deref().and_then(probe_claude_login);
    let google_login = google_bin.as_deref().and_then(crate::model_lists::agy_signed_in).map(|signed_in| CliLogin { signed_in, expires: None });
    let opencode_ver = opencode_bin.as_ref().and_then(|_| crate::opencode::probe_opencode_version());
    let google_mcp = google_bin
        .as_deref()
        .map(|b| check_agy_mcp_registered(b));

    let key_statuses = crate::key_store::key_statuses(cfg);
    let lore_status = crate::lore::probe_lore_status();

    let hearth_mcp_bin = hearth_mcp_binary();

    let config_path = HearthConfig::config_path(paths);
    let opencode_sessions_dir = paths.hearth_state_dir.join("sessions").join("opencode");
    SystemDiagnostics {
        google: ProviderHealth {
            provider_name: "Google (Antigravity)".to_string(),
            binary_found: google_bin.is_some(),
            resolved_binary: google_bin,
            version_line: google_ver,
            data_dir_exists: paths.agy_brain_dir.is_dir(),
            data_dir: paths.agy_brain_dir.clone(),
            mcp_registered: google_mcp,
            login: google_login,
        },
        anthropic: ProviderHealth {
            provider_name: "Anthropic (Claude Code)".to_string(),
            binary_found: claude_bin.is_some(),
            resolved_binary: claude_bin,
            version_line: claude_ver,
            data_dir_exists: paths.claude_projects_dir.is_dir(),
            data_dir: paths.claude_projects_dir.clone(),
            mcp_registered: None,
            login: claude_login,
        },
        opencode: ProviderHealth {
            provider_name: "OpenCode".to_string(),
            binary_found: opencode_bin.is_some(),
            resolved_binary: opencode_bin,
            version_line: opencode_ver,
            data_dir_exists: opencode_sessions_dir.is_dir(),
            data_dir: opencode_sessions_dir,
            mcp_registered: None,
            login: None,
        },
        key_statuses,
        lore_status,
        wezterm_found: cfg.wezterm().is_some(),
        hearth_mcp_bin,
        config_exists: config_path.is_file(),
        config_path,
    }
}

const HEARTH_MCP: &str = if cfg!(windows) { "hearth-mcp.exe" } else { "hearth-mcp" };

/// Hearth's own program for the agents' tools: the one installed with this program, else the one on PATH.
fn hearth_mcp_binary() -> Option<PathBuf> {
    let own = std::env::current_exe().ok();
    own.and_then(|exe| beside(&exe, HEARTH_MCP)).or_else(|| resolve_binary(HEARTH_MCP).map(PathBuf::from))
}

/// The file `name` in the folder of `program`, if it is there.
fn beside(program: &Path, name: &str) -> Option<PathBuf> {
    Some(program.parent()?.join(name)).filter(|p| p.is_file())
}

/// Register `hearth-mcp` into Antigravity (`agy mcp add hearth <bin>`) cleanly via the sanctioned CLI.
pub fn register_hearth_mcp_in_agy(cfg: &HearthConfig) -> Result<String, String> {
    let agy_bin = resolve_binary(&cfg.google.binary_path)
        .ok_or_else(|| format!("Antigravity CLI '{}' not found on PATH", cfg.google.binary_path))?;
    let mcp_bin = hearth_mcp_binary()
        .ok_or_else(|| format!("{HEARTH_MCP} was not found beside Hearth's own programs or on PATH"))?
        .to_string_lossy()
        .to_string();

    let mut cmd = Command::new(&agy_bin);
    cmd.args(["mcp", "add", "hearth", &mcp_bin]);
    hide_console_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run agy mcp add: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("agy mcp add failed: {}", err.trim()));
    }
    Ok(format!("Registered hearth-mcp ({mcp_bin}) in Antigravity"))
}

/// How each program is told to sign in. `claude login` would start a conversation that says "login".
pub(crate) fn login_args(provider: Provider) -> &'static [&'static str] {
    if provider == Provider::Google { &["login"] } else { &["auth", "login"] }
}

/// Opens a terminal window where `provider`'s own program asks the person to sign in.
pub fn launch_provider_login(provider: Provider, cfg: &HearthConfig) -> Result<(), String> {
    let bin = match provider {
        Provider::Google | Provider::Anthropic | Provider::OpenCode => {
            crate::sign_in::program(provider, cfg).ok_or_else(|| format!("{} was not found on this PC", provider.label()))?
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel | Provider::Added(_) => {
            return Err(format!(
                "{} authenticates via API key (env file or environment variable), not interactive CLI login",
                provider.label()
            ));
        }
    };
    #[cfg(windows)]
    {
        // A script (`opencode.cmd`) needs a shell to run it.
        let is_program = bin.to_ascii_lowercase().ends_with(".exe");
        let wezterm = (is_program && matches!(cfg.terminal, TerminalPreference::Auto | TerminalPreference::WezTerm))
            .then(|| cfg.wezterm())
            .flatten();
        let args = login_args(provider);
        let mut cmd = if let Some(wezterm) = wezterm {
            let mut c = Command::new(wezterm);
            c.args(["start", "--", &bin]).args(args);
            c
        } else {
            let mut c = Command::new("powershell.exe");
            c.args(["-NoProfile", "-NoExit", "-Command", &format!("& '{}' {}", bin.replace('\'', "''"), args.join(" "))]);
            c
        };
        crate::os::spawn_in_window(&mut cmd)
            .map_err(|e| format!("failed to open login terminal: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = bin;
        Err("interactive login launcher is Windows-only today".into())
    }
}

/// The program `provider` runs with: the one set in Settings, else the one found.
pub(crate) fn assistant_binary(provider: Provider) -> String {
    binary_in(&HearthConfig::load(&HearthPaths::discover()), provider)
}

fn binary_in(cfg: &HearthConfig, provider: Provider) -> String {
    crate::model_lists::binary(&cfg.provider(provider).binary_path, provider.cli_name())
}

pub fn resolve_binary(spec: &str) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Never one that only the folder it is looked for in has: that folder may be anybody's project.
    let direct = Path::new(trimmed);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct.to_string_lossy().to_string());
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var).filter(|d| d.is_absolute()) {
            let candidate = dir.join(trimmed);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().to_string());
            }
            #[cfg(windows)]
            if !trimmed.to_ascii_lowercase().ends_with(".exe") {
                let with_exe = dir.join(format!("{trimmed}.exe"));
                if with_exe.is_file() {
                    return Some(with_exe.to_string_lossy().to_string());
                }
            }
        }
    }
    // Check common user-local install paths (e.g. `~/.local/bin/claude.exe` when launched
    // from Windows Explorer without shell profile PATH additions).
    if let Some(home) = user_home_dir() {
        let local_bin = home.join(".local").join("bin");
        let candidate = local_bin.join(trimmed);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
        #[cfg(windows)]
        if !trimmed.to_ascii_lowercase().ends_with(".exe") {
            let with_exe = local_bin.join(format!("{trimmed}.exe"));
            if with_exe.is_file() {
                return Some(with_exe.to_string_lossy().to_string());
            }
        }
    }
    // Installed since this program started.
    let names = [trimmed.to_string(), format!("{trimmed}.exe")];
    let names = &names[..if trimmed.to_ascii_lowercase().ends_with(".exe") { 1 } else { 2 }];
    let found = crate::os::path_now().into_iter().flat_map(|dir| names.iter().map(move |n| dir.join(n))).find(|p| p.is_file());
    found.map(|p| p.to_string_lossy().to_string())
}

/// How long a provider CLI gets to print its version before Settings shows it without one.
pub(crate) const VERSION_PROBE_CAP: std::time::Duration = std::time::Duration::from_secs(8);

pub(crate) fn quick_version(bin: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    hide_console_window(&mut cmd);
    crate::os::first_line_capped(cmd, VERSION_PROBE_CAP)
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn check_agy_mcp_registered(_agy_bin: &str) -> bool {
    // Pure file-based check of Antigravity's `mcp_config.json` (read-only, zero subprocesses!).
    // Never invokes `agy mcp list` which can start stdio MCP servers and flash console windows.
    let Some(home) = user_home_dir() else {
        return false;
    };
    let candidates = [
        home.join(".gemini").join("config").join("mcp_config.json"),
        home.join(".gemini").join("antigravity-cli").join("mcp_config.json"),
        home.join(".gemini").join("antigravity").join("mcp_config.json"),
    ];
    for p in candidates {
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(entry) = val.pointer("/mcpServers/hearth") {
                    let disabled = entry
                        .get("disabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !disabled {
                        return true;
                    }
                }
            } else if raw.contains("\"hearth\"") && raw.contains("hearth-mcp") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_assistant_that_works_is_enough_to_be_ready() {
        let mut cfg = HearthConfig::default();
        let found = ProviderHealth { binary_found: true, ..Default::default() };
        let login = |signed_in| Some(CliLogin { signed_in, expires: None });
        let mut d = SystemDiagnostics::default();
        assert!(!d.assistants_ready(&cfg), "nothing is installed");
        d.anthropic = ProviderHealth { login: login(true), ..found.clone() };
        assert!(d.assistants_ready(&cfg), "Claude alone");
        d.anthropic.login = login(false);
        assert!(!d.assistants_ready(&cfg), "signed out, and there is no other");
        d.google = found.clone();
        assert!(d.assistants_ready(&cfg), "one that cannot say is taken to be signed in");
        cfg.google.enabled = false;
        assert!(!d.assistants_ready(&cfg), "one that is turned off does not count");
        d.opencode = found;
        assert!(d.assistants_ready(&cfg), "OpenCode is one too");
    }

    #[test]
    fn hearths_tools_are_looked_for_beside_the_program_itself() {
        let tmp = TempDir::new().unwrap();
        let program = tmp.path().join("hearth.exe");
        assert_eq!(beside(&program, HEARTH_MCP), None);
        fs::write(tmp.path().join(HEARTH_MCP), "").unwrap();
        assert_eq!(beside(&program, HEARTH_MCP), Some(tmp.path().join(HEARTH_MCP)));
    }

    #[test]
    fn a_run_uses_the_program_set_in_settings() {
        let own = std::env::current_exe().unwrap().to_string_lossy().to_string();
        let mut cfg = HearthConfig::default();
        cfg.anthropic.binary_path.clone_from(&own);
        cfg.google.binary_path = "no-such-program-for-hearth".into();
        assert_eq!(binary_in(&cfg, Provider::Anthropic), own);
        assert!(!binary_in(&cfg, Provider::Google).contains("no-such"), "one that is gone gives way to the one found");
    }
    use tempfile::TempDir;

    #[test]
    fn a_file_from_before_an_option_keeps_what_hearth_did_then() {
        let old: HearthConfig = serde_json::from_str(r#"{"poll_interval_secs": 5}"#).unwrap();
        assert_eq!((old.anvil_keep_cores, old.anvil_keep_ram_mb, old.keep_awake), (2, 2 * 1024, false));
        assert_eq!((old.new_session_with, old.ctrl_enter_sends), (None, false));
        assert!(!old.check_updates, "the network is asked only once the person says so");
        assert_eq!((old.warm_sessions, old.warm_sessions_cap()), (1, 1));
        let warm = |n: u8| serde_json::from_str::<HearthConfig>(&format!(r#"{{"warm_sessions": {n}}}"#)).unwrap().warm_sessions_cap();
        assert_eq!((warm(0), warm(2), warm(9)), (0, 2, 2));
        assert_eq!(old.notices, NoticeConfig::default());
        assert!(old.notices.needs_you && old.notices.failed && old.notices.finished && old.notices.sound && !old.notices.quiet);
        let some: HearthConfig = serde_json::from_str(r#"{"notices": {"sound": false}, "new_session_with": "anthropic"}"#).unwrap();
        assert!(!some.notices.sound && some.notices.finished);
        assert_eq!(some.new_session_with, Some(Provider::Anthropic));
        assert!(old.project_icons.is_empty() && old.project_icon("hearth").is_none());
    }

    #[test]
    fn a_projects_picture_is_kept_by_its_name_in_any_case() {
        let mut cfg = HearthConfig::default();
        cfg.set_project_icon("Orchard", Some(Path::new("C:/pictures/tree.png")));
        assert_eq!(cfg.project_icons.keys().collect::<Vec<_>>(), ["orchard"]);
        let back: HearthConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.project_icon("ORCHARD"), Some(Path::new("C:/pictures/tree.png")));
        cfg.set_project_icon("orchard", None);
        assert!(cfg.project_icons.is_empty());
    }

    #[test]
    fn quiet_hours_hold_only_when_on_and_readable() {
        let at = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let mut n = NoticeConfig { quiet_hours: "23:00-07:30".into(), ..NoticeConfig::default() };
        assert!(!n.is_quiet(at(3, 0)), "off");
        n.quiet = true;
        assert!(n.is_quiet(at(23, 0)) && n.is_quiet(at(7, 29)) && !n.is_quiet(at(7, 30)) && !n.is_quiet(at(12, 0)));
        n.quiet_hours = "late".into();
        assert!(!n.is_quiet(at(3, 0)), "a notice too many is better than one missed");
    }

    #[test]
    fn config_roundtrip_and_path_override() {
        let tmp = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: tmp.path().join("agy"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("hearth"),
            code_roots: vec![tmp.path().join("code")],
        };

        let mut cfg = HearthConfig::default();
        cfg.poll_interval_secs = 5;
        cfg.google.default_model = "gemini-4-carbon".into();
        cfg.anthropic.skip_permissions_headless = true;
        cfg.code_roots = vec![tmp.path().join("custom").to_string_lossy().to_string()];

        cfg.save(&paths).expect("save config");
        let loaded = HearthConfig::load(&paths);
        assert_eq!(loaded.poll_interval_secs, 5);
        assert_eq!(loaded.google.default_model, "gemini-4-carbon");
        assert!(loaded.anthropic.skip_permissions_headless);

        let applied = loaded.apply_to_paths(&paths);
        assert_eq!(applied.code_roots, vec![tmp.path().join("custom")]);
    }

    #[test]
    fn branches_made_under_an_earlier_name_are_still_known() {
        let mut cfg = HearthConfig::default();
        for prefix in ["cosmin/", "team/", "cosmin/", ""] {
            cfg.set_branch_prefix(prefix.into());
        }
        assert_eq!((cfg.new_branch_prefix(), cfg.earlier_branch_prefixes.join(" ").as_str()), ("hearth/", "team/ cosmin/"));
        assert!(["hearth/a", "team/a", "cosmin/a"].iter().all(|b| cfg.is_own_branch(b)) && !cfg.is_own_branch("main"));
    }
}
