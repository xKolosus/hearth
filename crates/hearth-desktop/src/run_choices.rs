//! Where each send's model, effort and mode come from. A known session runs with its saved choice (hearth.db), or
//! its provider's defaults from settings. A new session starts with the picker's choice when the picker shows its
//! provider; that choice is held under the run until the CLI names the session, then saved under its id.

use crate::runs::RunKey;
use chrono::Utc;
use hearth_core::{split_effort, HearthConfig, HearthDb, ModelOption, Provider, RunChoice, RunMode, SessionRecord};
use std::collections::HashMap;

/// What the run picker is choosing for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerTarget {
    /// A session that exists: its choice is saved as soon as it changes.
    Session { provider: Provider, session_id: String },
    /// The next new session of a provider, which has no id to save under yet.
    NewSession(Provider),
}

impl PickerTarget {
    /// The selected session, or else a new session of `composer_provider` (also used when switching providers
    /// mid-session so pending edits do not overwrite the current session's saved choice before Send).
    pub fn for_composer(selected: Option<&SessionRecord>, composer_provider: Provider) -> PickerTarget {
        match selected {
            Some(s) if s.provider == composer_provider => PickerTarget::Session { provider: s.provider, session_id: s.id.clone() },
            _ => PickerTarget::NewSession(composer_provider),
        }
    }

    /// Whether this is the target [`PickerTarget::for_composer`] would give, without building one (it runs after
    /// every frame, so it must not allocate).
    pub fn is_for_composer(&self, selected: Option<&SessionRecord>, composer_provider: Provider) -> bool {
        match (self, selected) {
            (PickerTarget::Session { provider, session_id }, Some(s)) => {
                *provider == s.provider && *provider == composer_provider && *session_id == s.id
            }
            (PickerTarget::NewSession(provider), None) => *provider == composer_provider,
            (PickerTarget::NewSession(provider), Some(s)) => s.provider != composer_provider && *provider == composer_provider,
            _ => false,
        }
    }

    pub fn provider(&self) -> Provider {
        match self {
            PickerTarget::Session { provider, .. } => *provider,
            PickerTarget::NewSession(provider) => *provider,
        }
    }
}

#[derive(Default)]
pub struct RunChoices {
    /// Picker edits made while no session was selected, per provider, for the next new session.
    drafts: HashMap<Provider, RunChoice>,
    /// New sessions' choices, by the fresh key their run started under, until the CLI names the session.
    fresh: HashMap<RunKey, RunChoice>,
}

impl RunChoices {
    /// The provider's defaults from settings.
    pub fn defaults(config: &HearthConfig, provider: Provider) -> RunChoice {
        RunChoice::from_settings(config.provider(provider))
    }

    /// What the picker shows for `target`. A session with no saved model shows `session_model`, the model its
    /// transcript says it runs (an agy session running Claude shows Claude, not agy's default Gemini), so a
    /// follow-up never switches models without the user picking another.
    pub fn shown_for(
        &self,
        db: Option<&HearthDb>,
        config: &HearthConfig,
        target: &PickerTarget,
        session_model: Option<String>,
        listed: &[ModelOption],
    ) -> RunChoice {
        match target {
            PickerTarget::Session { provider, session_id } => session_choice(db, config, *provider, session_id, session_model, listed),
            PickerTarget::NewSession(provider) => agreeing(self.draft(config, *provider), *provider, listed),
        }
    }

    /// What a send runs with. `session_id` is `None` for a new session. `picker` is what the picker shows, if
    /// anything: the user sees it beside the composer, so it wins wherever it applies.
    pub fn choice_for(
        &self,
        db: Option<&HearthDb>,
        config: &HearthConfig,
        provider: Provider,
        session_id: Option<&str>,
        session_model: Option<String>,
        picker: Option<(&PickerTarget, &RunChoice)>,
        listed: &[ModelOption],
    ) -> RunChoice {
        let session_id = session_id.filter(|sid| !sid.is_empty());
        match (session_id, picker) {
            (Some(sid), Some((PickerTarget::Session { session_id: shown, .. }, choice))) if shown == sid => {
                choice.clone()
            }
            // Not on screen (a queued send while another session is selected): exactly what the picker would show.
            (Some(sid), _) => session_choice(db, config, provider, sid, session_model, listed),
            (None, Some((target, choice))) if target.provider() == provider => choice.clone(),
            (None, _) => agreeing(self.draft(config, provider), provider, listed),
        }
    }

