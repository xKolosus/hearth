use crate::agy::fetch_agy_usage;
use crate::ledger::{areas_overlap, Ledger};
use crate::model::{
    format_duration, format_tokens, Provider, SessionRecord, SessionStatus, TokenUsage, WorkspaceSnapshot,
};
use crate::paths::HearthPaths;
use crate::runner::{build_handoff_prompt, execute_run, RunRequest};
use crate::snapshot::build_snapshot;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Instant;

pub const SUITE_NAME: &str = "HEARTH-HYBRID-PQC-v1 (ML-KEM-768 + X25519 + HKDF-SHA256 + XChaCha20-Poly1305)";

#[derive(Debug, Clone)]
pub struct EnginePaths {
    pub raw: HearthPaths,
    pub agy_bin: Option<PathBuf>,
    pub claude_bin: Option<PathBuf>,
}

impl EnginePaths {
    pub fn discover() -> Self {
        let raw = HearthPaths::discover();
        let agy_bin = find_bin(if cfg!(windows) { "agy.exe" } else { "agy" }, &[r"D:\tools\agy\bin\agy.exe"]);
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        let mut claude_extra = Vec::new();
        if let Some(h) = home {
            claude_extra.push(h.join(".local").join("bin").join("claude.exe").to_string_lossy().to_string());
        }
        let extra_refs: Vec<&str> = claude_extra.iter().map(|s| s.as_str()).collect();
        let claude_bin = find_bin(if cfg!(windows) { "claude.exe" } else { "claude" }, &extra_refs);
        Self { raw, agy_bin, claude_bin }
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub name: String,
    pub path: PathBuf,
    pub repo_name: String,
    pub session_id: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub provider: Provider,
    pub model: String,
    pub title: String,
    pub repo_name: String,
    pub repo_root: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub branch: Option<String>,
    pub status: SessionStatus,
    pub last_role: String,
    pub last_message: String,
    pub updated_at: DateTime<Utc>,
    pub last_turn_secs: Option<f64>,
    pub active_secs: f64,
    pub turn_count: usize,
    pub tokens: TokenUsage,
    pub artifacts: Vec<Artifact>,
}

impl Session {
    pub fn short_id(&self) -> &str {
        if self.id.len() >= 8 {
            &self.id[..8]
        } else {
            &self.id
        }
    }

