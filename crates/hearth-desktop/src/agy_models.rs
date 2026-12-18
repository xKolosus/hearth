//! agy's model list for the run picker. `agy models` asks agy's server, so it runs once, on its own thread, and its
//! answer is kept for the app's life. Until it answers, or if it fails, the picker offers the built-in list.

use hearth_core::{builtin_models, fetch_agy_models, ModelOption, Provider};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

type Answer = Result<Vec<ModelOption>, String>;

enum State {
    NotAsked,
    Loading(Receiver<Answer>),
    Ready(Vec<ModelOption>),
    Failed(String),
}

pub struct AgyModelList {
    state: State,
}

impl Default for AgyModelList {
    fn default() -> Self {
        AgyModelList { state: State::NotAsked }
    }
}

impl AgyModelList {
    /// Runs `agy models` in the background, the first time only.
    pub fn request(&mut self) {
        self.request_with(fetch_agy_models);
    }

    /// [`AgyModelList::request`] with the fetch passed in, so tests need no agy.
    pub fn request_with(&mut self, fetch: impl FnOnce() -> Answer + Send + 'static) {
        if !matches!(self.state, State::NotAsked) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(fetch());
        });
        self.state = State::Loading(rx);
    }

    /// Takes in the answer if it has come. True when the models on offer changed.
    pub fn poll(&mut self) -> bool {
        let State::Loading(rx) = &self.state else { return false };
        let answer = match rx.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("agy models ended without an answer".into()),
        };
        self.settle(answer)
    }

    /// Keeps an answer. True when the models on offer changed (a failure leaves the built-in list as it was).
    fn settle(&mut self, answer: Answer) -> bool {
        match answer {
            Ok(models) if !models.is_empty() => {
                self.state = State::Ready(models);
                true
            }
            Ok(_) => {
                self.state = State::Failed("agy models listed no models".into());
                false
            }
            Err(e) => {
                self.state = State::Failed(e);
                false
            }
        }
    }

    /// The models to offer now: agy's own list once it answered, else the built-in one.
    pub fn models(&self) -> Vec<ModelOption> {
        match &self.state {
            State::Ready(models) => models.clone(),
            _ => builtin_models(Provider::Google),
        }
    }

    /// Why agy's own list is not in use, if it failed.
    #[allow(dead_code)]
    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            State::Failed(e) => Some(e.as_str()),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state, State::Loading(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for_answer(list: &mut AgyModelList) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let changed = list.poll();
            if changed || !matches!(list.state, State::Loading(_)) || Instant::now() > deadline {
                return changed;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn offers_the_builtin_list_until_agy_answers_then_agys_own() {
        let mut list = AgyModelList::default();
        assert_eq!(list.models(), builtin_models(Provider::Google));
        let agy = vec![ModelOption::new("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)")];
        let answer = agy.clone();
        list.request_with(move || Ok(answer));
        assert!(wait_for_answer(&mut list));
        assert_eq!(list.models(), agy);
        assert!(!list.poll(), "nothing more to take in");
    }

    #[test]
    fn a_failed_fetch_falls_back_to_the_builtin_list() {
        let mut list = AgyModelList::default();
        list.request_with(|| Err("agy: not signed in".into()));
        assert!(!wait_for_answer(&mut list));
        assert_eq!(list.models(), builtin_models(Provider::Google));
        assert_eq!(list.failure(), Some("agy: not signed in"));
    }

    #[test]
    fn asks_agy_only_once() {
        let mut list = AgyModelList::default();
        list.request_with(|| Ok(vec![ModelOption::new("a-1", "A")]));
        assert!(wait_for_answer(&mut list));
        list.request_with(|| panic!("asked twice"));
        assert_eq!(list.models(), vec![ModelOption::new("a-1", "A")]);
    }

    #[test]
    fn an_empty_answer_keeps_the_builtin_list() {
        let mut list = AgyModelList::default();
        assert!(!list.settle(Ok(Vec::new())));
        assert_eq!(list.models(), builtin_models(Provider::Google));
    }
}
