//! Read-only discovery and handoff bridge adapter for **Lore** (`D:\code\lore`).
//!
//! Performs fast, zero-subprocess, read-only filesystem probes so Hearth can surface
//! Lore connectivity and inject a concise MCP handoff hint without coupling to Lore internals.

use crate::config::resolve_binary;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_LORE_ADDR: &str = "127.0.0.1:7433";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreStatus {
    pub binary_path: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub claude_mcp_linked: bool,
    pub agy_mcp_linked: bool,
    pub skills_installed: usize,
    #[serde(default)]
    pub server_online: bool,
    #[serde(default)]
    pub server_addr: String,
}

impl LoreStatus {
    /// Returns `true` when the Lore CLI is present, either provider has Lore MCP linked, or the server is reachable.
    pub fn is_connected(&self) -> bool {
        self.server_online || self.binary_path.is_some() || self.claude_mcp_linked || self.agy_mcp_linked
    }

    /// Short status badge suitable for CLI/TUI/desktop headers.
    pub fn summary_badge(&self) -> String {
        let linked = self.claude_mcp_linked || self.agy_mcp_linked;
        if self.server_online && linked {
            "LORE: ONLINE".to_string()
        } else if self.server_online {
            "LORE: ONLINE (UNLINKED)".to_string()
        } else if linked {
            "LORE: OFFLINE".to_string()
        } else if self.binary_path.is_some() {
            "LORE: CLI ONLY".to_string()
        } else {
            "LORE: NOT FOUND".to_string()
        }
    }
}

/// Probes the local environment for Lore CLI, config directory, MCP registrations, `lore-*` skills,
/// and live TCP reachability of the local Lore server (`127.0.0.1:7433` or `LORE_URL`).
pub fn probe_lore_status() -> LoreStatus {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let binary_path = resolve_binary("lore").map(PathBuf::from);
    let mut status = probe_lore_status_with(home.as_deref(), binary_path);
    let addr = resolve_lore_addr(home.as_deref());
    status.server_online = probe_tcp_reachable(&addr);
    status.server_addr = addr;
    status
}

/// Extracts `host:port` from a URL like `http://127.0.0.1:7433/mcp` or `127.0.0.1:7433`.
pub fn extract_host_port(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let host_port = rest.split('/').next()?.trim();
    if host_port.contains(':') {
        Some(host_port.to_string())
    } else if !host_port.is_empty() {
        let port = if trimmed.starts_with("https://") { 443 } else { 80 };
        Some(format!("{host_port}:{port}"))
    } else {
        None
    }
}

fn resolve_lore_addr(home: Option<&Path>) -> String {
    if let Ok(env_url) = std::env::var("LORE_URL") {
        if let Some(hp) = extract_host_port(&env_url) {
            return hp;
        }
    }
    if let Some(home) = home {
        let mcp_path = home.join(".gemini").join("config").join("mcp_config.json");
        if let Ok(raw) = fs::read_to_string(mcp_path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(url) = val.pointer("/mcpServers/lore/serverUrl").and_then(Value::as_str) {
                    if let Some(hp) = extract_host_port(url) {
                        return hp;
                    }
                }
            }
        }
    }
    DEFAULT_LORE_ADDR.to_string()
}

fn probe_tcp_reachable(addr: &str) -> bool {
    let Ok(addrs) = addr.to_socket_addrs() else {
        return false;
    };
    let timeout = Duration::from_millis(150);
    for sock in addrs.take(2) {
        if matches!(sock, SocketAddr::V4(_) | SocketAddr::V6(_))
            && TcpStream::connect_timeout(&sock, timeout).is_ok()
        {
            return true;
        }
    }
    false
}

pub(crate) fn probe_lore_status_with(home: Option<&Path>, binary_path: Option<PathBuf>) -> LoreStatus {
    let Some(home) = home else {
        return LoreStatus {
            binary_path,
            server_addr: DEFAULT_LORE_ADDR.to_string(),
            ..LoreStatus::default()
        };
    };

    let config_candidates = [home.join(".config").join("lore"), home.join(".lore")];
    let config_dir = config_candidates.into_iter().find(|p| p.is_dir());

    let claude_mcp_linked = has_lore_mcp_in_file(&home.join(".claude.json"))
        || has_lore_mcp_in_file(&home.join(".claude").join("settings.json"));
    let agy_mcp_linked =
        has_lore_mcp_in_file(&home.join(".gemini").join("config").join("mcp_config.json"));

    let skills_installed = count_lore_skill_dirs(&home.join(".claude").join("skills"))
        + count_lore_skill_dirs(&home.join(".gemini").join("skills"));

    LoreStatus {
        binary_path,
        config_dir,
        claude_mcp_linked,
        agy_mcp_linked,
        skills_installed,
        server_online: false,
        server_addr: DEFAULT_LORE_ADDR.to_string(),
    }
}