    /// Keeps a picker edit: saved at once for a known session, kept as the draft for a new one.
    pub fn edited(&mut self, db: Option<&HearthDb>, target: &PickerTarget, choice: RunChoice, session_model: Option<&str>) -> Result<(), String> {
        match target {
            PickerTarget::Session { session_id, .. } => match db {
                Some(db) => db.save_session_run_prefs_over(session_id, &choice, session_model, Utc::now()),
                None => Err("hearth.db is not open".into()),
            },
            PickerTarget::NewSession(provider) => {
                self.drafts.insert(*provider, choice);
                Ok(())
            }
        }
    }

    /// Holds the choice a new session's run started with, until its id is known. Runs of known sessions are
    /// ignored: their choice is saved already.
    pub fn hold_for_new_session(&mut self, key: RunKey, choice: RunChoice) {
        if matches!(key, RunKey::Fresh(_)) {
            self.fresh.insert(key, choice);
        }
    }

    /// The mode was changed while the new session's first answer was being written.
    pub fn mode_of_new_session(&mut self, key: &RunKey, mode: RunMode) {
        if let Some(choice) = self.fresh.get_mut(key) {
            choice.mode = mode;
        }
    }

    /// A new session's run learned its id: saves the choice it started with under that id. True if one was saved.
    pub fn session_learned(&mut self, db: Option<&HearthDb>, key: &RunKey, session_id: &str) -> Result<bool, String> {
        let Some(choice) = self.fresh.remove(key) else { return Ok(false) };
        match db {
            Some(db) => db.save_session_run_prefs(session_id, &choice, Utc::now()).map(|()| true),
            None => Ok(false),
        }
    }

    /// Lets go of a run's held choice once the run ended (one that never learned its id has nothing to save).
    pub fn release(&mut self, key: &RunKey) {
        self.fresh.remove(key);
    }

    /// The defaults of `provider` were changed in Settings: its next new session follows them, whatever was picked before.
    pub fn follow_defaults(&mut self, config: &HearthConfig, provider: Provider) {
        if let Some(draft) = self.drafts.get_mut(&provider) {
            let mode = draft.mode;
            *draft = RunChoice { mode, ..Self::defaults(config, provider) };
        }
    }

    /// The model picked for each provider's next new session.
    pub fn picked_models(&self) -> HashMap<Provider, String> {
        self.drafts.iter().filter_map(|(p, c)| Some((*p, c.model.clone()?))).collect()
    }

    fn draft(&self, config: &HearthConfig, provider: Provider) -> RunChoice {
        self.drafts.get(&provider).cloned().unwrap_or_else(|| Self::defaults(config, provider))
    }
}

/// A known session's choice, the one rule for what the picker shows and what a send runs with: what the user saved
/// for it, else the model the session itself runs (`session_model`, only when known exactly), else the defaults.
fn session_choice(
    db: Option<&HearthDb>,
    config: &HearthConfig,
    provider: Provider,
    session_id: &str,
    session_model: Option<String>,
    listed: &[ModelOption],
) -> RunChoice {
    let defaults = RunChoices::defaults(config, provider);
    let saved = db.and_then(|db| db.session_run_prefs_now(session_id, session_model.as_deref(), listed).ok().flatten());
    let model = saved.as_ref().and_then(|s| s.model.clone()).or(session_model);
    let mut choice = RunChoice::saved_or(saved, defaults);
    if let Some(m) = model {
        choice.model = Some(m);
    }
    agreeing(choice, provider, listed)
}