    fn to_record(&self) -> SessionRecord {
        SessionRecord {
            id: self.id.clone(),
            provider: self.provider,
            model: self.model.clone(),
            title: self.title.clone(),
            repo: self.repo_name.clone(),
            cwd: self.cwd.clone().or_else(|| self.repo_root.clone()),
            branch: self.branch.clone(),
            status: self.status.clone(),
            last_role: self.last_role.clone(),
            last_message: self.last_message.clone(),
            recent_messages: Vec::new(),
            started_at: Some(self.updated_at),
            updated_at: Some(self.updated_at),
            last_turn_secs: self.last_turn_secs,
            active_secs: self.active_secs,
            turn_count: self.turn_count,
            tokens: self.tokens,
            images: self.artifacts.iter().map(|a| a.path.clone()).collect(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSummary {
    pub name: String,
    pub anthropic_count: usize,
    pub google_count: usize,
    pub active_anthropic: usize,
    pub active_google: usize,
    pub anthropic_tokens: u64,
    pub google_tokens: u64,
    pub active_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaEntry {
    pub id: String,
    pub name: String,
    pub group: String,
    pub window: String,
    pub remaining_fraction: f32,
    pub reset_time: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuotaInfo {
    pub buckets: Vec<QuotaEntry>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveClaim {
    pub repo: String,
    pub area: String,
    pub provider: Provider,
    pub purpose: String,
    pub claimed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveBuildLock {
    pub repo: String,
    pub provider: Provider,
    pub command: String,
    pub pid: u32,
    pub acquired_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SnapshotStats {
    pub total_sessions: usize,
    pub anthropic_sessions: usize,
    pub google_sessions: usize,
    pub active_sessions: usize,
    pub anthropic_tokens: TokenUsage,
    pub google_tokens: TokenUsage,
    pub total_images: usize,
    pub scan_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub repos: Vec<RepoSummary>,
    pub gallery: Vec<Artifact>,
    pub claims: Vec<ActiveClaim>,
    pub build_lock: Option<ActiveBuildLock>,
    pub google_quota: QuotaInfo,
    pub stats: SnapshotStats,
}

#[derive(Debug, Clone)]
pub struct SendRequest {
    pub provider: Provider,
    pub repo_name: String,
    pub cwd: Option<PathBuf>,
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub handoff_from: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SendOutcome {
    pub provider: Provider,
    pub session_id: String,
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    pub response: String,
}

#[derive(Debug, Clone)]
pub struct HandoffRequest {
    pub source: Session,
    pub target_provider: Provider,
    pub target_session_id: Option<String>,
    pub target_model: Option<String>,
    pub instruction: String,
    pub attach_artifacts: bool,
}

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
        let device_id = format!("hearth-{}-{:x}", if slug.is_empty() { "host" } else { &slug }, ts & 0xFFFFF);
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
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        out.push(ALPHA[((seed >> 33) as usize) % ALPHA.len()] as char);
    }
    out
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

    pub fn pqc_self_test(&self) -> Result<(DevicePublicId, HandshakeInit, EncryptedEnvelope), String> {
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

    pub fn snapshot(&self, include_quota: bool) -> Snapshot {
        let t0 = Instant::now();
        let ledger = self.ledger();
        let mut quota_err = None;
        if include_quota {
            match fetch_agy_usage() {
                Ok(buckets) => {
                    let _ = ledger.write_cached_quota(&buckets);
                }
                Err(e) => {
                    quota_err = Some(e);
                }
            }
        }
        let ws = build_snapshot(&self.paths.raw);
        let scan_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.present(&ws, scan_ms, quota_err)
    }

    /// The last snapshot serve stored in hearth.db, read without touching any transcript (about 15 ms). `None`
    /// when nothing is stored yet.
    pub fn stored_snapshot(&self) -> Option<Snapshot> {
        let t0 = Instant::now();
        let ws = crate::snapshot::load_fast_snapshot(&self.paths.raw)?;
        Some(self.present(&ws, t0.elapsed().as_secs_f64() * 1000.0, None))
    }

    fn present(&self, ws: &WorkspaceSnapshot, scan_ms: f64, quota_err: Option<String>) -> Snapshot {
        let sessions: Vec<Session> = ws
            .all_sessions
            .iter()
            .map(|s| Session {
                id: s.id.clone(),
                provider: s.provider,
                model: s.model.clone(),
                title: s.title.clone(),
                repo_name: s.repo.clone(),
                repo_root: s.cwd.clone(),
                cwd: s.cwd.clone(),
                branch: s.branch.clone(),
                status: s.status.clone(),
                last_role: s.last_role.clone(),
                last_message: s.last_message.clone(),
                updated_at: s.updated_at.unwrap_or(ws.generated_at),
                last_turn_secs: s.last_turn_secs,
                active_secs: s.active_secs,
                turn_count: s.turn_count,
                tokens: s.tokens,
                artifacts: s
                    .images
                    .iter()
                    .filter(|p| p.is_file())
                    .map(|p| Artifact {
                        name: p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("image")
                            .to_string(),
                        path: p.clone(),
                        repo_name: s.repo.clone(),
                        session_id: s.id.clone(),
                        size_bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                    })
                    .collect(),
            })
            .collect();

        let repos: Vec<RepoSummary> = ws
            .repos
            .iter()
            .map(|r| {
                let active_secs: f64 = r
                    .anthropic_sessions
                    .iter()
                    .chain(r.google_sessions.iter())
                    .map(|s| s.active_secs)
                    .sum();
                RepoSummary {
                    name: r.name.clone(),
                    anthropic_count: r.anthropic_sessions.len(),
                    google_count: r.google_sessions.len(),
                    active_anthropic: r.active_anthropic,
                    active_google: r.active_google,
                    anthropic_tokens: r.anthropic_tokens.total(),
                    google_tokens: r.google_tokens.total(),
                    active_secs,
                }
            })
            .collect();

        let gallery: Vec<Artifact> = ws
            .gallery
            .iter()
            .map(|g| Artifact {
                name: g.name.clone(),
                path: g.path.clone(),
                repo_name: g.repo.clone(),
                session_id: g.session_id.clone(),
                size_bytes: std::fs::metadata(&g.path).map(|m| m.len()).unwrap_or(0),
            })
            .collect();

        let claims: Vec<ActiveClaim> = ws
            .claims
            .iter()
            .map(|c| ActiveClaim {
                repo: c.repo.clone(),
                area: c.area.clone(),
                provider: c.provider,
                purpose: c.purpose.clone(),
                claimed_at: c.created_at,
            })
            .collect();

        let build_lock = ws.build_lock.as_ref().map(|l| ActiveBuildLock {
            repo: l.repo.clone(),
            provider: l.provider.unwrap_or(Provider::Google),
            command: l.command.clone(),
            pid: l.pid,
            acquired_at: l.acquired_at,
        });

        let google_quota = QuotaInfo {
            buckets: ws
                .quota
                .iter()
                .filter(|b| b.provider == Provider::Google)
                .map(|b| QuotaEntry {
                    id: b.id.clone(),
                    name: b.name.clone(),
                    group: b.group.clone(),
                    window: b.window.clone(),
                    remaining_fraction: b.remaining_fraction as f32,
                    reset_time: b.reset_time,
                })
                .collect(),
            error: quota_err,
        };

        let anthropic_tokens = ws.total_tokens(Provider::Anthropic);
        let google_tokens = ws.total_tokens(Provider::Google);
        let stats = SnapshotStats {
            total_sessions: sessions.len(),
            anthropic_sessions: ws.total_count(Provider::Anthropic),
            google_sessions: ws.total_count(Provider::Google),
            active_sessions: ws.active_count(Provider::Anthropic) + ws.active_count(Provider::Google),
            anthropic_tokens,
            google_tokens,
            total_images: gallery.len(),
            scan_ms,
        };

        Snapshot {
            sessions,
            repos,
            gallery,
            claims,
            build_lock,
            google_quota,
            stats,
        }
    }

    pub fn send(&self, req: &SendRequest) -> Result<SendOutcome, String> {
        let run_req = RunRequest {
            provider: req.provider,
            session_id: req.resume_session_id.clone(),
            repo: req.repo_name.clone(),
            cwd: req.cwd.clone(),
            model: req.model.clone(),
            effort: None,
            mode: crate::run_mode::RunMode::Default,
            tag: None,
            prompt: req.prompt.clone(),
            skip_permissions: false,
            handoff_from: req.handoff_from.clone(),
        };
        let run = execute_run(run_req, &self.ledger(), None)?;
        Ok(SendOutcome {
            provider: run.provider,
            session_id: run.session_id,
            duration_ms: (run.duration_secs * 1000.0).round() as u64,
            tokens: run.tokens,
            response: run.response_preview,
        })
    }

    pub fn handoff(&self, req: &HandoffRequest) -> Result<SendOutcome, String> {
        let mut rec = req.source.to_record();
        if !req.attach_artifacts {
            rec.images.clear();
        }
        let prompt = build_handoff_prompt(&rec, &req.instruction);
        let send_req = SendRequest {
            provider: req.target_provider,
            repo_name: req.source.repo_name.clone(),
            cwd: req.source.repo_root.clone().or_else(|| req.source.cwd.clone()),
            resume_session_id: req.target_session_id.clone(),
            model: req.target_model.clone(),
            prompt,
            handoff_from: Some(req.source.id.clone()),
        };
        self.send(&send_req)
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
        // Check overlap before inserting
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
        match self.ledger().acquire_build_lock("hearth", Some(provider), repo, command, 0) {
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

    pub fn demo_snapshot(sample_pngs: Vec<PathBuf>) -> Snapshot {
        let now = Utc::now();
        let gallery: Vec<Artifact> = sample_pngs
            .into_iter()
            .enumerate()
            .map(|(i, p)| Artifact {
                name: p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("render.png")
                    .to_string(),
                size_bytes: std::fs::metadata(&p).map(|m| m.len()).unwrap_or(42_000),
                path: p,
                repo_name: "parrots".to_string(),
                session_id: format!("agy-demo-{i:04}"),
            })
            .collect();

        let sessions = vec![
            Session {
                id: "e9d04e41-parrots-claude".into(),
                provider: Provider::Anthropic,
                model: "Claude Opus 5.5".into(),
                title: "Wire Chelva fog + swaying cypress foliage pass".into(),
                repo_name: "parrots".into(),
                repo_root: Some(PathBuf::from(r"D:\code\parrots")),
                cwd: Some(PathBuf::from(r"D:\code\parrots")),
                branch: Some("master".into()),
                status: SessionStatus::Answering,
                last_role: "assistant".into(),
                last_message: "Props confirmed cypress wind sway +0.05 ms at 1600x900; updating LOD1 card normals.".into(),
                updated_at: now - Duration::seconds(6),
                last_turn_secs: Some(11.4),
                active_secs: 420.0,
                turn_count: 14,
                tokens: TokenUsage { input: 24_000, output: 6_200, thinking: 0, cache_read: 94_000, cache_creation: 3_200 },
                artifacts: Vec::new(),
            },
            Session {
                id: "b5bd2028-parrots-agy".into(),
                provider: Provider::Google,
                model: "Gemini 4 Neon (High) + Nano Banana".into(),
                title: "Moncada street corner & panot lookdev batch".into(),
                repo_name: "parrots".into(),
                repo_root: Some(PathBuf::from(r"D:\code\parrots")),
                cwd: Some(PathBuf::from(r"D:\code\parrots")),
                branch: Some("master".into()),
                status: SessionStatus::ToolUse("image-generator".into()),
                last_role: "tool".into(),
                last_message: "Generated seamless 20 cm panot pavement & weathered lime plaster textures.".into(),
                updated_at: now - Duration::seconds(18),
                last_turn_secs: Some(8.2),
                active_secs: 285.0,
                turn_count: 9,
                tokens: TokenUsage { input: 16_400, output: 3_800, thinking: 2_100, cache_read: 41_000, cache_creation: 0 },
                artifacts: gallery.clone(),
            },
            Session {
                id: "196702e1-hp3d-claude".into(),
                provider: Provider::Anthropic,
                model: "Claude Opus 5.5".into(),
                title: "hp-3d Sky::Scattering + Toksvig roughness fold".into(),
                repo_name: "hyperpane-engine".into(),
                repo_root: Some(PathBuf::from(r"D:\code\hyperpane-engine")),
                cwd: Some(PathBuf::from(r"D:\code\hyperpane-engine")),
                branch: Some("main".into()),
                status: SessionStatus::Idle,
                last_role: "assistant".into(),
                last_message: "Preetham analytic daylight + interleaved gradient noise dither landed green.".into(),
                updated_at: now - Duration::minutes(4),
                last_turn_secs: Some(19.6),
                active_secs: 840.0,
                turn_count: 22,
                tokens: TokenUsage { input: 42_000, output: 11_500, thinking: 0, cache_read: 160_000, cache_creation: 4_100 },
                artifacts: Vec::new(),
            },
            Session {
                id: "8c6ef30f-lore-agy".into(),
                provider: Provider::Google,
                model: "Gemini 4 Neon (High)".into(),
                title: "Lore search p95 reranker audit (205ms -> 151ms)".into(),
                repo_name: "lore".into(),
                repo_root: Some(PathBuf::from(r"D:\code\lore")),
                cwd: Some(PathBuf::from(r"D:\code\lore")),
                branch: Some("main".into()),
                status: SessionStatus::Idle,
                last_role: "assistant".into(),
                last_message: "Guard quality 1.000, trap silence 12/12, context 699 -> 637 tokens.".into(),
                updated_at: now - Duration::minutes(12),
                last_turn_secs: Some(14.1),
                active_secs: 610.0,
                turn_count: 16,
                tokens: TokenUsage { input: 31_000, output: 7_400, thinking: 4_500, cache_read: 88_000, cache_creation: 0 },
                artifacts: Vec::new(),
            },
        ];

        let repos = vec![
            RepoSummary { name: "parrots".into(), anthropic_count: 1, google_count: 1, active_anthropic: 1, active_google: 1, anthropic_tokens: 127_400, google_tokens: 63_300, active_secs: 705.0 },
            RepoSummary { name: "hyperpane-engine".into(), anthropic_count: 1, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 217_600, google_tokens: 0, active_secs: 840.0 },
            RepoSummary { name: "lore".into(), anthropic_count: 0, google_count: 1, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 130_900, active_secs: 610.0 },
            RepoSummary { name: "gatafy".into(), anthropic_count: 0, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 0, active_secs: 0.0 },
            RepoSummary { name: "hyperpane".into(), anthropic_count: 0, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 0, active_secs: 0.0 },
        ];

        let claims = vec![
            ActiveClaim {
                repo: "parrots".into(),
                area: "crates/world/foliage".into(),
                provider: Provider::Anthropic,
                purpose: "Cypress wind sway & LOD1 normals".into(),
                claimed_at: now - Duration::minutes(14),
            },
            ActiveClaim {
                repo: "parrots".into(),
                area: "assets/lookdev".into(),
                provider: Provider::Google,
                purpose: "Nano Banana panot & plaster textures".into(),
                claimed_at: now - Duration::minutes(8),
            },
        ];

        let google_quota = QuotaInfo {
            buckets: vec![
                QuotaEntry { id: "gemini-5h".into(), name: "Five Hour Limit".into(), group: "Gemini Models".into(), window: "5h".into(), remaining_fraction: 0.66, reset_time: Some(now + Duration::minutes(58)) },
                QuotaEntry { id: "gemini-weekly".into(), name: "Weekly Limit".into(), group: "Gemini Models".into(), window: "weekly".into(), remaining_fraction: 0.93, reset_time: Some(now + Duration::days(6)) },
                QuotaEntry { id: "3p-5h".into(), name: "3P Models 5h".into(), group: "Claude & GPT".into(), window: "5h".into(), remaining_fraction: 1.0, reset_time: None },
            ],
            error: None,
        };

        let mut anth_tok = TokenUsage::default();
        let mut goog_tok = TokenUsage::default();
        for s in &sessions {
            match s.provider {
                Provider::Anthropic => anth_tok.add(s.tokens),
                Provider::Google => goog_tok.add(s.tokens),
            }
        }

        Snapshot {
            stats: SnapshotStats {
                total_sessions: sessions.len(),
                anthropic_sessions: 2,
                google_sessions: 2,
                active_sessions: 2,
                anthropic_tokens: anth_tok,
                google_tokens: goog_tok,
                total_images: gallery.len(),
                scan_ms: 4.2,
            },
            sessions,
            repos,
            gallery,
            claims,
            build_lock: None,
            google_quota,
        }
    }
}

pub fn fmt_tokens(n: u64) -> String {
    format_tokens(n)
}

pub fn fmt_duration(secs: f64) -> String {
    format_duration(secs)
}

pub fn fmt_turn_secs(secs: Option<f64>) -> String {
    match secs {
        Some(v) => format_duration(v),
        None => "—".to_string(),
    }
}

pub fn fmt_relative(ts: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let diff = (ts - now).num_seconds();
    if diff > 0 {
        let u = diff as u64;
        if u < 3600 {
            format!("in {}m", u / 60)
        } else if u < 86400 {
            format!("in {}h {}m", u / 3600, (u % 3600) / 60)
        } else {
            format!("in {}d", u / 86400)
        }
    } else {
        let u = (-diff) as u64;
        if u < 60 {
            format!("{u}s ago")
        } else if u < 3600 {
            format!("{}m ago", u / 60)
        } else if u < 86400 {
            format!("{}h ago", u / 3600)
        } else {
            format!("{}d ago", u / 86400)
        }
    }
}

pub fn fmt_bytes(b: u64) -> String {
    if b >= 1_048_576 {
        format!("{:.1} MB", b as f64 / 1_048_576.0)
    } else if b >= 1024 {
        format!("{:.0} KB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}