/// Returns a concise handoff hint encouraging agents to query Lore MCP when connected.
pub fn lore_handoff_hint(repo: &str, status: &LoreStatus) -> Option<String> {
    if status.is_connected() {
        Some(format!(
            "Lore knowledge base is connected for '{repo}' — query Lore MCP (`brief` / `search`) for team decisions and conventions before changing architecture."
        ))
    } else {
        None
    }
}

fn entry_enabled(entry: &Value) -> bool {
    !entry
        .get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn has_lore_mcp_in_file(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    if let Some(entry) = val.pointer("/mcpServers/lore") {
        if entry_enabled(entry) {
            return true;
        }
    }
    if let Some(projects) = val.get("projects").and_then(|p| p.as_object()) {
        for proj in projects.values() {
            if let Some(entry) = proj.pointer("/mcpServers/lore") {
                if entry_enabled(entry) {
                    return true;
                }
            }
        }
    }
    false
}

fn count_lore_skill_dirs(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            path.is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("lore-"))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn probes_not_found_cli_only_and_linked_states() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();

        let empty = probe_lore_status_with(Some(home), None);
        assert!(!empty.is_connected());
        assert_eq!(empty.summary_badge(), "LORE: NOT FOUND");
        assert!(lore_handoff_hint("hearth", &empty).is_none());

        let cli_only = probe_lore_status_with(Some(home), Some(PathBuf::from("lore.exe")));
        assert!(cli_only.is_connected());
        assert_eq!(cli_only.summary_badge(), "LORE: CLI ONLY");
        assert!(lore_handoff_hint("hearth", &cli_only)
            .unwrap()
            .contains("hearth"));

        // Create config dir, skills, and MCP configs.
        fs::create_dir_all(home.join(".config").join("lore")).unwrap();
        fs::create_dir_all(home.join(".claude").join("skills").join("lore-brief")).unwrap();
        fs::create_dir_all(home.join(".claude").join("skills").join("other-skill")).unwrap();
        fs::create_dir_all(home.join(".gemini").join("skills").join("lore-search")).unwrap();
        fs::create_dir_all(home.join(".gemini").join("config")).unwrap();

        fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"lore":{"command":"lore"}}}"#,
        )
        .unwrap();
        fs::write(
            home.join(".gemini").join("config").join("mcp_config.json"),
            r#"{"mcpServers":{"lore":{"command":"lore","disabled":false}}}"#,
        )
        .unwrap();

        let mut linked = probe_lore_status_with(Some(home), Some(PathBuf::from("lore")));
        assert!(linked.is_connected());
        assert!(linked.claude_mcp_linked);
        assert!(linked.agy_mcp_linked);
        assert_eq!(linked.config_dir, Some(home.join(".config").join("lore")));
        assert_eq!(linked.skills_installed, 2);
        assert_eq!(linked.summary_badge(), "LORE: OFFLINE");

        linked.server_online = true;
        assert_eq!(linked.summary_badge(), "LORE: ONLINE");
        assert_eq!(
            extract_host_port("http://127.0.0.1:7433/mcp").as_deref(),
            Some("127.0.0.1:7433")
        );
    }

    #[test]
    fn disabled_mcp_entry_is_not_counted_as_linked() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(
            home.join(".claude").join("settings.json"),
            r#"{"mcpServers":{"lore":{"command":"lore","disabled":true}}}"#,
        )
        .unwrap();
        let st = probe_lore_status_with(Some(home), None);
        assert!(!st.claude_mcp_linked);
        assert!(!st.is_connected());
    }

    #[test]
    fn detects_project_scoped_claude_mcp_and_dot_lore_dir() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        fs::create_dir_all(home.join(".lore")).unwrap();
        fs::write(
            home.join(".claude.json"),
            r#"{"projects":{"D:/code/hearth":{"mcpServers":{"lore":{"command":"lore"}}}}}"#,
        )
        .unwrap();
        let st = probe_lore_status_with(Some(home), None);
        assert!(st.claude_mcp_linked);
        assert_eq!(st.config_dir, Some(home.join(".lore")));
        assert_eq!(st.summary_badge(), "LORE: OFFLINE");
    }
}