/// An agy model's id names its effort level: the effort beside it says the same.
fn agreeing(mut choice: RunChoice, provider: Provider, listed: &[ModelOption]) -> RunChoice {
    let model = choice.model.as_deref().filter(|id| provider == Provider::Google && listed.iter().any(|m| m.id == *id));
    if let Some((_, level)) = model.and_then(split_effort) {
        choice.effort = Some(level.to_string());
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{ActiveRun, Runs};
    use hearth_core::{RunControl, RunEvent, RunMode};
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// A hearth.db of its own in the temp folder, removed when dropped.
    struct TempDb {
        dir: PathBuf,
        db: Option<HearthDb>,
    }

    impl TempDb {
        fn new(name: &str) -> TempDb {
            let dir = std::env::temp_dir().join(format!("hearth_run_choices_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let db = HearthDb::open_path(&dir.join("hearth.db")).unwrap();
            TempDb { dir, db: Some(db) }
        }

        fn db(&self) -> Option<&HearthDb> {
            self.db.as_ref()
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            self.db = None;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn plan_sonnet() -> RunChoice {
        RunChoice { model: Some("sonnet".into()), effort: Some("low".into()), mode: RunMode::Plan }
    }

    #[test]
    fn a_new_sessions_choice_is_kept_once_its_id_is_known() {
        let tmp = TempDb::new("fresh");
        let config = HearthConfig::default();
        let mut choices = RunChoices::default();
        let mut runs = Runs::default();

        let (tx, rx) = mpsc::channel();
        let run = ActiveRun::new(Provider::Anthropic, "hearth".into(), None, RunControl::new());
        let key = runs.start(run, rx);
        choices.hold_for_new_session(key, plan_sonnet());

        tx.send(RunEvent::SessionKnown("new-1".into())).unwrap();
        let drained = runs.drain();
        for (key, sid) in &drained.learned {
            assert!(choices.session_learned(tmp.db(), key, sid).unwrap());
        }

        let target = PickerTarget::Session { provider: Provider::Anthropic, session_id: "new-1".into() };
        assert_eq!(choices.shown_for(tmp.db(), &config, &target, None, &[]), plan_sonnet());
        // Moved to another model since, in another app: that one is shown, with the rest of the choice.
        let moved = choices.shown_for(tmp.db(), &config, &target, Some("opus".into()), &[]);
        assert_eq!(moved, RunChoice { model: Some("opus".into()), ..plan_sonnet() });
        assert_eq!(choices.choice_for(tmp.db(), &config, Provider::Anthropic, Some("new-1"), None, None, &[]), plan_sonnet());
    }

    #[test]
    fn a_known_sessions_run_holds_nothing() {
        let tmp = TempDb::new("known");
        let mut choices = RunChoices::default();
        choices.hold_for_new_session(RunKey::Session("s".into()), plan_sonnet());
        assert!(!choices.session_learned(tmp.db(), &RunKey::Session("s".into()), "s").unwrap());
        assert!(tmp.db().unwrap().session_run_prefs("s").unwrap().is_none());
    }

    #[test]
    fn an_ended_run_that_never_learned_its_id_saves_nothing() {
        let tmp = TempDb::new("released");
        let mut choices = RunChoices::default();
        choices.hold_for_new_session(RunKey::Fresh(1), plan_sonnet());
        choices.release(&RunKey::Fresh(1));
        assert!(!choices.session_learned(tmp.db(), &RunKey::Fresh(1), "late").unwrap());
    }

    #[test]
    fn a_session_without_a_choice_runs_with_the_settings_defaults() {
        let tmp = TempDb::new("defaults");
        let config = HearthConfig::default();
        let choices = RunChoices::default();
        let got = choices.choice_for(tmp.db(), &config, Provider::Google, Some("never-picked"), None, None, &[]);
        assert_eq!(got, RunChoice::from_settings(&config.google));
        assert_eq!(choices.choice_for(None, &config, Provider::Google, Some("x"), None, None, &[]), got, "no db: defaults");
    }

    #[test]
    fn an_edit_for_a_session_is_saved_and_used_by_its_sends() {
        let tmp = TempDb::new("edit");
        let config = HearthConfig::default();
        let mut choices = RunChoices::default();
        let target = PickerTarget::Session { provider: Provider::Anthropic, session_id: "s-1".into() };
        choices.edited(tmp.db(), &target, plan_sonnet(), None).unwrap();
        assert_eq!(choices.choice_for(tmp.db(), &config, Provider::Anthropic, Some("s-1"), None, None, &[]), plan_sonnet());
        let other = choices.choice_for(tmp.db(), &config, Provider::Anthropic, Some("s-2"), None, None, &[]);
        assert_eq!(other, RunChoice::from_settings(&config.anthropic), "other sessions keep their own");
    }

    #[test]
    fn a_new_session_starts_with_the_pickers_choice_for_its_provider_only() {
        let config = HearthConfig::default();
        let choices = RunChoices::default();
        let shown = PickerTarget::Session { provider: Provider::Anthropic, session_id: "s-1".into() };
        let choice = plan_sonnet();
        let picker = Some((&shown, &choice));
        assert_eq!(choices.choice_for(None, &config, Provider::Anthropic, None, None, picker, &[]), plan_sonnet());
        assert_eq!(
            choices.choice_for(None, &config, Provider::Google, None, None, picker, &[]),
            RunChoice::from_settings(&config.google),
            "the picker shows Claude, so a new agy session takes agy's defaults"
        );
    }

    #[test]
    fn drafts_made_without_a_session_are_kept_per_provider() {
        let config = HearthConfig::default();
        let mut choices = RunChoices::default();
        let draft = PickerTarget::NewSession(Provider::Google);
        choices.edited(None, &draft, plan_sonnet(), None).unwrap();
        assert_eq!(choices.shown_for(None, &config, &draft, None, &[]), plan_sonnet());
        assert_eq!(choices.choice_for(None, &config, Provider::Google, None, None, None, &[]), plan_sonnet());
        let claude = PickerTarget::NewSession(Provider::Anthropic);
        assert_eq!(choices.shown_for(None, &config, &claude, None, &[]), RunChoice::from_settings(&config.anthropic));
    }

    #[test]
    fn the_picker_wins_for_the_session_it_shows() {
        let tmp = TempDb::new("picker");
        let config = HearthConfig::default();
        let choices = RunChoices::default();
        let shown = PickerTarget::Session { provider: Provider::Google, session_id: "s-1".into() };
        let choice = plan_sonnet();
        let picker = Some((&shown, &choice));
        assert_eq!(choices.choice_for(tmp.db(), &config, Provider::Google, Some("s-1"), None, picker, &[]), plan_sonnet());
        let elsewhere = choices.choice_for(tmp.db(), &config, Provider::Google, Some("s-2"), None, picker, &[]);
        assert_eq!(elsewhere, RunChoice::from_settings(&config.google));
    }

    #[test]
    fn an_agy_session_running_claude_shows_claude_not_the_agy_default() {
        let tmp = TempDb::new("cross");
        let config = HearthConfig::default();
        let choices = RunChoices::default();
        let target = PickerTarget::Session { provider: Provider::Google, session_id: "agy-claude".into() };
        let shown = choices.shown_for(tmp.db(), &config, &target, Some("claude-opus-5-5-high".into()), &[]);
        assert_eq!(shown.model.as_deref(), Some("claude-opus-5-5-high"));
        assert_eq!(shown.effort, RunChoice::from_settings(&config.google).effort);
        let unknown = choices.shown_for(tmp.db(), &config, &target, None, &[]);
        assert_eq!(unknown, RunChoice::from_settings(&config.google), "no model in the transcript: the defaults");
    }

    #[test]
    fn a_queued_send_to_a_session_not_on_screen_runs_what_its_picker_shows() {
        let tmp = TempDb::new("queued");
        let config = HearthConfig::default();
        let choices = RunChoices::default();
        let target = PickerTarget::Session { provider: Provider::Google, session_id: "agy-claude".into() };
        let model = Some("claude-opus-5-5-high".to_string());
        let shown = choices.shown_for(tmp.db(), &config, &target, model.clone(), &[]);
        // Another session is selected, so the picker shows that one.
        let other = PickerTarget::Session { provider: Provider::Google, session_id: "other".into() };
        let other_choice = RunChoice::default();
        let sent = choices.choice_for(tmp.db(), &config, Provider::Google, Some("agy-claude"), model, Some((&other, &other_choice)), &[]);
        assert_eq!(sent, shown, "display and send agree");
        // A session whose model is not known exactly shows and sends the defaults.
        let unknown = choices.choice_for(tmp.db(), &config, Provider::Google, Some("agy-claude"), None, None, &[]);
        assert_eq!(unknown, choices.shown_for(tmp.db(), &config, &target, None, &[]));
        assert_eq!(unknown, RunChoice::from_settings(&config.google));
    }

    #[test]
    fn the_target_follows_the_selection() {
        assert_eq!(PickerTarget::for_composer(None, Provider::Google), PickerTarget::NewSession(Provider::Google));
        assert_eq!(PickerTarget::NewSession(Provider::Anthropic).provider(), Provider::Anthropic);
    }
}
