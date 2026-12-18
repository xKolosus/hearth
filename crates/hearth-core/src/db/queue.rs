use super::{parse_provider, provider_to_str, HearthDb};
use crate::model::{PersistedQueuedMessage, Provider};
use chrono::{DateTime, Utc};
use rusqlite::params;
use std::path::{Path, PathBuf};

impl HearthDb {
    // -------------------------------------------------------------------------
    // Persisted Message Queue (survives restarts for both Antigravity & Claude)
    // -------------------------------------------------------------------------
    pub fn list_queued_messages(&self) -> Vec<PersistedQueuedMessage> {
        let mut out = Vec::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, provider, session_id, repo_name, cwd, prompt, attachments_json, created_at
             FROM queued_messages
             ORDER BY id ASC",
        ) else {
            return out;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            let prov = parse_provider(&row.get::<_, String>(1)?);
            let cwd = row.get::<_, Option<String>>(4)?.map(PathBuf::from);
            let att_json: String = row.get(6)?;
            let attachments: Vec<PathBuf> =
                serde_json::from_str(&att_json).unwrap_or_default();
            let created_at = row
                .get::<_, String>(7)
                .ok()
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(Utc::now);
            Ok(PersistedQueuedMessage {
                id: row.get(0)?,
                provider: prov,
                session_id: row.get(2)?,
                repo: row.get(3)?,
                cwd,
                prompt: row.get(5)?,
                attachments,
                created_at,
            })
        }) else {
            return out;
        };
        for item in rows.flatten() {
            out.push(item);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_message(
        &self,
        provider: Provider,
        session_id: Option<&str>,
        repo: &str,
        cwd: Option<&Path>,
        prompt: &str,
        attachments: &[PathBuf],
    ) -> Result<PersistedQueuedMessage, String> {
        let now = Utc::now();
        let cwd_str = cwd.map(|p| p.to_string_lossy().to_string());
        let att_json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".into());
        self.conn
            .execute(
                "INSERT INTO queued_messages (provider, session_id, repo_name, cwd, prompt, attachments_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    provider_to_str(provider),
                    session_id,
                    repo,
                    cwd_str,
                    prompt,
                    att_json,
                    now.to_rfc3339()
                ],
            )
            .map_err(|e| format!("enqueue_message: {e}"))?;
        let id = self.conn.last_insert_rowid();
        Ok(PersistedQueuedMessage {
            id,
            provider,
            session_id: session_id.map(String::from),
            repo: repo.to_string(),
            cwd: cwd.map(Path::to_path_buf),
            prompt: prompt.to_string(),
            attachments: attachments.to_vec(),
            created_at: now,
        })
    }

    pub fn delete_queued_message(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM queued_messages WHERE id = ?1", params![id])
            .map_err(|e| format!("delete_queued_message: {e}"))?;
        Ok(())
    }
}
