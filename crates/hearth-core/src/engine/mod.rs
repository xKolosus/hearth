mod coordination;
mod dispatch;
mod present;

#[cfg(test)]
mod tests;

pub use coordination::{
    DevicePublicId, EncryptedEnvelope, HandshakeInit, ProvisionedDevice, RemoteSecurity, SUITE_NAME,
};
pub use dispatch::{HandoffRequest, SendOutcome, SendRequest};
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
        let agy_bin = find_bin(
            if cfg!(windows) { "agy.exe" } else { "agy" },
            &[r"D:\tools\agy\bin\agy.exe"],
        );
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        let mut claude_extra = Vec::new();
        if let Some(h) = home {
            claude_extra.push(
                h.join(".local")
                    .join("bin")
                    .join("claude.exe")
                    .to_string_lossy()
                    .to_string(),
            );
        }
        let extra_refs: Vec<&str> = claude_extra.iter().map(|s| s.as_str()).collect();
        let claude_bin = find_bin(
            if cfg!(windows) { "claude.exe" } else { "claude" },
            &extra_refs,
        );
        Self {
            raw,
            agy_bin,
            claude_bin,
        }
    }
}

fn find_bin(name: &str, fallbacks: &[&str]) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for f in fallbacks {
        let p = PathBuf::from(f);
        if p.is_file() {
            return Some(p);
        }
    }
    None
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

    pub fn remote_security(&self) -> RemoteSecurity {
        RemoteSecurity
    }
}
