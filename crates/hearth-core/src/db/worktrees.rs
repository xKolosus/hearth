//! SQLite persistence for tracked Hearth git worktrees (`worktrees` table in `hearth.db`).

use super::{parse_provider, provider_to_str, HearthDb};
use crate::model::Provider;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeStatus {
    Active,
    Orphaned,
    Cleaned,
}

impl WorktreeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            WorktreeStatus::Active => "active",
            WorktreeStatus::Orphaned => "orphaned",
            WorktreeStatus::Cleaned => "cleaned",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "orphaned" => WorktreeStatus::Orphaned,
            "cleaned" => WorktreeStatus::Cleaned,
            _ => WorktreeStatus::Active,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedWorktree {
    pub path: PathBuf,
    pub repo_name: String,
    pub repo_root: PathBuf,
    pub branch: String,
    pub slug: String,
    pub session_id: Option<String>,
    pub provider: Option<Provider>,
    pub status: WorktreeStatus,
    pub created_at: DateTime<Utc>,
    pub cleaned_at: Option<DateTime<Utc>>,
}

fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        raw
    } else {
        trimmed.to_string()
    }
}

fn parse_rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

fn row_to_worktree(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackedWorktree> {
    let path = PathBuf::from(row.get::<_, String>(0)?);
    let repo_name: String = row.get(1)?;
    let repo_root = PathBuf::from(row.get::<_, String>(2)?);
    let branch: String = row.get(3)?;
    let slug: String = row.get(4)?;
    let session_id: Option<String> = row.get(5)?;
    let provider = row
        .get::<_, Option<String>>(6)?
        .as_deref()
        .map(parse_provider);
    let status = WorktreeStatus::from_str(&row.get::<_, String>(7)?);
    let created_at = row
        .get::<_, String>(8)
        .ok()
        .and_then(|s| parse_rfc3339(&s))
        .unwrap_or_else(Utc::now);
    let cleaned_at = row
        .get::<_, Option<String>>(9)?
        .as_deref()
        .and_then(parse_rfc3339);

    Ok(TrackedWorktree {
        path,
        repo_name,
        repo_root,
        branch,
        slug,
        session_id,
        provider,
        status,
        created_at,
        cleaned_at,
    })
}

impl HearthDb {
    /// Registers or updates a tracked worktree keyed by normalized `path`.
    pub fn register_worktree(&self, wt: &TrackedWorktree) -> Result<(), String> {
        let norm_path = normalize_path(&wt.path);
        let norm_root = normalize_path(&wt.repo_root);
        let provider = wt.provider.map(provider_to_str);
        let status = wt.status.as_str();
        let created_at = wt.created_at.to_rfc3339();
        let cleaned_at = wt.cleaned_at.map(|d| d.to_rfc3339());

        self.conn
            .execute(
                "INSERT INTO worktrees (
                     path, repo_name, repo_root, branch, slug, session_id, provider, status, created_at, cleaned_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(path) DO UPDATE SET
                     repo_name = excluded.repo_name,
                     repo_root = excluded.repo_root,
                     branch = excluded.branch,
                     slug = excluded.slug,
                     session_id = COALESCE(excluded.session_id, worktrees.session_id),
                     provider = COALESCE(excluded.provider, worktrees.provider),
                     status = excluded.status,
                     created_at = excluded.created_at,
                     cleaned_at = excluded.cleaned_at",
                params![
                    norm_path,
                    wt.repo_name,
                    norm_root,
                    wt.branch,
                    wt.slug,
                    wt.session_id,
                    provider,
                    status,
                    created_at,
                    cleaned_at,
                ],
            )
            .map_err(|e| format!("register worktree {}: {e}", wt.path.display()))?;
        Ok(())
    }

    /// Associates a Hearth session id with a tracked worktree path.
    pub fn attach_worktree_session(&self, path: &Path, session_id: &str) -> Result<(), String> {
        let norm_path = normalize_path(path);
        self.conn
            .execute(
                "UPDATE worktrees SET session_id = ?2 WHERE path = ?1",
                params![norm_path, session_id],
            )
            .map_err(|e| format!("attach worktree session {}: {e}", path.display()))?;
        Ok(())
    }

    /// Lists tracked worktrees ordered newest-first; set `active_only` to filter to `active`.
    pub fn list_tracked_worktrees(&self, active_only: bool) -> Result<Vec<TrackedWorktree>, String> {
        let sql = if active_only {
            "SELECT path, repo_name, repo_root, branch, slug, session_id, provider, status, created_at, cleaned_at
             FROM worktrees
             WHERE status = 'active'
             ORDER BY created_at DESC"
        } else {
            "SELECT path, repo_name, repo_root, branch, slug, session_id, provider, status, created_at, cleaned_at
             FROM worktrees
             ORDER BY created_at DESC"
        };
        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| format!("prepare list_tracked_worktrees: {e}"))?;
        let rows = stmt
            .query_map([], row_to_worktree)
            .map_err(|e| format!("query list_tracked_worktrees: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("decode worktree row: {e}"))?);
        }
        Ok(out)
    }

    /// Finds a single tracked worktree by normalized `path`.
    pub fn find_worktree_by_path(&self, path: &Path) -> Result<Option<TrackedWorktree>, String> {
        let norm_path = normalize_path(path);
        self.conn
            .query_row(
                "SELECT path, repo_name, repo_root, branch, slug, session_id, provider, status, created_at, cleaned_at
                 FROM worktrees
                 WHERE path = ?1",
                params![norm_path],
                row_to_worktree,
            )
            .optional()
            .map_err(|e| format!("find worktree {}: {e}", path.display()))
    }

    /// Updates a tracked worktree's status, setting `cleaned_at` to now when marked `Cleaned`.
    pub fn mark_worktree_status(&self, path: &Path, status: WorktreeStatus) -> Result<(), String> {
        let norm_path = normalize_path(path);
        let status_str = status.as_str();
        let cleaned_at = (status == WorktreeStatus::Cleaned).then(|| Utc::now().to_rfc3339());
        self.conn
            .execute(
                "UPDATE worktrees
                 SET status = ?2,
                     cleaned_at = CASE WHEN ?2 = 'cleaned' THEN ?3 ELSE cleaned_at END
                 WHERE path = ?1",
                params![norm_path, status_str, cleaned_at],
            )
            .map_err(|e| format!("mark worktree status {}: {e}", path.display()))?;
        Ok(())
    }

    /// Marks any `Active` tracked worktrees whose directory no longer exists as `Orphaned`.
    /// Returns the number of rows updated.
    pub fn reconcile_worktrees(&self) -> Result<usize, String> {
        let active = self.list_tracked_worktrees(true)?;
        let mut orphaned = 0usize;
        for wt in active {
            if !wt.path.exists() {
                self.mark_worktree_status(&wt.path, WorktreeStatus::Orphaned)?;
                orphaned += 1;
            }
        }
        Ok(orphaned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn open_temp_db() -> (TempDir, HearthDb) {
        let tmp = TempDir::new().expect("tempdir");
        let db = HearthDb::open_path(&tmp.path().join("hearth.db")).expect("open db");
        (tmp, db)
    }

    fn sample_wt(path: PathBuf, repo_root: PathBuf, slug: &str) -> TrackedWorktree {
        TrackedWorktree {
            path,
            repo_name: "hearth".into(),
            repo_root,
            branch: format!("hearth/{slug}"),
            slug: slug.into(),
            session_id: None,
            provider: Some(Provider::Anthropic),
            status: WorktreeStatus::Active,
            created_at: Utc::now(),
            cleaned_at: None,
        }
    }

    #[test]
    fn status_roundtrip_and_fallback() {
        for status in [
            WorktreeStatus::Active,
            WorktreeStatus::Orphaned,
            WorktreeStatus::Cleaned,
        ] {
            assert_eq!(WorktreeStatus::from_str(status.as_str()), status);
        }
        assert_eq!(WorktreeStatus::from_str("CLEANED"), WorktreeStatus::Cleaned);
        assert_eq!(WorktreeStatus::from_str("unknown"), WorktreeStatus::Active);
    }

    #[test]
    fn register_find_list_attach_and_upsert() {
        let (tmp, db) = open_temp_db();
        let wt_path = tmp.path().join("wt-alpha");
        std::fs::create_dir_all(&wt_path).unwrap();
        let repo_root = tmp.path().join("repo");

        let wt = sample_wt(wt_path.clone(), repo_root.clone(), "alpha");
        db.register_worktree(&wt).unwrap();

        let found = db.find_worktree_by_path(&wt_path).unwrap().expect("found");
        assert_eq!(found.slug, "alpha");
        assert_eq!(found.branch, "hearth/alpha");
        assert_eq!(found.provider, Some(Provider::Anthropic));
        assert_eq!(found.status, WorktreeStatus::Active);
        assert!(found.session_id.is_none());
        assert!(found.cleaned_at.is_none());

        db.attach_worktree_session(&wt_path, "sess-123").unwrap();
        let updated = db.find_worktree_by_path(&wt_path).unwrap().expect("updated");
        assert_eq!(updated.session_id.as_deref(), Some("sess-123"));

        // Re-registering without session_id preserves the attached session_id via COALESCE.
        let mut rereg = sample_wt(wt_path.clone(), repo_root, "alpha");
        rereg.branch = "hearth/alpha-v2".into();
        db.register_worktree(&rereg).unwrap();
        let after = db.find_worktree_by_path(&wt_path).unwrap().expect("after");
        assert_eq!(after.branch, "hearth/alpha-v2");
        assert_eq!(after.session_id.as_deref(), Some("sess-123"));

        assert_eq!(db.list_tracked_worktrees(false).unwrap().len(), 1);
    }

    #[test]
    fn mark_status_sets_cleaned_at_and_filters_active_only() {
        let (tmp, db) = open_temp_db();
        let wt_a = tmp.path().join("wt-a");
        let wt_b = tmp.path().join("wt-b");
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();

        db.register_worktree(&sample_wt(wt_a.clone(), tmp.path().to_path_buf(), "a"))
            .unwrap();
        db.register_worktree(&sample_wt(wt_b.clone(), tmp.path().to_path_buf(), "b"))
            .unwrap();

        db.mark_worktree_status(&wt_a, WorktreeStatus::Cleaned)
            .unwrap();
        let a = db.find_worktree_by_path(&wt_a).unwrap().unwrap();
        assert_eq!(a.status, WorktreeStatus::Cleaned);
        assert!(a.cleaned_at.is_some());

        let active = db.list_tracked_worktrees(true).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].slug, "b");
        assert_eq!(db.list_tracked_worktrees(false).unwrap().len(), 2);
    }

    #[test]
    fn reconcile_marks_missing_active_worktrees_orphaned() {
        let (tmp, db) = open_temp_db();
        let present = tmp.path().join("present");
        let missing = tmp.path().join("missing");
        std::fs::create_dir_all(&present).unwrap();

        db.register_worktree(&sample_wt(present.clone(), tmp.path().to_path_buf(), "present"))
            .unwrap();
        db.register_worktree(&sample_wt(missing.clone(), tmp.path().to_path_buf(), "missing"))
            .unwrap();

        let count = db.reconcile_worktrees().unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            db.find_worktree_by_path(&present).unwrap().unwrap().status,
            WorktreeStatus::Active
        );
        assert_eq!(
            db.find_worktree_by_path(&missing).unwrap().unwrap().status,
            WorktreeStatus::Orphaned
        );

        // Second reconcile is idempotent.
        assert_eq!(db.reconcile_worktrees().unwrap(), 0);
    }

    #[test]
    fn normalizes_separators_and_trailing_slashes() {
        assert_eq!(
            normalize_path(Path::new(r"C:\Users\me\.hearth\worktrees\demo\")),
            "C:/Users/me/.hearth/worktrees/demo"
        );
        assert_eq!(
            normalize_path(Path::new("C:/Users/me/.hearth/worktrees/demo///")),
            "C:/Users/me/.hearth/worktrees/demo"
        );
    }
}
