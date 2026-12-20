//! This machine's identity: the `machine` section of the config (name, project allow-list, optional session cap)
//! and the descriptor built from it. Local only: nothing here listens, pairs or touches the network.
//!
//! SECURITY: the descriptor is built field by field from the allow-listed inputs. It never carries keys, tokens,
//! environment values or any path except the allow-listed projects'.

use crate::anvil::SlotState;
use crate::config::{resolve_binary, HearthConfig};
use crate::engine::Snapshot;
use crate::model::Provider;
use crate::paths::HearthPaths;
use crate::serve::StatusView;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How a session on a project gets its checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpawnMode {
    /// A worktree per session (the default).
    #[default]
    Worktree,
    /// The project's own folder; opt in per project.
    SameFolder,
}

impl SpawnMode {
    pub fn label(self) -> &'static str {
        match self {
            SpawnMode::Worktree => "worktree",
            SpawnMode::SameFolder => "same folder",
        }
    }
}

/// One allow-listed project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineProject {
    pub path: String,
    /// Defaults to the folder's name.
    pub name: Option<String>,
    /// Free and local models are refused on a private project.
    pub private: bool,
    pub spawn: SpawnMode,
}

impl Default for MachineProject {
    fn default() -> Self {
        Self { path: String::new(), name: None, private: false, spawn: SpawnMode::Worktree }
    }
}

