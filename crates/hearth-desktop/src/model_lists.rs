//! The providers' own model lists for the run picker. What each last listed is read from disk at once; a list missing
//! or a day old is asked for again on its own thread, when its provider is first shown.

use hearth_core::{fetch_models, models_are_old, normalize_model_name, save_models, saved_models, HearthConfig, ModelOption, Provider, SessionRecord};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

type Answer = Result<Vec<ModelOption>, String>;
type Ask = fn(Provider, &HearthConfig) -> Answer;

/// How often a provider on screen is checked for a list gone old.
const LOOK_EVERY: Duration = Duration::from_secs(3600);
/// How soon a provider that has never listed anything is asked again: it may be installed or signed in to meanwhile.
/// Each time without an answer doubles the wait, up to 16 minutes: asking starts its program.
const RETRY: Duration = Duration::from_secs(60);
const MOST_DOUBLINGS: u32 = 4;

struct List {
    models: Vec<ModelOption>,
    asking: Option<Receiver<Answer>>,
    looked: Instant,
    /// How often it was asked again without ever listing anything.
    again: u32,
}

impl List {
    fn next_look(&self) -> Duration {
        if self.models.is_empty() { RETRY * 2u32.pow(self.again.min(MOST_DOUBLINGS)) } else { LOOK_EVERY }
    }
}

pub struct ModelLists {
    state_dir: PathBuf,
    ask: Ask,
    lists: HashMap<Provider, List>,
    /// A platform just added, until it has answered; then what it answered, until that has been told.
    checking: Option<Provider>,
    checked: Option<(Provider, Result<usize, String>)>,
}

impl ModelLists {
    pub fn new(state_dir: &Path) -> ModelLists {
        // A test never starts a provider's CLI.
        let ask: Ask = if cfg!(test) { |_, _| Err("not asked in tests".into()) } else { fetch_models };
        ModelLists { state_dir: state_dir.to_path_buf(), ask, lists: HashMap::new(), checking: None, checked: None }
    }

    /// Reads `provider`'s list, and asks for a new one when it is missing or old. Cheap after the first call.
    pub fn want(&mut self, provider: Provider, config: &HearthConfig) {
        let last = self.lists.get(&provider);
        if last.is_some_and(|l| l.asking.is_some() || l.looked.elapsed() < l.next_look()) {
            return;
        }
        let again = last.filter(|l| l.models.is_empty()).map_or(0, |l| l.again + 1);
        let asking = models_are_old(&self.state_dir, provider, chrono::Utc::now()).then(|| {
            let (tx, rx) = mpsc::channel();
            let (ask, config, dir) = (self.ask, config.clone(), self.state_dir.clone());
            std::thread::spawn(move || {
                let answer = ask(provider, &config);
                if let Ok(models) = &answer {
                    // Kept only for the next start: this one has the answer already.
                    let _ = save_models(&dir, provider, models, chrono::Utc::now());
                }
                let _ = tx.send(answer);
            });
            rx
        });
        let models = saved_models(&self.state_dir, provider);
        self.lists.insert(provider, List { models, asking, looked: Instant::now(), again });
    }

    /// Asks at once a provider the person has just signed in to, unless it has listed its models already.
    pub fn signed_in(&mut self, provider: Provider, config: &HearthConfig) {
        if self.lists.get(&provider).is_some_and(|l| l.models.is_empty()) {
            self.lists.remove(&provider);
        }
        self.want(provider, config);
    }

    /// Asks a platform just added for its models, so the person hears at once whether it works. A list left from an
    /// earlier one of that name is not trusted.
    pub fn check(&mut self, provider: Provider, config: &HearthConfig) {
        let _ = save_models(&self.state_dir, provider, &[], chrono::DateTime::UNIX_EPOCH);
        self.lists.remove(&provider);
        self.checking = Some(provider);
        self.want(provider, config);
    }

    /// What the platform asked by [`check`](Self::check) answered: how many models, or what went wrong. Told once.
    pub fn take_checked(&mut self) -> Option<(Provider, Result<usize, String>)> {
        self.checked.take()
    }

    /// Takes in the answers that have come: the providers whose models changed.
    pub fn poll(&mut self) -> Vec<Provider> {
        let mut changed = Vec::new();
        for (provider, list) in &mut self.lists {
            let Some(rx) = &list.asking else { continue };
            let answer = match rx.try_recv() {
                Err(TryRecvError::Empty) => continue,
                Ok(answer) => answer,
                Err(TryRecvError::Disconnected) => Err("no answer".into()),
            };
            list.asking = None;
            if self.checking == Some(*provider) {
                self.checking = None;
                self.checked = Some((*provider, answer.as_ref().map(Vec::len).map_err(String::clone)));
            }
            // A provider that does not answer keeps the list it last gave.
            if let Ok(models) = answer {
                if models != list.models {
                    list.models = models;
                    changed.push(*provider);
                }
            }
        }
        changed
    }

    /// The models to offer now; empty until `provider` has listed any.
    pub fn models(&self, provider: Provider) -> &[ModelOption] {
        self.lists.get(&provider).map_or(&[], |l| &l.models)
    }

