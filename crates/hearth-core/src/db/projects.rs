//! The projects the index knows, with how much work each holds: what the desktop's project picker lists.

use super::HearthDb;
use chrono::{DateTime, Utc};
use std::path::PathBuf;

/// A project as the index has it. Subagents are left out of the count: a person counts their conversations.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRow {
    pub name: String,
    pub path: Option<PathBuf>,
    pub sessions: usize,
    pub last: Option<DateTime<Utc>>,
}

impl HearthDb {
    /// Every project with a session, newest work first. The lists hold only recent sessions, so this counts the table.
    pub fn project_rows(&self) -> Result<Vec<ProjectRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.repo_name, r.path, COUNT(*), MAX(s.updated_at) AS last
                 FROM sessions s LEFT JOIN repos r ON r.name = s.repo_name
                 WHERE s.is_subagent = 0
                 GROUP BY s.repo_name
                 ORDER BY last DESC, s.repo_name",
            )
            .map_err(|e| format!("query projects: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ProjectRow {
                    name: row.get(0)?,
                    path: row.get::<_, Option<String>>(1)?.map(PathBuf::from),
                    sessions: row.get::<_, i64>(2)?.max(0) as usize,
                    last: row
                        .get::<_, Option<String>>(3)?
                        .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
                        .map(|t| t.with_timezone(&Utc)),
                })
            })
            .map_err(|e| format!("map projects: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("read projects: {e}"))
    }
}
