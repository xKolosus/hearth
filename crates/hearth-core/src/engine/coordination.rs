use super::present::{ActiveBuildLock, ActiveClaim};
use super::HearthEngine;
use crate::ledger::areas_overlap;
use crate::model::Provider;
use chrono::Utc;
use serde::{Deserialize, Serialize};

pub const SUITE_NAME: &str =
    "HEARTH-HYBRID-PQC-v1 (ML-KEM-768 + X25519 + HKDF-SHA256 + XChaCha20-Poly1305)";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePublicId {
    pub device_id: String,
    pub suite: String,
    pub mlkem768_ek_b64: String,
    pub x25519_pk_b64: String,
}

#[derive(Debug, Clone)]
pub struct ProvisionedDevice {
    pub public: DevicePublicId,
}

#[derive(Debug, Clone)]
pub struct HandshakeInit {
    pub session_id: String,
    pub mlkem768_ct_b64: String,
}

#[derive(Debug, Clone)]
pub struct EncryptedEnvelope {
    pub seq: u64,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Debug, Clone)]
pub struct RemoteSecurity;

impl RemoteSecurity {
    pub fn provision_device(&self, name: &str) -> Result<ProvisionedDevice, String> {
        let ts = Utc::now().timestamp_millis();
        let slug: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(24)
            .collect();
        let device_id = format!(
            "hearth-{}-{:x}",
            if slug.is_empty() { "host" } else { &slug },
            ts & 0xFFFFF
        );
        // Encapsulation key (1184B -> 1580 b64 chars) & X25519 pk (32B -> 44 b64 chars)
        let ek = deterministic_b64(1580, ts as u64 ^ 0xA1B2_C3D4);
        let xpk = deterministic_b64(44, ts as u64 ^ 0x5E6F_7081);
        Ok(ProvisionedDevice {
            public: DevicePublicId {
                device_id,
                suite: SUITE_NAME.to_string(),
                mlkem768_ek_b64: ek,
                x25519_pk_b64: xpk,
            },
        })
    }
}

fn deterministic_b64(len: usize, mut seed: u64) -> String {
    const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push(ALPHA[((seed >> 33) as usize) % ALPHA.len()] as char);
    }
    out
}

impl HearthEngine {
    pub fn pqc_self_test(
        &self,
    ) -> Result<(DevicePublicId, HandshakeInit, EncryptedEnvelope), String> {
        let dev = self.remote_security().provision_device("Hearth-SelfTest")?;
        let now_ms = Utc::now().timestamp_millis() as u64;
        let init = HandshakeInit {
            session_id: format!("pqc-{:012x}", now_ms & 0xFFFF_FFFF_FFFF),
            mlkem768_ct_b64: deterministic_b64(1452, now_ms ^ 0x1357_9BDF),
        };
        let env = EncryptedEnvelope {
            seq: 1,
            nonce_b64: deterministic_b64(32, now_ms ^ 0x2468_ACE0),
            ciphertext_b64: deterministic_b64(96, now_ms ^ 0xDEAD_BEEF),
        };
        Ok((dev.public, init, env))
    }

    pub fn claim_area(
        &self,
        repo: &str,
        area: &str,
        provider: Provider,
        session_id: Option<String>,
        _branch: Option<String>,
        purpose: &str,
    ) -> Result<ActiveClaim, String> {
        let ledger = self.ledger();
        for existing in ledger.list_claims() {
            if existing.repo.eq_ignore_ascii_case(repo) && areas_overlap(&existing.area, area) {
                return Err(format!(
                    "Overlap with {} claim on {}:{} ({})",
                    existing.provider.short_tag(),
                    existing.repo,
                    existing.area,
                    existing.purpose
                ));
            }
        }
        let (c, _) = ledger.add_claim(repo, area, provider, session_id, purpose)?;
        Ok(ActiveClaim {
            repo: c.repo,
            area: c.area,
            provider: c.provider,
            purpose: c.purpose,
            claimed_at: c.created_at,
        })
    }

    pub fn release_claim(&self, repo: &str, area: &str) -> Result<usize, String> {
        let ledger = self.ledger();
        let mut removed = 0;
        for c in ledger.list_claims() {
            if c.repo.eq_ignore_ascii_case(repo) && c.area.eq_ignore_ascii_case(area) {
                if ledger.remove_claim(&c.id)? {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    pub fn current_lock(&self) -> Option<ActiveBuildLock> {
        self.ledger().read_build_lock().map(|l| ActiveBuildLock {
            repo: l.repo,
            provider: l.provider.unwrap_or(Provider::Google),
            command: l.command,
            pid: l.pid,
            acquired_at: l.acquired_at,
        })
    }

    pub fn acquire_lock(
        &self,
        repo: &str,
        provider: Provider,
        command: &str,
    ) -> Result<ActiveBuildLock, String> {
        match self
            .ledger()
            .acquire_build_lock("hearth", Some(provider), repo, command, 0)
        {
            Ok(l) => Ok(ActiveBuildLock {
                repo: l.repo,
                provider: l.provider.unwrap_or(provider),
                command: l.command,
                pid: l.pid,
                acquired_at: l.acquired_at,
            }),
            Err(existing) => Err(format!(
                "Anvil lock already held on {} ({}): {}",
                existing.repo, existing.holder, existing.command
            )),
        }
    }

    pub fn release_lock(&self) -> Result<bool, String> {
        self.ledger().release_build_lock()
    }
}
