mod coordination;
mod dispatch;
mod present;

#[cfg(test)]
mod tests;

pub use dispatch::{run_error, HandoffRequest, SendOutcome, SendRequest};
pub use present::{
    fmt_bytes, fmt_duration, fmt_relative, fmt_tokens, fmt_turn_secs, ActiveBuildLock, ActiveClaim,
    Artifact, QuotaEntry, QuotaInfo, RepoSummary, Session, Snapshot, SnapshotStats,
};

use crate::ledger::Ledger;
use crate::paths::HearthPaths;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct EnginePaths {
    pub raw: HearthPaths,
    pub agy_bin: Option<PathBuf>,
    pub claude_bin: Option<PathBuf>,
}

impl EnginePaths {
    pub fn discover() -> Self {
        let raw = HearthPaths::discover();
        let config = crate::config::HearthConfig::load(&raw);
        let find = |set: &str, name: &str| {
            crate::config::resolve_binary(set).or_else(|| crate::config::resolve_binary(name)).map(PathBuf::from)
        };
        let agy_bin = find(&config.google.binary_path, "agy");
        let claude_bin = find(&config.anthropic.binary_path, "claude");
        Self {
            raw,
            agy_bin,
            claude_bin,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HearthEngine {
    pub paths: EnginePaths,
}

impl HearthEngine {
    pub fn discover() -> Self {
        Self {
            paths: EnginePaths::discover(),
        }
    }

    pub fn from_paths(raw: HearthPaths) -> Self {
        let mut p = EnginePaths::discover();
        p.raw = raw;
        Self { paths: p }
    }

    pub fn ledger(&self) -> Ledger {
        Ledger::new(self.paths.raw.clone())
    }
}