impl MachineProject {
    pub fn display_name(&self) -> String {
        match self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => Path::new(&self.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| self.path.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MachineConfig {
    /// Unset means the computer's name, lowercased, spaces as `-`.
    pub name: Option<String>,
    pub projects: Vec<MachineProject>,
    /// No cap when unset: Anvil protects the machine.
    pub max_sessions: Option<u32>,
}

/// "My Laptop" becomes "my-laptop".
pub fn normalize_name(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase()
}

impl MachineConfig {
    pub fn effective_name(&self) -> String {
        self.name
            .as_deref()
            .map(normalize_name)
            .filter(|n| !n.is_empty())
            .or_else(|| crate::os::computer_name().map(|n| normalize_name(&n)).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| "this-machine".to_string())
    }

    pub fn set_name(&mut self, raw: &str) -> Result<String, String> {
        let name = normalize_name(raw);
        if name.is_empty() {
            return Err("the machine name cannot be empty".into());
        }
        self.name = Some(name.clone());
        Ok(name)
    }

    /// Adds a project. The folder must exist and be a git repository; its name must not already be listed.
    pub fn add_project(&mut self, path: &Path, private: bool, same_folder: bool) -> Result<MachineProject, String> {
        if !path.is_dir() {
            return Err(format!("{} is not a folder", path.display()));
        }
        if !path.join(".git").exists() {
            return Err(format!("{} is not a git repository (no .git)", path.display()));
        }
        let abs = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let project = MachineProject {
            path: abs.to_string_lossy().to_string(),
            name: None,
            private,
            spawn: if same_folder { SpawnMode::SameFolder } else { SpawnMode::Worktree },
        };
        let name = project.display_name();
        if self.projects.iter().any(|p| p.display_name().eq_ignore_ascii_case(&name)) {
            return Err(format!("a project named {name} is already listed"));
        }
        self.projects.push(project.clone());
        Ok(project)
    }

    pub fn remove_project(&mut self, name: &str) -> Result<(), String> {
        let before = self.projects.len();
        self.projects.retain(|p| !p.display_name().eq_ignore_ascii_case(name));
        if self.projects.len() == before {
            return Err(format!("no project named {name}"));
        }
        Ok(())
    }
}

/// What a probe found about one provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderProbe {
    pub provider: String,
    pub installed: bool,
    /// `None` when Hearth cannot tell.
    pub logged_in: Option<bool>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OsInfo {
    pub family: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectEntry {
    pub name: String,
    pub path: String,
    pub private: bool,
    pub spawn: SpawnMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnvilLine {
    pub running: u32,
    pub queued: u32,
    pub deferred: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MachineDescriptor {
    pub name: String,
    pub os: OsInfo,
    pub hearth_version: String,
    pub providers: Vec<ProviderProbe>,
    pub projects: Vec<ProjectEntry>,
    /// `None`: no cap.
    pub max_sessions: Option<u32>,
    pub sessions_running: u32,
    /// `None` when Anvil's serve is not running.
    pub anvil: Option<AnvilLine>,
}

/// Pure: the probes and the live state are passed in.
pub fn descriptor(
    config: &HearthConfig,
    os: OsInfo,
    providers: Vec<ProviderProbe>,
    snapshot: &Snapshot,
    anvil: Option<&StatusView>,
) -> MachineDescriptor {
    let m = &config.machine;
    MachineDescriptor {
        name: m.effective_name(),
        os,
        hearth_version: env!("CARGO_PKG_VERSION").to_string(),
        providers,
        projects: m
            .projects
            .iter()
            .map(|p| ProjectEntry {
                name: p.display_name(),
                path: p.path.clone(),
                private: p.private,
                spawn: p.spawn,
            })
            .collect(),
        max_sessions: m.max_sessions,
        sessions_running: snapshot.sessions.iter().filter(|s| s.status.is_active()).count() as u32,
        anvil: anvil.map(|a| AnvilLine {
            running: a.summary.in_use.running,
            queued: a.summary.queued,
            deferred: a
                .slots
                .iter()
                .filter(|s| s.slot.state == SlotState::Queued && s.deferred.is_some())
                .count() as u32,
        }),
    }
}

/// This machine's OS, as the system reports it.
pub fn local_os() -> OsInfo {
    let (family, version) = crate::os::os_info();
    OsInfo { family: family.to_string(), version }
}

/// The capped, read-only probes: binaries and their `--version`, key files' existence. Never reads a secret.
pub fn probe_providers(config: &HearthConfig, paths: &HearthPaths) -> Vec<ProviderProbe> {
    let mut out = Vec::new();
    for provider in [Provider::Anthropic, Provider::Google, Provider::OpenCode] {
        let cfg = config.provider(provider);
        if !cfg.enabled {
            continue;
        }
        let bin = match provider {
            Provider::OpenCode => resolve_binary(&cfg.binary_path).or_else(crate::opencode::resolve_opencode_binary),
            _ => resolve_binary(&cfg.binary_path),
        };
        let version = match (provider, bin.as_deref()) {
            (Provider::OpenCode, Some(_)) => crate::opencode::probe_opencode_version(),
            (_, Some(b)) => crate::config::quick_version(b, &["--version"]),
            _ => None,
        };
        // Claude Code keeps its sign-in beside its projects folder; only the file's existence is looked at.
        let logged_in = match provider {
            Provider::Anthropic => paths
                .claude_projects_dir
                .parent()
                .map(|d| d.join(".credentials.json").is_file())
                .filter(|found| *found),
            _ => None,
        };
        out.push(ProviderProbe {
            provider: provider.cli_name().to_string(),
            installed: bin.is_some(),
            logged_in,
            version,
        });
    }
    let keys_dir: Option<PathBuf> = config.effective_keys_dir();
    for k in crate::key_store::scan_key_statuses(keys_dir.as_deref()) {
        if k.provider == Provider::OpenCode || !config.provider(k.provider).enabled {
            continue;
        }
        out.push(ProviderProbe {
            provider: k.provider.cli_name().to_string(),
            installed: k.found,
            logged_in: Some(k.found),
            version: None,
        });
    }
    out
}

/// The text `hearth env` prints.
pub fn format_descriptor(d: &MachineDescriptor) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let os_version = d.os.version.as_deref().unwrap_or("unknown version");
    let _ = writeln!(s, "Machine  {}", d.name);
    let _ = writeln!(s, "OS       {} {}", d.os.family, os_version);
    let _ = writeln!(s, "Hearth   {}", d.hearth_version);
    let cap = d.max_sessions.map_or("no cap".to_string(), |n| format!("cap {n}"));
    let _ = writeln!(s, "Sessions {} running ({cap})", d.sessions_running);
    match &d.anvil {
        Some(a) => {
            let _ = writeln!(s, "Anvil    {} running, {} queued, {} deferred", a.running, a.queued, a.deferred);
        }
        None => {
            let _ = writeln!(s, "Anvil    not running");
        }
    }
    let _ = writeln!(s, "Providers");
    for p in &d.providers {
        let login = match p.logged_in {
            Some(true) => "logged in",
            Some(false) => "not logged in",
            None => "login unknown",
        };
        let state = if p.installed { "installed" } else { "missing" };
        let ver = p.version.as_deref().map(|v| format!(", {v}")).unwrap_or_default();
        let _ = writeln!(s, "  {:<11} {state}, {login}{ver}", p.provider);
    }
    if d.projects.is_empty() {
        let _ = writeln!(s, "Projects (none: add one with `hearth env project add <path>`)");
    } else {
        let _ = writeln!(s, "Projects");
        for p in &d.projects {
            let private = if p.private { "  private" } else { "" };
            let _ = writeln!(s, "  {:<16} {}  [{}]{private}", p.name, p.path, p.spawn.label());
        }
    }
    s
}

/// The lines Settings shows in its "This machine" card (config only: no probe, no network).
pub fn card_lines(config: &HearthConfig) -> Vec<String> {
    let m = &config.machine;
    let mut lines = vec![format!(
        "Name: {} · {}",
        m.effective_name(),
        m.max_sessions.map_or("no session cap".to_string(), |n| format!("cap {n} sessions"))
    )];
    if m.projects.is_empty() {
        lines.push("No projects yet. Add one with `hearth env project add <path>`.".into());
    }
    for p in &m.projects {
        let private = if p.private { " · PRIVATE" } else { "" };
        lines.push(format!("{} · {}{private} · {}", p.display_name(), p.spawn.label(), p.path));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HearthEngine;
    use tempfile::TempDir;

    fn repo(tmp: &TempDir, name: &str) -> PathBuf {
        let p = tmp.path().join(name);
        std::fs::create_dir_all(p.join(".git")).unwrap();
        p
    }

    fn snap() -> Snapshot {
        HearthEngine::demo_snapshot(Vec::new())
    }

    #[test]
    fn an_old_config_without_machine_loads_with_defaults() {
        let cfg: HearthConfig = serde_json::from_str(r#"{"poll_interval_secs": 5}"#).unwrap();
        assert!(cfg.machine.projects.is_empty());
        assert_eq!(cfg.machine.max_sessions, None);
        assert!(!cfg.machine.effective_name().contains(' '));
    }

    #[test]
    fn names_are_lowercased_with_dashes() {
        assert_eq!(normalize_name("  My Big  Laptop "), "my-big-laptop");
        let mut m = MachineConfig::default();
        assert_eq!(m.set_name("Work PC").unwrap(), "work-pc");
        assert_eq!(m.effective_name(), "work-pc");
        assert!(m.set_name("   ").is_err());
    }

    #[test]
    fn projects_need_an_existing_git_folder_and_default_to_worktree() {
        let tmp = TempDir::new().unwrap();
        let mut m = MachineConfig::default();
        assert!(m.add_project(&tmp.path().join("nope"), false, false).is_err());
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(m.add_project(&plain, false, false).unwrap_err().contains("git"));

        let a = m.add_project(&repo(&tmp, "alpha"), false, false).unwrap();
        assert_eq!(a.display_name(), "alpha");
        assert_eq!(a.spawn, SpawnMode::Worktree);
        let b = m.add_project(&repo(&tmp, "beta"), true, true).unwrap();
        assert!(b.private);
        assert_eq!(b.spawn, SpawnMode::SameFolder);
        assert!(m.add_project(&repo(&tmp, "alpha"), false, false).is_err());

        m.remove_project("ALPHA").unwrap();
        assert!(m.remove_project("alpha").is_err());
        assert_eq!(m.projects.len(), 1);
    }

    #[test]
    fn the_descriptor_is_json_with_the_allow_listed_projects_and_no_secrets() {
        let tmp = TempDir::new().unwrap();
        std::env::set_var("HEARTH_E0_TEST_SECRET", "sk-live-SEEDED-SECRET-123");
        let mut cfg = HearthConfig::default();
        cfg.keys_dir = Some(tmp.path().join("secret-keys-dir").to_string_lossy().to_string());
        cfg.anthropic.binary_path = "sk-live-SEEDED-BINARY-456".into();
        cfg.code_roots = vec![tmp.path().join("private-code-root").to_string_lossy().to_string()];
        let proj = repo(&tmp, "alpha");
        cfg.machine.add_project(&proj, true, false).unwrap();
        cfg.machine.max_sessions = Some(7);

        let probes = vec![ProviderProbe {
            provider: "claude".into(),
            installed: true,
            logged_in: Some(true),
            version: Some("2.1.0 (Claude Code)".into()),
        }];
        let d = descriptor(&cfg, OsInfo { family: "windows".into(), version: Some("10.0.19045".into()) }, probes, &snap(), None);
        let json = serde_json::to_string(&d).unwrap();

        assert!(json.contains("\"alpha\""));
        assert!(json.contains("\"private\":true"));
        assert!(json.contains("\"spawn\":\"worktree\""));
        assert!(json.contains("\"max_sessions\":7"));
        assert!(json.contains("2.1.0"));
        for forbidden in ["SEEDED-SECRET", "SEEDED-BINARY", "secret-keys-dir", "private-code-root", "HEARTH_E0_TEST_SECRET"] {
            assert!(!json.contains(forbidden), "descriptor leaked {forbidden}: {json}");
        }
        std::env::remove_var("HEARTH_E0_TEST_SECRET");
    }

    #[test]
    fn the_anvil_line_and_text_render() {
        let cfg = HearthConfig::default();
        let d = descriptor(&cfg, OsInfo { family: "linux".into(), version: None }, vec![], &snap(), None);
        assert!(d.anvil.is_none());
        assert_eq!(d.max_sessions, None);
        let text = format_descriptor(&d);
        assert!(text.contains("Anvil    not running"));
        assert!(text.contains("no cap"));
        assert!(text.contains("hearth env project add"));
        assert_eq!(card_lines(&cfg).len(), 2);
    }
}
