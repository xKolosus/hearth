//! Antigravity's program between two turns, as `runner::live_cli` keeps Claude Code's. It stays only when the turn left
//! nothing behind (`Turn::may_stay`), and it goes on only when all it was set to is as it was: else it is ended before it is
//! asked anything, and a new one takes the turn.

use super::ask_first::AskFirst;
use super::talk::{Heard, Talk, Wire};
use super::{setting, AtWork, Settings, ASKS};
use crate::run_control::{ProcessTree, RunControl};
use crate::runner::live_cli::Key;
use serde_json::Value;
use std::path::PathBuf;
use std::process::ChildStdin;
use std::time::{Duration, Instant};

/// How long a program that is told to leave may take to end by itself, and one that is ended to be gone.
const LEAVES_WITHIN: Duration = Duration::from_secs(2);
/// It is there already and only has to say yes; a new one takes about as long as this to begin.
const WAKES_WITHIN: Duration = Duration::from_secs(5);
/// What a command started may still be ending as the turn does.
const CLEARS_WITHIN: Duration = Duration::from_millis(300);

/// A program between two turns. Dropped, it ends with all it started.
pub(crate) struct LiveAcp {
    armed: Armed,
    stdin: ChildStdin,
    wire: Wire,
    session: String,
    settings: Settings,
    model: Option<String>,
    processes: Option<u32>,
    key: Key,
}

/// The program and the folder that makes it ask. The folder goes last, whatever the way out: without it agy lets every
/// tool through.
struct Armed {
    tree: Option<ProcessTree>,
    ask_first: Option<AskFirst>,
}

impl Drop for Armed {
    fn drop(&mut self) {
        let Some(mut tree) = self.tree.take() else { return };
        tree.end();
        if !tree.exits_within(LEAVES_WITHIN) {
            // It may still run: rather a folder left behind.
            std::mem::forget(self.ask_first.take());
        }
    }
}

/// The fewer of `before` and what runs now. What was there only while the program started must not be counted for ever: it
/// would make up for something that a turn leaves running.
pub(super) fn lowered(before: Option<u32>, control: &RunControl) -> Option<u32> {
    let before = before?;
    Some(control.active_non_console_processes().map_or(before, |now| now.min(before)))
}

impl AtWork {
    /// Whether nothing it started runs on, and what makes it ask is as Hearth wrote it. What cannot be told counts as no.
    pub(super) fn may_wait(&mut self, control: &RunControl) -> bool {
        let Some(before) = self.processes else { return false };
        if !self.ask_first.as_ref().is_some_and(AskFirst::is_whole) {
            return false;
        }
        let until = Instant::now() + CLEARS_WITHIN;
        loop {
            match control.active_non_console_processes() {
                Some(now) if now <= before => {
                    self.processes = Some(now);
                    return true;
                }
                Some(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
                _ => return false,
            }
        }
    }

    /// The turn is over. With `stays` the program waits for the next one, if its run gives it up; else it is ended, and
    /// what it last wrote to its error output comes back.
    pub(super) fn rests(self, stays: Option<Key>, control: &RunControl) -> Result<LiveAcp, String> {
        let AtWork { talk, ask_first, session, settings, model, processes } = self;
        match stays.and_then(|key| control.rest().map(|program| (key, program))) {
            Some((key, (tree, stdin))) => {
                let armed = Armed { tree: Some(tree), ask_first };
                Ok(LiveAcp { armed, stdin, wire: talk.rests(), session, settings, model, processes, key })
            }
            None => {
                let stderr = talk.close();
                drop(ask_first);
                Err(stderr)
            }
        }
    }
}

impl LiveAcp {
    /// Goes on in this run. `None`: it is not what it was, and has ended.
    pub(super) fn wakes(self, control: &RunControl, takes_messages: bool) -> Option<AtWork> {
        let LiveAcp { mut armed, stdin, wire, session, settings, model, processes, key: _ } = self;
        let (tree, ask_first) = (armed.tree.take()?, armed.ask_first.take());
        control.take_over_acp(tree, stdin, takes_messages);
        let mut talk = Talk::goes_on(wire, control);
        let fine = |message: &Value| is_of_no_weight(message, &settings);
        let ready = talk.waited(&fine) && ask_first.as_ref().is_some_and(|own| own.put_back().is_ok()) && {
            let mut heard = |message: &Value| if fine(message) { Heard::Nothing } else { Heard::Enough };
            let answer = talk.call("session/set_config_option", setting(&session, "mode", ASKS), Some(WAKES_WITHIN), &mut heard);
            answer.is_ok_and(|now| Settings::read(&now["configOptions"]) == settings)
        };
        if !ready {
            talk.close();
            drop(ask_first);
            return None;
        }
        Some(AtWork { talk, ask_first, session, settings, model, processes })
    }

    /// The conversation it is in.
    pub(crate) fn session(&self) -> &str {
        &self.session
    }

    pub(crate) fn pid(&self) -> u32 {
        self.armed.tree.as_ref().map_or(0, ProcessTree::pid)
    }

    pub(crate) fn was_started_as(&self, key: &Key) -> bool {
        self.key == *key
    }

    pub(crate) fn cwd(&self) -> Option<&PathBuf> {
        self.key.cwd()
    }

    /// To call it ends a [`LiveAcp::waits`].
    pub(crate) fn bell(&self) -> Box<dyn Fn() + Send + Sync> {
        self.wire.bell()
    }

    /// Waits up to `within` for a message or a ring; false when it has ended or begun something by itself.
    pub(crate) fn waits(&self, within: Duration) -> bool {
        self.wire.waits(within, &|message| is_of_no_weight(message, &self.settings))
    }

    /// The same for all that lies ready now.
    pub(crate) fn waited(&self) -> bool {
        self.wire.waited(&|message| is_of_no_weight(message, &self.settings))
    }

    /// Lets it end by itself, then ends what is left of it.
    pub(crate) fn leave(self) {
        let LiveAcp { mut armed, stdin, .. } = self;
        drop(stdin);
        if let Some(tree) = armed.tree.as_mut() {
            tree.exits_within(LEAVES_WITHIN);
        }
        drop(armed);
    }
}

/// What a program that only waits may say: news about itself that changes nothing. A question, a tool, words, other
/// settings and whatever nobody knows are not.
fn is_of_no_weight(message: &Value, settings: &Settings) -> bool {
    if message["method"] != "session/update" || !message["id"].is_null() {
        return false;
    }
    let update = &message["params"]["update"];
    match update["sessionUpdate"].as_str() {
        Some("available_commands_update" | "session_info_update") => true,
        // With the numbers of a turn it had one.
        Some("usage_update") => update["_meta"]["antigravity"]["turnUsage"].is_null(),
        Some("config_option_update") => Settings::read(&update["configOptions"]) == *settings,
        _ => false,
    }
}
