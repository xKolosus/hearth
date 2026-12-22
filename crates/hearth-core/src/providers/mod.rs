//! Hexagonal Provider Platform Abstraction (WP11 step 1).
//!
//! Decouples Hearth's session discovery, transcript parsing, and capability
//! probing from any fixed 2-provider enum so additional coding-agent platforms
//! (`opencode`, `codex`, `cursor`, custom MCP/ACP harnesses) can plug into
//! [`ProviderRegistry`] without modifying core domain workflows.

use crate::agy::{parse_agy_transcript_with_workspace, scan_agy_sessions};
use crate::claude::{parse_claude_jsonl, scan_claude_sessions};
use crate::model::{Provider, SessionRecord};
use crate::paths::HearthPaths;
use crate::repo::KnownRepo;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// Extensible, normalized registry key identifying an agent provider platform.
///
/// Built-in keys include `"anthropic"` and `"google-agy"`, while third-party or
/// upcoming adapters can register `"opencode"`, `"codex"`, `"cursor"`, or any
/// other lowercase slug.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProviderId(String);

impl ProviderId {
    pub const ANTHROPIC: &'static str = "anthropic";
    pub const GOOGLE_AGY: &'static str = "google-agy";
    pub const OPENCODE: &'static str = "opencode";
    pub const OPENROUTER: &'static str = "openrouter";
    pub const MISTRAL: &'static str = "mistral";
    pub const GROQ: &'static str = "groq";
    pub const GOOGLE_API: &'static str = "google_api";
    pub const VERCEL: &'static str = "vercel";
    pub const CODEX: &'static str = "codex";
    pub const CURSOR: &'static str = "cursor";

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into().trim().to_ascii_lowercase())
    }

    pub fn anthropic() -> Self {
        Self(Self::ANTHROPIC.to_string())
    }

    pub fn google_agy() -> Self {
        Self(Self::GOOGLE_AGY.to_string())
    }

    pub fn opencode() -> Self {
        Self(Self::OPENCODE.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn from_legacy(provider: Provider) -> Self {
        match provider {
            Provider::Anthropic => Self::anthropic(),
            Provider::Google => Self::google_agy(),
            Provider::OpenCode => Self::opencode(),
            Provider::OpenRouter => Self(Self::OPENROUTER.to_string()),
            Provider::Mistral => Self(Self::MISTRAL.to_string()),
            Provider::Groq => Self(Self::GROQ.to_string()),
            Provider::GoogleApi => Self(Self::GOOGLE_API.to_string()),
            Provider::Vercel => Self(Self::VERCEL.to_string()),
            Provider::Added(p) => Self(p.db_text().to_string()),
        }
    }

    pub fn to_legacy(&self) -> Option<Provider> {
        match self.0.as_str() {
            Self::ANTHROPIC | "claude" => Some(Provider::Anthropic),
            Self::GOOGLE_AGY | "google" | "agy" => Some(Provider::Google),
            Self::OPENCODE | "oc" => Some(Provider::OpenCode),
            Self::OPENROUTER | "or" => Some(Provider::OpenRouter),
            Self::MISTRAL => Some(Provider::Mistral),
            Self::GROQ => Some(Provider::Groq),
            Self::GOOGLE_API | "google-api" | "gemini-api" | "aistudio" => Some(Provider::GoogleApi),
            Self::VERCEL => Some(Provider::Vercel),
            other => crate::platforms::PlatformId::from_db_text(other).map(Provider::Added),
        }
    }
}

impl From<Provider> for ProviderId {
    fn from(provider: Provider) -> Self {
        Self::from_legacy(provider)
    }
}

impl From<&str> for ProviderId {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl AsRef<str> for ProviderId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Static feature matrix advertised by a [`ProviderAdapter`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub sessions: bool,
    pub streaming: bool,
    pub acp: bool,
    pub models: bool,
    pub quota: bool,
    pub hooks: bool,
    pub subagents: bool,
}

/// Descriptive identity for a registered provider adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderMetadata {
    pub id: ProviderId,
    pub display_name: String,
    pub short_tag: String,
    pub cli_binary: String,
}

/// Hexagonal port implemented by every coding-agent provider platform.
pub trait ProviderAdapter: Send + Sync {
    fn metadata(&self) -> ProviderMetadata;

    fn capabilities(&self) -> Capabilities;

    fn scan_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord>;

    fn parse_transcript(
        &self,
        id: &str,
        transcript_path: &Path,
        workspace_hint: Option<&Path>,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Option<SessionRecord>;
}

/// Built-in adapter for Google Antigravity (`agy`).
#[derive(Debug, Default, Clone, Copy)]
pub struct GoogleAgyAdapter;

impl ProviderAdapter for GoogleAgyAdapter {
    fn metadata(&self) -> ProviderMetadata {
        ProviderMetadata {
            id: ProviderId::google_agy(),
            display_name: "Google (Antigravity)".to_string(),
            short_tag: "AGY".to_string(),
            cli_binary: "agy".to_string(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            sessions: true,
            streaming: true,
            acp: true,
            models: true,
            quota: true,
            hooks: false,
            subagents: true,
        }
    }

    fn scan_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord> {
        scan_all_agy(paths, known_repos, now)
    }

    fn parse_transcript(
        &self,
        id: &str,
        transcript_path: &Path,
        workspace_hint: Option<&Path>,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Option<SessionRecord> {
        // `<brain>/<id>/.system_generated/logs/transcript.jsonl` -> `<brain>/<id>`
        let conv_dir = transcript_path
            .parent()
            .and_then(|logs| logs.parent())
            .and_then(|sysgen| {
                if sysgen.file_name().and_then(|n| n.to_str()) == Some(".system_generated") {
                    sysgen.parent()
                } else {
                    None
                }
            })
            .or_else(|| transcript_path.parent())
            .unwrap_or_else(|| Path::new(""));
        parse_agy_transcript_with_workspace(
            id,
            conv_dir,
            transcript_path,
            workspace_hint,
            known_repos,
            now,
        )
    }
}

/// Built-in adapter for Anthropic Claude Code (`claude`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AnthropicClaudeAdapter;

impl ProviderAdapter for AnthropicClaudeAdapter {
    fn metadata(&self) -> ProviderMetadata {
        ProviderMetadata {
            id: ProviderId::anthropic(),
            display_name: "Anthropic (Claude)".to_string(),
            short_tag: "CLAUDE".to_string(),
            cli_binary: "claude".to_string(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            sessions: true,
            streaming: true,
            acp: false,
            models: true,
            quota: true,
            hooks: true,
            subagents: true,
        }
    }

    fn scan_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord> {
        scan_claude_sessions(&paths.claude_projects_dir, known_repos, now)
    }

    fn parse_transcript(
        &self,
        id: &str,
        transcript_path: &Path,
        workspace_hint: Option<&Path>,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Option<SessionRecord> {
        parse_claude_jsonl(id, transcript_path, workspace_hint, known_repos, now)
    }
}

/// Built-in adapter for OpenCode CLI (`opencode`) with Hearth-native JSONL mirroring.
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenCodeAdapter;

impl ProviderAdapter for OpenCodeAdapter {
    fn metadata(&self) -> ProviderMetadata {
        ProviderMetadata {
            id: ProviderId::opencode(),
            display_name: Provider::OpenCode.label().to_string(),
            short_tag: Provider::OpenCode.short_tag().to_string(),
            cli_binary: Provider::OpenCode.cli_name().to_string(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            sessions: true,
            streaming: true,
            acp: false,
            models: true,
            quota: false,
            hooks: false,
            subagents: false,
        }
    }

    fn scan_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord> {
        let mut sessions: Vec<SessionRecord> =
            crate::openai_compat::scan_hearth_native_sessions(&paths.hearth_state_dir, known_repos, now)
                .into_iter()
                .filter(|s| s.provider == Provider::OpenCode)
                .collect();
        // OpenCode's own store (read only, behind the provider's `enabled` switch).
        crate::snapshot::merge_opencode_sessions(
            &mut sessions,
            crate::opencode_store::scan_opencode_sessions(paths, known_repos, now),
        );
        sessions
    }

    fn parse_transcript(
        &self,
        id: &str,
        transcript_path: &Path,
        _workspace_hint: Option<&Path>,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Option<SessionRecord> {
        crate::openai_compat::parse_hearth_native_jsonl(
            Provider::OpenCode,
            id,
            transcript_path,
            known_repos,
            now,
        )
    }
}

/// Built-in adapter for direct OpenAI-compatible API providers backed by Hearth-native JSONL.
#[derive(Debug, Clone, Copy)]
pub struct HearthNativeApiAdapter {
    pub provider: Provider,
}

impl HearthNativeApiAdapter {
    pub fn new(provider: Provider) -> Self {
        Self { provider }
    }
}

impl ProviderAdapter for HearthNativeApiAdapter {
    fn metadata(&self) -> ProviderMetadata {
        ProviderMetadata {
            id: ProviderId::from_legacy(self.provider),
            display_name: self.provider.label().to_string(),
            short_tag: self.provider.short_tag().to_string(),
            cli_binary: self.provider.cli_name().to_string(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            sessions: true,
            streaming: true,
            acp: false,
            models: true,
            quota: false,
            hooks: false,
            subagents: false,
        }
    }

    fn scan_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord> {
        crate::openai_compat::scan_hearth_native_sessions(&paths.hearth_state_dir, known_repos, now)
            .into_iter()
            .filter(|s| s.provider == self.provider)
            .collect()
    }

    fn parse_transcript(
        &self,
        id: &str,
        transcript_path: &Path,
        _workspace_hint: Option<&Path>,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Option<SessionRecord> {
        crate::openai_compat::parse_hearth_native_jsonl(
            self.provider,
            id,
            transcript_path,
            known_repos,
            now,
        )
    }
}

/// Deterministic registry of [`ProviderAdapter`] implementations keyed by [`ProviderId`].
pub struct ProviderRegistry {
    adapters: BTreeMap<ProviderId, Arc<dyn ProviderAdapter>>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl ProviderRegistry {
    /// Creates an empty registry with no adapters installed.
    pub fn new() -> Self {
        Self {
            adapters: BTreeMap::new(),
        }
    }

    /// Creates a registry pre-populated with Hearth's built-in adapters for every provider.
    pub fn with_builtins() -> Self {
        let mut reg = Self::new();
        reg.register(AnthropicClaudeAdapter);
        reg.register(GoogleAgyAdapter);
        reg.register(OpenCodeAdapter);
        reg.register(HearthNativeApiAdapter::new(Provider::OpenRouter));
        reg.register(HearthNativeApiAdapter::new(Provider::Mistral));
        reg.register(HearthNativeApiAdapter::new(Provider::Groq));
        reg.register(HearthNativeApiAdapter::new(Provider::GoogleApi));
        reg.register(HearthNativeApiAdapter::new(Provider::Vercel));
        reg
    }

    pub fn register<A: ProviderAdapter + 'static>(
        &mut self,
        adapter: A,
    ) -> Option<Arc<dyn ProviderAdapter>> {
        self.register_arc(Arc::new(adapter))
    }

    pub fn register_arc(
        &mut self,
        adapter: Arc<dyn ProviderAdapter>,
    ) -> Option<Arc<dyn ProviderAdapter>> {
        let id = adapter.metadata().id;
        self.adapters.insert(id, adapter)
    }

    pub fn get(&self, id: &ProviderId) -> Option<&Arc<dyn ProviderAdapter>> {
        self.adapters.get(id)
    }

    pub fn get_by_key(&self, key: &str) -> Option<&Arc<dyn ProviderAdapter>> {
        self.adapters.get(&ProviderId::new(key))
    }

    pub fn get_legacy(&self, provider: Provider) -> Option<&Arc<dyn ProviderAdapter>> {
        self.get(&ProviderId::from_legacy(provider))
    }

    pub fn ids(&self) -> Vec<ProviderId> {
        self.adapters.keys().cloned().collect()
    }

    pub fn list(&self) -> Vec<ProviderMetadata> {
        self.adapters.values().map(|a| a.metadata()).collect()
    }

    pub fn adapters(&self) -> impl Iterator<Item = &Arc<dyn ProviderAdapter>> {
        self.adapters.values()
    }

    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }

    /// Scans sessions across every registered adapter that advertises `capabilities().sessions`,
    /// returning them sorted newest-first by `updated_at`.
    pub fn scan_all_sessions(
        &self,
        paths: &HearthPaths,
        known_repos: &[KnownRepo],
        now: DateTime<Utc>,
    ) -> Vec<SessionRecord> {
        let mut sessions = Vec::new();
        for adapter in self.adapters.values() {
            if adapter.capabilities().sessions {
                sessions.extend(adapter.scan_sessions(paths, known_repos, now));
            }
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        sessions
    }
}

/// Antigravity's conversations: agy's, and the app's when it is here. One that both have is agy's.
pub(crate) fn scan_all_agy(paths: &HearthPaths, known_repos: &[KnownRepo], now: DateTime<Utc>) -> Vec<SessionRecord> {
    let mut all: Vec<SessionRecord> = Vec::new();
    for dir in paths.agy_brain_dirs() {
        for session in scan_agy_sessions(&dir, known_repos, now) {
            if !all.iter().any(|s| s.id == session.id) {
                all.push(session);
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    struct StubOpenCodeAdapter;

    impl ProviderAdapter for StubOpenCodeAdapter {
        fn metadata(&self) -> ProviderMetadata {
            ProviderMetadata {
                id: ProviderId::new(ProviderId::OPENCODE),
                display_name: "OpenCode".to_string(),
                short_tag: "OC".to_string(),
                cli_binary: "opencode".to_string(),
            }
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                sessions: true,
                streaming: true,
                acp: true,
                models: true,
                quota: false,
                hooks: false,
                subagents: false,
            }
        }

        fn scan_sessions(
            &self,
            _paths: &HearthPaths,
            _known_repos: &[KnownRepo],
            _now: DateTime<Utc>,
        ) -> Vec<SessionRecord> {
            Vec::new()
        }

        fn parse_transcript(
            &self,
            _id: &str,
            _transcript_path: &Path,
            _workspace_hint: Option<&Path>,
            _known_repos: &[KnownRepo],
            _now: DateTime<Utc>,
        ) -> Option<SessionRecord> {
            None
        }
    }

    #[test]
    fn provider_id_normalizes_and_roundtrips_legacy() {
        assert_eq!(ProviderId::new("  Google-Agy ").as_str(), "google-agy");
        assert_eq!(ProviderId::from(Provider::Anthropic).as_str(), "anthropic");
        assert_eq!(ProviderId::from(Provider::Google).as_str(), "google-agy");
        assert_eq!(ProviderId::anthropic().to_legacy(), Some(Provider::Anthropic));
        assert_eq!(ProviderId::google_agy().to_legacy(), Some(Provider::Google));
        assert_eq!(ProviderId::new(ProviderId::OPENCODE).to_legacy(), Some(Provider::OpenCode));
        assert_eq!(ProviderId::new(ProviderId::OPENROUTER).to_legacy(), Some(Provider::OpenRouter));
        assert_eq!(ProviderId::new(ProviderId::MISTRAL).to_legacy(), Some(Provider::Mistral));
        assert_eq!(ProviderId::new(ProviderId::GROQ).to_legacy(), Some(Provider::Groq));
        assert_eq!(ProviderId::new(ProviderId::GOOGLE_API).to_legacy(), Some(Provider::GoogleApi));
        assert_eq!(ProviderId::new(ProviderId::VERCEL).to_legacy(), Some(Provider::Vercel));
        assert_eq!(ProviderId::new(ProviderId::CODEX).to_legacy(), None);
        assert_eq!(ProviderId::new(ProviderId::CURSOR).to_legacy(), None);
    }

    #[test]
    fn builtin_registry_exposes_capabilities_and_supports_extensibility() {
        let mut reg = ProviderRegistry::with_builtins();
        assert_eq!(reg.len(), Provider::ALL.len());
        assert!(!reg.is_empty());

        let agy = reg.get_legacy(Provider::Google).expect("google-agy");
        assert_eq!(agy.metadata().id.as_str(), "google-agy");
        assert!(agy.capabilities().acp);
        assert!(agy.capabilities().sessions);
        assert!(agy.capabilities().quota);

        let claude = reg.get_by_key("ANTHROPIC").expect("anthropic");
        assert_eq!(claude.metadata().cli_binary, "claude");
        assert!(claude.capabilities().hooks);
        assert!(!claude.capabilities().acp);

        reg.register(StubOpenCodeAdapter);
        assert_eq!(reg.len(), Provider::ALL.len());
        let oc = reg.get_by_key("opencode").expect("opencode");
        assert_eq!(oc.metadata().short_tag, "OC");
        assert!(oc.capabilities().acp);
        assert!(!oc.capabilities().quota);
    }

    #[test]
    fn builtin_adapters_scan_and_parse_transcripts() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let now = Utc::now();
        let t0 = (now - chrono::Duration::seconds(20)).to_rfc3339();

        // Write a minimal agy transcript
        let agy_logs = root
            .join("agy")
            .join("conv-adapter-1")
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&agy_logs).unwrap();
        let agy_tx = agy_logs.join("transcript.jsonl");
        fs::write(
            &agy_tx,
            format!(
                "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"{t0}\",\"content\":\"<USER_REQUEST>\\nTest adapter scan\\n</USER_REQUEST>\"}}\n"
            ),
        )
        .unwrap();

        // Write a minimal claude transcript
        let claude_proj = root.join("claude").join("D--code-hearth");
        fs::create_dir_all(&claude_proj).unwrap();
        let claude_tx = claude_proj.join("cl-adapter-1.jsonl");
        fs::write(
            &claude_tx,
            format!(
                "{{\"type\":\"user\",\"sessionId\":\"cl-adapter-1\",\"timestamp\":\"{t0}\",\"message\":{{\"role\":\"user\",\"content\":\"Test claude adapter\"}}}}\n"
            ),
        )
        .unwrap();

        let paths = HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("hearth"),
            code_roots: Vec::new(),
        };

        let reg = ProviderRegistry::with_builtins();
        let all = reg.scan_all_sessions(&paths, &[], now);
        assert_eq!(all.len(), 2);

        let parsed_agy = reg
            .get_legacy(Provider::Google)
            .unwrap()
            .parse_transcript("conv-adapter-1", &agy_tx, None, &[], now)
            .expect("parse agy");
        assert_eq!(parsed_agy.id, "conv-adapter-1");

        let parsed_claude = reg
            .get_legacy(Provider::Anthropic)
            .unwrap()
            .parse_transcript("cl-adapter-1", &claude_tx, None, &[], now)
            .expect("parse claude");
        assert_eq!(parsed_claude.id, "cl-adapter-1");
    }
}
