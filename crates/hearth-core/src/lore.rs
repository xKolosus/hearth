//! Read-only discovery and handoff bridge adapter for **Lore** (`D:\code\lore`).
//!
//! Performs fast, zero-subprocess, read-only filesystem probes so Hearth can surface
//! Lore connectivity and inject a concise MCP handoff hint without coupling to Lore internals.

use crate::config::resolve_binary;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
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
    /// `true` when `LORE_URL` or an MCP `serverUrl` names a Lore server, so an unanswered probe means it is down.
    #[serde(default)]
    pub server_url_configured: bool,
}

impl LoreStatus {
    fn mcp_linked(&self) -> bool {
        self.claude_mcp_linked || self.agy_mcp_linked
    }

    /// Returns `true` when a Lore server URL is configured but did not answer the probe.
    pub fn server_down(&self) -> bool {
        self.server_url_configured && !self.server_online
    }

    /// Returns `true` when the Lore server is reachable, or the CLI / an MCP link is present and no configured
    /// server is down.
    pub fn is_connected(&self) -> bool {
        !self.server_down() && (self.server_online || self.binary_path.is_some() || self.mcp_linked())
    }

    /// Short status badge suitable for CLI/TUI/desktop headers.
    pub fn summary_badge(&self) -> String {
        let badge = match (self.server_online, self.mcp_linked()) {
            (true, true) => "LORE: ONLINE",
            (true, false) => "LORE: ONLINE (UNLINKED)",
            (false, true) if self.server_url_configured => "LORE: OFFLINE",
            (false, true) => "LORE: LINKED",
            (false, false) if self.binary_path.is_some() => "LORE: CLI ONLY",
            (false, false) => "LORE: NOT FOUND",
        };
        badge.to_string()
    }
}

/// Probes the local environment for Lore CLI, config directory, MCP registrations, `lore-*` skills,
/// and live TCP reachability of the local Lore server (`LORE_URL`, the agy MCP `serverUrl`, or `127.0.0.1:7433`).
/// Dials the network: call it off the UI thread.
pub fn probe_lore_status() -> LoreStatus {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let binary_path = resolve_binary("lore").map(PathBuf::from);
    let mut status = probe_lore_status_with(home.as_deref(), binary_path);
    let configured = configured_lore_addr(std::env::var("LORE_URL").ok().as_deref(), home.as_deref());
    status.server_url_configured = configured.is_some();
    status.server_addr = configured.unwrap_or_else(|| DEFAULT_LORE_ADDR.to_string());
    status.server_online = probe_tcp_reachable(&status.server_addr);
    status
}

/// Extracts `host:port` from a URL like `http://127.0.0.1:7433/mcp`, `https://user@host/x?y` or `127.0.0.1:7433`,
/// adding the scheme's default port when none is given.
pub fn extract_host_port(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (rest, default_port) = match trimmed.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (rest, 443),
        Some((_, rest)) => (rest, 80),
        None => (trimmed, 80),
    };
    let authority = rest.split(|c| matches!(c, '/' | '?' | '#')).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return None;
    }
    // A bracketed IPv6 host (`[::1]`) has a port only after its closing bracket.
    let has_port = match host_port.rfind(']') {
        Some(close) => host_port[close + 1..].starts_with(':'),
        None => host_port.contains(':'),
    };
    Some(if has_port {
        host_port.to_string()
    } else {
        format!("{host_port}:{default_port}")
    })
}

/// The Lore server address named by `LORE_URL` or the agy MCP config's `serverUrl`, if either is set.
fn configured_lore_addr(env_url: Option<&str>, home: Option<&Path>) -> Option<String> {
    env_url.and_then(extract_host_port).or_else(|| {
        let raw = fs::read_to_string(home?.join(".gemini").join("config").join("mcp_config.json")).ok()?;
        let val = serde_json::from_str::<Value>(&raw).ok()?;
        extract_host_port(val.pointer("/mcpServers/lore/serverUrl")?.as_str()?)
    })
}

