use crate::model::{GalleryImage, LedgerRun, Provider, SessionRecord};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::path::PathBuf;

/// Collect generated/referenced PNG images (Nano Banana outputs, lookdev renders, etc.)
/// across all discovered sessions and Hearth ledger runs, deduplicated and sorted newest first.
pub fn collect_gallery(sessions: &[SessionRecord], runs: &[LedgerRun]) -> Vec<GalleryImage> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<GalleryImage> = Vec::new();

    for s in sessions {
        for p in &s.images {
            push_if_exists(
                p,
                &s.repo,
                s.provider,
                &s.id,
                &s.title,
                &mut seen,
                &mut out,
            );
        }
    }

    for r in runs {
        for p in &r.images {
            push_if_exists(
                p,
                &r.repo,
                r.provider,
                &r.session_id,
                &r.prompt,
                &mut seen,
                &mut out,
            );
        }
    }

    out.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
    out
}

/// Where a snapshot's gallery comes from: a full collection (it checks every image path), or the last gallery with
/// only the changed sessions' images collected again (serve's per-file refresh).
pub enum GallerySource {
    Collect,
    Reuse { previous: Vec<GalleryImage>, changed: Vec<String> },
}

impl GallerySource {
    pub fn resolve(self, sessions: &[SessionRecord], runs: &[LedgerRun]) -> Vec<GalleryImage> {
        match self {
            GallerySource::Collect => collect_gallery(sessions, runs),
            GallerySource::Reuse { previous, changed } => {
                let mut kept: Vec<GalleryImage> =
                    previous.into_iter().filter(|g| !changed.contains(&g.session_id)).collect();
                let moved: Vec<SessionRecord> = sessions.iter().filter(|s| changed.contains(&s.id)).cloned().collect();
                for g in collect_gallery(&moved, &[]) {
                    if !kept.iter().any(|k| k.path == g.path) {
                        kept.push(g);
                    }
                }
                kept
            }
        }
    }
}

fn push_if_exists(
    path: &PathBuf,
    repo: &str,
    provider: Provider,
    session_id: &str,
    prompt: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<GalleryImage>,
) {
    if !path.is_file() {
        return;
    }
    let key = path.to_string_lossy().to_ascii_lowercase();
    if !seen.insert(key) {
        return;
    }
    let modified_at = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Utc>::from);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image.png")
        .to_string();

    out.push(GalleryImage {
        path: path.clone(),
        name,
        repo: repo.to_string(),
        provider,
        session_id: session_id.to_string(),
        prompt: prompt.to_string(),
        modified_at,
    });
}
