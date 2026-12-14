//! A session's own model, effort and mode (hearth.db `session_run_prefs`), so each session keeps the choice made
//! beside its composer. A session with no saved choice runs with its provider's defaults from settings.

use crate::config::ProviderConfig;
use crate::db::HearthDb;
use crate::run_mode::RunMode;
use crate::runner::RunRequest;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

/// Additive to v2: a new table only, every statement idempotent.
pub(crate) fn migrate_v2(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_run_prefs (
             session_id TEXT PRIMARY KEY,
             model TEXT,
             effort TEXT,
             mode TEXT NOT NULL DEFAULT 'default',
             updated_at TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("sqlite migrate session_run_prefs: {e}"))
}

/// What a turn is sent with. A `None` model or effort means the CLI's own default (no flag at all).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunChoice {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: RunMode,
}

impl RunChoice {
    /// The provider's defaults from settings; a blank setting means the CLI's own default.
    pub fn from_settings(cfg: &ProviderConfig) -> RunChoice {
        RunChoice {
            model: non_blank(&cfg.default_model),
            effort: non_blank(&cfg.default_effort),
            mode: RunMode::Default,
        }
    }

    /// The choice a request was built with.
    pub fn of_request(req: &RunRequest) -> RunChoice {
        RunChoice {
            model: req.model.as_deref().and_then(non_blank),
            effort: req.effort.as_deref().and_then(non_blank),
            mode: req.mode,
        }
    }

    /// A saved choice, with any part it left blank taken from `defaults`; no saved choice is just the defaults.
    pub fn saved_or(saved: Option<RunChoice>, defaults: RunChoice) -> RunChoice {
        match saved {
            None => defaults,
            Some(s) => RunChoice {
                model: s.model.or(defaults.model),
                effort: s.effort.or(defaults.effort),
                mode: s.mode,
            },
        }
    }
}

fn non_blank(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

impl HearthDb {
    /// The choice saved for a session, if any.
    pub fn session_run_prefs(&self, session_id: &str) -> Result<Option<RunChoice>, String> {
        self.conn
            .query_row(
                "SELECT model, effort, mode FROM session_run_prefs WHERE session_id = ?1",
                params![session_id.trim()],
                |r| {
                    let model: Option<String> = r.get(0)?;
                    let effort: Option<String> = r.get(1)?;
                    let mode: String = r.get(2)?;
                    Ok(RunChoice {
                        model: model.as_deref().and_then(non_blank),
                        effort: effort.as_deref().and_then(non_blank),
                        // A mode this build does not know runs as the default, never as something looser.
                        mode: RunMode::from_db_text(&mode).unwrap_or_default(),
                    })
                },
            )
            .optional()
            .map_err(|e| format!("load session run prefs: {e}"))
    }

    /// The choice a session runs with: its saved one, else `defaults` (the provider's, from settings).
    pub fn session_run_choice(&self, session_id: &str, defaults: RunChoice) -> RunChoice {
        RunChoice::saved_or(self.session_run_prefs(session_id).ok().flatten(), defaults)
    }

    /// Saves (or replaces) a session's choice.
    pub fn save_session_run_prefs(
        &self,
        session_id: &str,
        choice: &RunChoice,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err("a run choice needs the session's id".into());
        }
        self.conn
            .execute(
                "INSERT INTO session_run_prefs (session_id, model, effort, mode, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id) DO UPDATE SET
                   model = excluded.model,
                   effort = excluded.effort,
                   mode = excluded.mode,
                   updated_at = excluded.updated_at",
                params![
                    session_id,
                    choice.model.as_deref().and_then(non_blank),
                    choice.effort.as_deref().and_then(non_blank),
                    choice.mode.db_text(),
                    now.to_rfc3339()
                ],
            )
            .map_err(|e| format!("save session run prefs: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;
    use tempfile::TempDir;

    fn settings(model: &str, effort: &str) -> ProviderConfig {
        ProviderConfig {
            enabled: true,
            binary_path: "claude".into(),
            default_model: model.into(),
            default_effort: effort.into(),
            skip_permissions_headless: false,
        }
    }

    fn choice(model: &str, effort: &str, mode: RunMode) -> RunChoice {
        RunChoice { model: Some(model.into()), effort: Some(effort.into()), mode }
    }

    fn open() -> (TempDir, HearthDb) {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn a_saved_choice_loads_back_and_a_new_save_replaces_it() {
        let (_dir, db) = open();
        let now = Utc::now();
        db.save_session_run_prefs("s-1", &choice("sonnet", "low", RunMode::Plan), now).unwrap();
        assert_eq!(db.session_run_prefs("s-1").unwrap(), Some(choice("sonnet", "low", RunMode::Plan)));

        db.save_session_run_prefs("s-1", &choice("opus", "max", RunMode::Default), now).unwrap();
        assert_eq!(db.session_run_prefs("s-1").unwrap(), Some(choice("opus", "max", RunMode::Default)));
        assert_eq!(db.session_run_prefs("s-2").unwrap(), None, "other sessions are untouched");
    }

    #[test]
    fn a_session_without_a_saved_choice_runs_with_the_settings_defaults() {
        let (_dir, db) = open();
        let defaults = RunChoice::from_settings(&settings(" claude-opus-5-5 ", "high"));
        assert_eq!(defaults, choice("claude-opus-5-5", "high", RunMode::Default));
        assert_eq!(db.session_run_choice("never-saved", defaults.clone()), defaults);
    }

    #[test]
    fn blank_parts_of_a_saved_choice_fall_back_to_the_defaults() {
        let (_dir, db) = open();
        let saved = RunChoice { model: None, effort: Some("  ".into()), mode: RunMode::Plan };
        db.save_session_run_prefs("s-1", &saved, Utc::now()).unwrap();
        let defaults = choice("opus", "high", RunMode::Default);
        assert_eq!(db.session_run_choice("s-1", defaults), choice("opus", "high", RunMode::Plan));
    }

    #[test]
    fn blank_settings_mean_the_clis_own_default() {
        let defaults = RunChoice::from_settings(&settings("", "  "));
        assert_eq!(defaults, RunChoice::default());
    }

    #[test]
    fn a_choice_needs_a_session_id() {
        let (_dir, db) = open();
        assert!(db.save_session_run_prefs("  ", &RunChoice::default(), Utc::now()).is_err());
    }

    #[test]
    fn an_unknown_saved_mode_runs_as_the_default() {
        let (_dir, db) = open();
        db.conn
            .execute(
                "INSERT INTO session_run_prefs (session_id, model, effort, mode, updated_at)
                 VALUES ('s-1', 'opus', 'high', 'bypassPermissions', '2026-12-14T00:00:00Z')",
                [],
            )
            .unwrap();
        assert_eq!(db.session_run_prefs("s-1").unwrap().unwrap().mode, RunMode::Default);
    }

    #[test]
    fn a_requests_choice_is_what_it_was_built_with() {
        let req = RunRequest {
            provider: Provider::Google,
            session_id: None,
            repo: "hearth".into(),
            cwd: None,
            model: Some("gemini-4-neon-high".into()),
            effort: Some(String::new()),
            mode: RunMode::Plan,
            tag: None,
            prompt: "hi".into(),
            skip_permissions: false,
            handoff_from: None,
        };
        assert_eq!(
            RunChoice::of_request(&req),
            RunChoice { model: Some("gemini-4-neon-high".into()), effort: None, mode: RunMode::Plan }
        );
    }
}
