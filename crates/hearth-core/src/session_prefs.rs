//! A session's own model, effort and mode (hearth.db `session_run_prefs`), so each session keeps the choice made
//! beside its composer. A session with no saved choice runs with its provider's defaults from settings.

use crate::config::ProviderConfig;
use crate::db::HearthDb;
use crate::model_catalog::ModelOption;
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
    .map_err(|e| format!("sqlite migrate session_run_prefs: {e}"))?;
    // The model the session was on when the choice was made. Fails when the column is there already.
    let _ = conn.execute("ALTER TABLE session_run_prefs ADD COLUMN over_model TEXT", []);
    Ok(())
}

/// Whether the model `chosen` (an id, or an alias such as "opus") is the one a transcript names as `runs`.
fn is_same_model(chosen: &str, runs: &str, listed: &[ModelOption]) -> bool {
    chosen == runs || listed.iter().any(|m| m.id == chosen && m.resolved.as_deref() == Some(runs))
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

    /// The choice saved for a session, with the model it runs now (`runs`, as its transcript names it) once it has
    /// moved on: a chosen model holds until the session has used it or gone to another one, in another app say.
    pub fn session_run_prefs_now(&self, session_id: &str, runs: Option<&str>, listed: &[ModelOption]) -> Result<Option<RunChoice>, String> {
        let Some(mut saved) = self.session_run_prefs(session_id)? else { return Ok(None) };
        let (Some(chosen), Some(runs)) = (saved.model.as_deref(), runs) else { return Ok(Some(saved)) };
        let over: Option<String> = self
            .conn
            .query_row("SELECT over_model FROM session_run_prefs WHERE session_id = ?1", params![session_id.trim()], |r| r.get(0))
            .map_err(|e| format!("load session run prefs: {e}"))?;
        if is_same_model(chosen, runs, listed) {
            if over.is_some() {
                // Used now: going back to the model before it is a move like any other. A read-only database says no.
                let _ = self.conn.execute("UPDATE session_run_prefs SET over_model = NULL WHERE session_id = ?1", params![session_id.trim()]);
            }
        } else if over.as_deref() != Some(runs) {
            saved.model = Some(runs.to_string());
        }
        Ok(Some(saved))
    }

    /// The choice a session runs with: its saved one, else `defaults` (the provider's, from settings).
    pub fn session_run_choice(&self, session_id: &str, defaults: RunChoice) -> RunChoice {
        RunChoice::saved_or(self.session_run_prefs(session_id).ok().flatten(), defaults)
    }

    /// Saves (or replaces) a session's choice.
    pub fn save_session_run_prefs(&self, session_id: &str, choice: &RunChoice, now: DateTime<Utc>) -> Result<(), String> {
        self.save_session_run_prefs_over(session_id, choice, None, now)
    }

    /// Saves (or replaces) the choice made while the session ran `over`, which it keeps running until its next turn.
    pub fn save_session_run_prefs_over(&self, session_id: &str, choice: &RunChoice, over: Option<&str>, now: DateTime<Utc>) -> Result<(), String> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err("a run choice needs the session's id".into());
        }
        self.conn
            .execute(
                "INSERT INTO session_run_prefs (session_id, model, effort, mode, updated_at, over_model)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(session_id) DO UPDATE SET
                   model = excluded.model,
                   effort = excluded.effort,
                   mode = excluded.mode,
                   updated_at = excluded.updated_at,
                   over_model = excluded.over_model",
                params![
                    session_id,
                    choice.model.as_deref().and_then(non_blank),
                    choice.effort.as_deref().and_then(non_blank),
                    choice.mode.db_text(),
                    now.to_rfc3339(),
                    over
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

    #[test]
    fn a_chosen_model_holds_until_the_session_uses_it_or_moves_on() {
        let dir = TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        let alias = [ModelOption { resolved: Some("m-2".into()), ..ModelOption::new("newest", "Newest") }];
        let now = |runs: Option<&str>| db.session_run_prefs_now("s", runs, &alias).unwrap().unwrap().model.unwrap();
        db.save_session_run_prefs_over("s", &choice("newest", "high", RunMode::Default), Some("m-1"), Utc::now()).unwrap();
        assert_eq!(now(None), "newest", "no model in the transcript");
        assert_eq!(now(Some("m-1")), "newest", "chosen, and no turn since");
        assert_eq!(now(Some("m-3")), "m-3", "moved on in another app");
        assert_eq!(now(Some("m-2")), "newest", "used: the alias is that model");
        assert_eq!(now(Some("m-1")), "m-1", "gone back after using it");
        db.save_session_run_prefs("s", &choice("m-1", "high", RunMode::Plan), Utc::now()).unwrap();
        assert_eq!(now(Some("m-2")), "m-2", "a choice saved before this was kept");
        assert_eq!(db.session_run_prefs_now("s", Some("m-2"), &alias).unwrap().unwrap().mode, RunMode::Plan);
        assert_eq!(db.session_run_prefs_now("other", Some("m-2"), &alias).unwrap(), None);
    }
}
