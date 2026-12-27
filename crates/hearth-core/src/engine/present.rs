use super::HearthEngine;
use crate::model::{
    format_duration, format_tokens, Provider, SessionRecord, SessionStatus, TokenUsage,
    WorkspaceSnapshot,
};
use crate::snapshot::build_snapshot;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Instant;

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
        match self.id.char_indices().nth(8) {
            Some((end, _)) => &self.id[..end],
            None => &self.id,
        }
    }

    pub(super) fn to_record(&self) -> SessionRecord {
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
            work: Default::default(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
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

impl HearthEngine {
    pub fn snapshot(&self, include_quota: bool) -> Snapshot {
        let t0 = Instant::now();
        let mut quota_err = None;
        if include_quota {
            quota_err = crate::provider_limits::refresh_all(&self.paths.raw).agy.and_then(Result::err);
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

    pub(crate) fn present(&self, ws: &WorkspaceSnapshot, scan_ms: f64, quota_err: Option<String>) -> Snapshot {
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
                repo_name: "harbour".to_string(),
                session_id: format!("agy-demo-{i:04}"),
            })
            .collect();

        let sessions = vec![
            Session {
                id: "e9d04e41-harbour-claude".into(),
                provider: Provider::Anthropic,
                model: "Claude Opus 5.5".into(),
                title: "Add sea fog and swaying reeds to the pier".into(),
                repo_name: "harbour".into(),
                repo_root: Some(PathBuf::from(r"D:\code\harbour")),
                cwd: Some(PathBuf::from(r"D:\code\harbour")),
                branch: Some("master".into()),
                status: SessionStatus::Answering,
                last_role: "assistant".into(),
                last_message: "The reeds cost 0.05 ms at 1600x900; updating the normals of the far ones.".into(),
                updated_at: now - Duration::seconds(6),
                last_turn_secs: Some(11.4),
                active_secs: 420.0,
                turn_count: 14,
                tokens: TokenUsage { input: 24_000, output: 6_200, thinking: 0, cache_read: 94_000, cache_creation: 3_200 },
                artifacts: Vec::new(),
            },
            Session {
                id: "b5bd2028-harbour-agy".into(),
                provider: Provider::Google,
                model: "Gemini 4 Neon (High) + Nano Banana".into(),
                title: "Textures for the quay and the fish market".into(),
                repo_name: "harbour".into(),
                repo_root: Some(PathBuf::from(r"D:\code\harbour")),
                cwd: Some(PathBuf::from(r"D:\code\harbour")),
                branch: Some("master".into()),
                status: SessionStatus::ToolUse("image-generator".into()),
                last_role: "tool".into(),
                last_message: "Generated seamless cobblestone and weathered plaster textures.".into(),
                updated_at: now - Duration::seconds(18),
                last_turn_secs: Some(8.2),
                active_secs: 285.0,
                turn_count: 9,
                tokens: TokenUsage { input: 16_400, output: 3_800, thinking: 2_100, cache_read: 41_000, cache_creation: 0 },
                artifacts: gallery.clone(),
            },
            Session {
                id: "196702e1-lantern-claude".into(),
                provider: Provider::Anthropic,
                model: "Claude Opus 5.5".into(),
                title: "Softer light at dusk, without banding".into(),
                repo_name: "lantern".into(),
                repo_root: Some(PathBuf::from(r"D:\code\lantern")),
                cwd: Some(PathBuf::from(r"D:\code\lantern")),
                branch: Some("main".into()),
                status: SessionStatus::Idle,
                last_role: "assistant".into(),
                last_message: "The new sky and its dither are in, and every test passes.".into(),
                updated_at: now - Duration::minutes(4),
                last_turn_secs: Some(19.6),
                active_secs: 840.0,
                turn_count: 22,
                tokens: TokenUsage { input: 42_000, output: 11_500, thinking: 0, cache_read: 160_000, cache_creation: 4_100 },
                artifacts: Vec::new(),
            },
            Session {
                id: "8c6ef30f-meadow-agy".into(),
                provider: Provider::Google,
                model: "Gemini 4 Neon (High)".into(),
                title: "Make the plant search faster (205 ms -> 151 ms)".into(),
                repo_name: "meadow".into(),
                repo_root: Some(PathBuf::from(r"D:\code\meadow")),
                cwd: Some(PathBuf::from(r"D:\code\meadow")),
                branch: Some("main".into()),
                status: SessionStatus::Idle,
                last_role: "assistant".into(),
                last_message: "The slowest searches take 151 ms now, and the results are the same.".into(),
                updated_at: now - Duration::minutes(12),
                last_turn_secs: Some(14.1),
                active_secs: 610.0,
                turn_count: 16,
                tokens: TokenUsage { input: 31_000, output: 7_400, thinking: 4_500, cache_read: 88_000, cache_creation: 0 },
                artifacts: Vec::new(),
            },
        ];

        let repos = vec![
            RepoSummary { name: "harbour".into(), anthropic_count: 1, google_count: 1, active_anthropic: 1, active_google: 1, anthropic_tokens: 127_400, google_tokens: 63_300, active_secs: 705.0 },
            RepoSummary { name: "lantern".into(), anthropic_count: 1, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 217_600, google_tokens: 0, active_secs: 840.0 },
            RepoSummary { name: "meadow".into(), anthropic_count: 0, google_count: 1, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 130_900, active_secs: 610.0 },
            RepoSummary { name: "orchard".into(), anthropic_count: 0, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 0, active_secs: 0.0 },
            RepoSummary { name: "willow".into(), anthropic_count: 0, google_count: 0, active_anthropic: 0, active_google: 0, anthropic_tokens: 0, google_tokens: 0, active_secs: 0.0 },
        ];

        let claims = vec![
            ActiveClaim {
                repo: "harbour".into(),
                area: "crates/world/reeds".into(),
                provider: Provider::Anthropic,
                purpose: "Reeds in the wind".into(),
                claimed_at: now - Duration::minutes(14),
            },
            ActiveClaim {
                repo: "harbour".into(),
                area: "assets/quay".into(),
                provider: Provider::Google,
                purpose: "Cobblestone and plaster textures".into(),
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
                _ => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_shows_invented_projects_only() {
        let snap = HearthEngine::demo_snapshot(vec![PathBuf::from("quay.png")]);
        let repos: Vec<&str> = snap.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(repos, ["harbour", "lantern", "meadow", "orchard", "willow"]);
        assert!(snap.sessions.iter().all(|s| repos.contains(&s.repo_name.as_str())));
        assert!(snap.gallery.iter().all(|a| repos.contains(&a.repo_name.as_str())));
        assert!(snap.claims.iter().all(|c| repos.contains(&c.repo.as_str())));
    }
}