    /// Gives agy's sessions the model names agy shows: a transcript has the id, and its version is not always in the
    /// name ("gemini-4-neon-high" is "Gemini Neon (High)"). True when a name changed.
    pub fn name_sessions(&self, sessions: &mut [SessionRecord]) -> bool {
        let models = self.models(Provider::Google);
        let names: HashMap<String, &str> = models.iter().map(|m| (normalize_model_name(&m.id), m.label.as_str())).collect();
        let mut changed = false;
        for s in sessions.iter_mut().filter(|s| s.provider == Provider::Google) {
            if let Some(name) = names.get(&s.model).filter(|n| **n != s.model) {
                s.model = name.to_string();
                changed = true;
            }
        }
        changed
    }

    #[cfg(test)]
    pub fn set(&mut self, provider: Provider, models: Vec<ModelOption>) {
        self.lists.insert(provider, List { models, asking: None, looked: Instant::now(), again: 0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(name: &str, ask: Ask) -> ModelLists {
        let dir = std::env::temp_dir().join(format!("hearth-lists-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ModelLists { ask, ..ModelLists::new(&dir) }
    }

    fn wait(lists: &mut ModelLists) -> Vec<Provider> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let changed = lists.poll();
            if !changed.is_empty() || lists.lists.values().all(|l| l.asking.is_none()) {
                return changed;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no answer in 5 s");
    }

    #[test]
    fn a_list_is_asked_once_and_kept_for_the_next_start() {
        let config = HearthConfig::default();
        let mut first = lists("kept", |p, _| Ok(vec![ModelOption::new("m-1", p.cli_name())]));
        assert!(first.models(Provider::Google).is_empty(), "nothing is made up before the answer");
        first.want(Provider::Google, &config);
        assert_eq!(wait(&mut first), [Provider::Google]);
        assert_eq!(first.models(Provider::Google)[0].id, "m-1");
        assert!(first.models(Provider::Anthropic).is_empty());
        first.want(Provider::Google, &config);
        assert!(first.lists[&Provider::Google].asking.is_none(), "not asked twice");

        let mut next = ModelLists { ask: |_, _| panic!("asked though the list is new"), ..ModelLists::new(&first.state_dir) };
        next.want(Provider::Google, &config);
        assert_eq!(next.models(Provider::Google), first.models(Provider::Google));
        std::fs::remove_dir_all(&first.state_dir).unwrap();
    }

    #[test]
    fn a_provider_that_had_nothing_to_say_is_asked_again_once_signed_in() {
        let config = HearthConfig::default();
        let mut l = lists("signed-in", |_, _| Err("not installed".into()));
        l.want(Provider::Anthropic, &config);
        assert!(wait(&mut l).is_empty());
        l.ask = |_, _| Ok(vec![ModelOption::new("m-1", "M 1")]);
        l.want(Provider::Anthropic, &config);
        assert!(l.lists[&Provider::Anthropic].asking.is_none(), "not on every frame");
        l.signed_in(Provider::Anthropic, &config);
        assert_eq!(wait(&mut l), [Provider::Anthropic]);
        std::fs::remove_dir_all(&l.state_dir).unwrap();
    }

    #[test]
    fn a_provider_that_never_answers_is_asked_less_and_less() {
        let config = HearthConfig::default();
        let mut l = lists("less", |_, _| Err("not signed in".into()));
        let mut waits = Vec::new();
        for _ in 0..7 {
            l.want(Provider::Anthropic, &config);
            wait(&mut l);
            let list = l.lists.get_mut(&Provider::Anthropic).unwrap();
            waits.push(list.next_look().as_secs() / 60);
            list.looked = Instant::now().checked_sub(list.next_look()).expect("the PC has been on for that long");
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 16, 16]);
        l.signed_in(Provider::Anthropic, &config);
        assert_eq!(l.lists[&Provider::Anthropic].next_look(), RETRY, "a sign-in starts over");
        wait(&mut l);
        assert!(!l.state_dir.exists(), "nothing listed, nothing kept");
    }

    #[test]
    fn agys_sessions_carry_the_names_agy_shows() {
        let mut l = lists("names", |_, _| Err("unused".into()));
        let mut sessions = crate::ui::tests_fixtures::multi_repo_snapshot().all_sessions;
        let at = sessions.iter().position(|s| s.provider == Provider::Google).unwrap();
        let claude: Vec<String> = sessions.iter().filter(|s| s.provider == Provider::Anthropic).map(|s| s.model.clone()).collect();
        sessions[at].model = normalize_model_name("gemini-4-neon-high");
        assert!(!l.name_sessions(&mut sessions), "no list yet: the names stay");
        l.set(Provider::Google, vec![ModelOption::new("gemini-4-neon-high", "Gemini Neon (High)")]);
        assert!(l.name_sessions(&mut sessions));
        assert_eq!(sessions[at].model, "Gemini Neon (High)");
        assert!(!l.name_sessions(&mut sessions), "once");
        assert!(sessions.iter().filter(|s| s.provider == Provider::Anthropic).map(|s| &s.model).eq(claude.iter()));
    }

    #[test]
    fn a_provider_that_does_not_answer_keeps_its_last_list() {
        let mut l = lists("failed", |_, _| Err("not signed in".into()));
        let old = chrono::Utc::now() - chrono::Duration::days(3);
        save_models(&l.state_dir, Provider::Google, &[ModelOption::new("m-1", "M 1")], old).unwrap();
        l.want(Provider::Google, &HearthConfig::default());
        assert!(wait(&mut l).is_empty());
        assert_eq!(l.models(Provider::Google).len(), 1);
        std::fs::remove_dir_all(&l.state_dir).unwrap();
    }
}