fn probe_tcp_reachable(addr: &str) -> bool {
    let timeout = Duration::from_millis(150);
    addr.to_socket_addrs()
        .is_ok_and(|mut addrs| addrs.by_ref().take(2).any(|sock| TcpStream::connect_timeout(&sock, timeout).is_ok()))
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
        server_url_configured: false,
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

        let linked = probe_lore_status_with(Some(home), Some(PathBuf::from("lore")));
        assert!(linked.is_connected());
        assert!(linked.claude_mcp_linked);
        assert!(linked.agy_mcp_linked);
        assert_eq!(linked.config_dir, Some(home.join(".config").join("lore")));
        assert_eq!(linked.skills_installed, 2);
        assert_eq!(linked.summary_badge(), "LORE: LINKED");
    }

    #[test]
    fn badge_and_connected_follow_server_reachability_only_when_a_url_is_configured() {
        let linked = LoreStatus {
            claude_mcp_linked: true,
            ..LoreStatus::default()
        };
        // Linked stdio Lore with no server URL: no HTTP server is expected, so it stays LINKED.
        assert_eq!(linked.summary_badge(), "LORE: LINKED");
        assert!(linked.is_connected());
        assert!(lore_handoff_hint("hearth", &linked).is_some());

        let down = LoreStatus {
            server_url_configured: true,
            ..linked.clone()
        };
        assert_eq!(down.summary_badge(), "LORE: OFFLINE");
        assert!(down.server_down());
        assert!(!down.is_connected());
        assert!(lore_handoff_hint("hearth", &down).is_none());

        let online = LoreStatus {
            server_online: true,
            ..down.clone()
        };
        assert_eq!(online.summary_badge(), "LORE: ONLINE");
        assert!(online.is_connected());

        let unlinked = LoreStatus {
            server_online: true,
            ..LoreStatus::default()
        };
        assert_eq!(unlinked.summary_badge(), "LORE: ONLINE (UNLINKED)");
        assert!(unlinked.is_connected());

        let cli_down = LoreStatus {
            binary_path: Some(PathBuf::from("lore.exe")),
            server_url_configured: true,
            ..LoreStatus::default()
        };
        assert_eq!(cli_down.summary_badge(), "LORE: CLI ONLY");
        assert!(!cli_down.is_connected());
    }

    #[test]
    fn extracts_host_port_from_urls() {
        let cases = [
            ("http://127.0.0.1:7433/mcp", Some("127.0.0.1:7433")),
            ("127.0.0.1:7433", Some("127.0.0.1:7433")),
            ("  http://localhost  ", Some("localhost:80")),
            ("https://lore.example", Some("lore.example:443")),
            ("HTTPS://lore.example/x", Some("lore.example:443")),
            ("http://[::1]/mcp", Some("[::1]:80")),
            ("http://[::1]:7433/mcp", Some("[::1]:7433")),
            ("http://127.0.0.1:7433?token=x", Some("127.0.0.1:7433")),
            ("http://localhost#frag", Some("localhost:80")),
            ("http://user:pw@127.0.0.1:7433/mcp", Some("127.0.0.1:7433")),
            ("https://user@lore.example?x=1", Some("lore.example:443")),
            ("", None),
            ("http://", None),
            ("http:///mcp", None),
        ];
        for (url, want) in cases {
            assert_eq!(extract_host_port(url).as_deref(), want, "{url}");
        }
    }

    #[test]
    fn configured_addr_prefers_env_then_agy_server_url() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        assert_eq!(configured_lore_addr(None, Some(home)), None);
        assert_eq!(configured_lore_addr(None, None), None);

        fs::create_dir_all(home.join(".gemini").join("config")).unwrap();
        fs::write(
            home.join(".gemini").join("config").join("mcp_config.json"),
            r#"{"mcpServers":{"lore":{"serverUrl":"http://127.0.0.1:9911/mcp"}}}"#,
        )
        .unwrap();
        assert_eq!(configured_lore_addr(None, Some(home)).as_deref(), Some("127.0.0.1:9911"));
        assert_eq!(
            configured_lore_addr(Some("http://localhost:7000"), Some(home)).as_deref(),
            Some("localhost:7000")
        );
        // An unusable LORE_URL falls back to the config file.
        assert_eq!(configured_lore_addr(Some(" "), Some(home)).as_deref(), Some("127.0.0.1:9911"));
    }

    #[test]
    fn tcp_probe_reaches_a_listener_and_not_a_closed_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        assert!(probe_tcp_reachable(&addr));
        drop(listener);
        assert!(!probe_tcp_reachable(&addr));
        assert!(!probe_tcp_reachable("not an address"));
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
        assert_eq!(st.summary_badge(), "LORE: LINKED");
    }
}
