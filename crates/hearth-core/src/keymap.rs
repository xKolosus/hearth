//! One keymap for every front end: what each command is called, its key, and where it works. The TUI and the
//! desktop app read their keys from here, the help overlay lists it, and the command palette (Ctrl+K) searches it,
//! so a key never means two things in two places.

/// Everything a user can ask a front end to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    Palette,
    Help,
    Quit,
    Compose,
    Search,
    Triage,
    ActiveOnly,
    Focus,
    ToggleDossier,
    Refresh,
    Handoff,
    NextSession,
    PrevSession,
    NextRepo,
    PrevRepo,
    TargetReply,
    TargetClaude,
    TargetAgy,
    StopRun,
    NewSession,
    NewWorktree,
    ShowDiff,
}

/// Where a binding applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Both the TUI and the desktop app.
    Everywhere,
    Tui,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub command: Command,
    /// The key as written in help: "ctrl+k", "j", "?", "f5".
    pub key: &'static str,
    /// What the palette shows and searches.
    pub label: &'static str,
    pub scope: Scope,
}

const fn b(command: Command, key: &'static str, label: &'static str, scope: Scope) -> Binding {
    Binding { command, key, label, scope }
}

use Command as C;
use Scope::{Desktop, Everywhere, Tui};

pub const KEYMAP: &[Binding] = &[
    b(C::Palette, "ctrl+k", "Command palette", Everywhere),
    b(C::Help, "?", "Show keys", Everywhere),
    b(C::Quit, "q", "Quit", Tui),
    b(C::Compose, "i", "Write to the session", Everywhere),
    b(C::Search, "/", "Search sessions", Everywhere),
    b(C::Triage, "!", "Next session that needs you", Tui),
    b(C::Triage, "ctrl+j", "Next session that needs you", Desktop),
    b(C::ActiveOnly, "a", "Only sessions that work now", Everywhere),
    b(C::Focus, "f", "Focus mode", Everywhere),
    b(C::ToggleDossier, "b", "Show or hide the dossier", Everywhere),
    b(C::Refresh, "r", "Refresh now (with quota)", Everywhere),
    b(C::Handoff, "h", "Hand off to the other provider (h twice)", Everywhere),
    b(C::NextSession, "j", "Next session", Everywhere),
    b(C::PrevSession, "k", "Previous session", Everywhere),
    b(C::NextRepo, "]", "Next repo", Everywhere),
    b(C::PrevRepo, "[", "Previous repo", Everywhere),
    b(C::TargetReply, "1", "Send to: reply in this session", Everywhere),
    b(C::TargetClaude, "2", "Send to: Claude", Everywhere),
    b(C::TargetAgy, "3", "Send to: Antigravity", Everywhere),
    // Not a letter a text field takes for itself: the message box usually has the keyboard while an answer runs.
    b(C::StopRun, "ctrl+.", "Stop the running turn", Desktop),
    b(C::NewSession, "ctrl+n", "New session", Desktop),
    b(C::NewWorktree, "ctrl+shift+n", "New session in its own worktree", Desktop),
    b(C::ShowDiff, "d", "Show diff / session changes", Everywhere),
];

/// The command bound to `key` for a front end, if any.
pub fn command_for(key: &str, front: Scope) -> Option<Command> {
    KEYMAP.iter().find(|bnd| bnd.key == key && applies(bnd.scope, front)).map(|bnd| bnd.command)
}

/// The key of `command` for a front end.
pub fn key_for(command: Command, front: Scope) -> Option<&'static str> {
    KEYMAP.iter().find(|bnd| bnd.command == command && applies(bnd.scope, front)).map(|bnd| bnd.key)
}

fn applies(scope: Scope, front: Scope) -> bool {
    scope == Scope::Everywhere || scope == front
}

/// The palette's search: every word of `query` must start a word of the label (or be the key), best match first.
pub fn palette(query: &str, front: Scope) -> Vec<&'static Binding> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits: Vec<(usize, &'static Binding)> = KEYMAP
        .iter()
        .filter(|bnd| applies(bnd.scope, front))
        .filter_map(|bnd| {
            let label = bnd.label.to_lowercase();
            let label_words: Vec<&str> = label.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
            let mut score = 0;
            for w in &words {
                if bnd.key == w {
                    score += 3;
                } else if label_words.first().is_some_and(|f| f.starts_with(w.as_str())) {
                    score += 2;
                } else if label_words.iter().any(|lw| lw.starts_with(w.as_str())) {
                    score += 1;
                } else {
                    return None;
                }
            }
            Some((score, bnd))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    hits.into_iter().map(|(_, bnd)| bnd).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn no_key_means_two_things_in_one_front_end() {
        for front in [Scope::Tui, Scope::Desktop] {
            let mut seen = HashSet::new();
            for bnd in KEYMAP.iter().filter(|bnd| applies(bnd.scope, front)) {
                assert!(seen.insert(bnd.key), "{} is bound twice in {front:?}", bnd.key);
            }
        }
    }

    #[test]
    fn keys_and_commands_are_found_both_ways() {
        assert_eq!(command_for("ctrl+k", Scope::Tui), Some(Command::Palette));
        assert_eq!(command_for("q", Scope::Desktop), None, "q quits the TUI only");
        assert_eq!(key_for(Command::Handoff, Scope::Desktop), Some("h"));
    }

    #[test]
    fn the_palette_finds_commands_by_the_start_of_their_words() {
        let labels = |q: &str| palette(q, Scope::Desktop).iter().map(|b| b.command).collect::<Vec<_>>();
        assert_eq!(labels("hand")[0], Command::Handoff);
        assert_eq!(labels("stop")[0], Command::StopRun);
        assert_eq!(labels("ses ch")[0], Command::ShowDiff, "Show the session's changes");
        assert!(labels("zzz").is_empty());
        assert_eq!(labels("").len(), KEYMAP.iter().filter(|b| applies(b.scope, Scope::Desktop)).count());
    }
}
