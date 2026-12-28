//! Which keymap commands the desktop can run, and how a plain typed key reaches one. The keymap
//! (`hearth_core::keymap`) is the one list of commands and keys; this file says which of them the desktop has a
//! handler for, so the command palette never shows a dead row and a typed key never does something the keymap
//! does not say. The handlers themselves are `HearthApp::run_command` in main.rs.

use hearth_core::keymap::{command_for, key_for, Command, Scope};
use hyperpane::widgets::Shortcut;

/// Whether the desktop has a handler for `command`. Exhaustive on purpose: a new command must be given one, or
/// be left out here, before it can show in the palette.
pub fn available(command: Command) -> bool {
    match command {
        Command::Palette
        | Command::Compose
        | Command::Search
        | Command::Triage
        | Command::ActiveOnly
        | Command::Focus
        | Command::ToggleDossier
        | Command::Refresh
        | Command::Handoff
        | Command::NextSession
        | Command::PrevSession
        | Command::TargetReply
        | Command::TargetClaude
        | Command::TargetAgy
        | Command::StopRun
        | Command::ShowDiff
        | Command::NewSession
        | Command::NewWorktree => true,
        // Not on the desktop yet: a help overlay, quitting from a key (the TUI's), and cycling repos.
        Command::Help | Command::Quit | Command::NextRepo | Command::PrevRepo => false,
    }
}

/// How a command may run from its plain typed key (one that comes as text, while no field has the keyboard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedUse {
    /// One press runs it.
    Once,
    /// It starts work elsewhere, so the keymap asks for its key twice in a row ("h twice").
    Twice,
    /// Only from the palette: it sends the composer's text, and a stray key typed after leaving the composer
    /// must never send it.
    Never,
}

pub fn typed_use(command: Command) -> TypedUse {
    match command {
        Command::Handoff => TypedUse::Twice,
        Command::TargetReply | Command::TargetClaude | Command::TargetAgy => TypedUse::Never,
        _ => TypedUse::Once,
    }
}

/// What one typed key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Run(Command),
    /// The first of two presses: say what a second one would do.
    Confirm(Command),
    Nothing,
}

/// The typed keys' memory: the command armed by a first press of a press-twice key.
#[derive(Debug, Default)]
pub struct TypedKeys {
    armed: Option<Command>,
}

impl TypedKeys {
    /// Takes in typed text. Any key other than the armed one's second press disarms it, as in the TUI.
    pub fn press(&mut self, text: &str) -> Typed {
        let armed = self.armed.take();
        let Some(command) = command_for(text, Scope::Desktop).filter(|c| available(*c)) else {
            return Typed::Nothing;
        };
        match typed_use(command) {
            TypedUse::Once => Typed::Run(command),
            TypedUse::Twice if armed == Some(command) => Typed::Run(command),
            TypedUse::Twice => {
                self.armed = Some(command);
                Typed::Confirm(command)
            }
            TypedUse::Never => Typed::Nothing,
        }
    }

    /// A key that is not typed text (an arrow, Enter) cancels a half-done press-twice.
    pub fn cancel(&mut self) {
        self.armed = None;
    }
}

/// The toast after the first press of a press-twice key.
pub fn confirm_prompt(command: Command) -> String {
    let key = key_for(command, Scope::Desktop).map(crate::stop_key::key_hint).unwrap_or_default();
    match command {
        Command::Handoff => {
            format!("Hand this session off to the other provider? Press {key} again to confirm; any other key cancels.")
        }
        _ => format!("Press {key} again to confirm; any other key cancels."),
    }
}

/// The key the desktop answers for `command`, as the palette shows it; `None` when it has none that works. A
/// one-character key comes as typed text; a key with Ctrl or Alt is bound as a shortcut (palette_key.rs,
/// stop_key.rs, diff_key.rs).
pub fn desktop_key(command: Command) -> Option<&'static str> {
    if !available(command) {
        return None;
    }
    let key = key_for(command, Scope::Desktop)?;
    if is_typed(key) {
        (typed_use(command) != TypedUse::Never).then_some(key)
    } else {
        Shortcut::parse(key).is_some().then_some(key)
    }
}

/// A key that arrives as typed text: one character, no Ctrl or Alt.
fn is_typed(key: &str) -> bool {
    key.chars().count() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::keymap::KEYMAP;

    #[test]
    fn commands_without_a_desktop_handler_are_left_out() {
        assert!(available(Command::ShowDiff) && available(Command::StopRun) && available(Command::Palette));
        assert!(available(Command::NewWorktree));
        assert!(!available(Command::Quit) && !available(Command::Help));
        assert!(!available(Command::NextRepo) && !available(Command::PrevRepo));
    }

    #[test]
    fn a_plain_key_is_matched_exactly_as_typed() {
        let mut keys = TypedKeys::default();
        assert_eq!(keys.press("d"), Typed::Run(Command::ShowDiff));
        assert_eq!(keys.press("D"), Typed::Nothing, "Shift+D is someone typing a capital");
        assert_eq!(keys.press("j"), Typed::Run(Command::NextSession));
        assert_eq!(keys.press("/"), Typed::Run(Command::Search));
        assert_eq!(keys.press("q"), Typed::Nothing, "q quits the TUI only");
        assert_eq!(keys.press("?"), Typed::Nothing, "no help overlay on the desktop yet");
        assert_eq!(keys.press("x"), Typed::Nothing);
    }

    #[test]
    fn handoff_needs_its_key_twice_in_a_row() {
        let mut keys = TypedKeys::default();
        assert_eq!(keys.press("h"), Typed::Confirm(Command::Handoff));
        assert_eq!(keys.press("h"), Typed::Run(Command::Handoff));
        assert_eq!(keys.press("h"), Typed::Confirm(Command::Handoff), "a run disarms it");
        assert_eq!(keys.press("j"), Typed::Run(Command::NextSession));
        assert_eq!(keys.press("h"), Typed::Confirm(Command::Handoff), "another key in between cancelled it");
        keys.cancel();
        assert_eq!(keys.press("h"), Typed::Confirm(Command::Handoff));
        assert!(confirm_prompt(Command::Handoff).contains("Press H again"));
    }

    #[test]
    fn sending_keys_never_run_from_typed_text() {
        let mut keys = TypedKeys::default();
        for digit in ["1", "2", "3"] {
            assert_eq!(keys.press(digit), Typed::Nothing, "{digit} would send the composer's text");
        }
        assert_eq!(desktop_key(Command::TargetClaude), None, "the palette shows no key that does nothing");
    }

    #[test]
    fn the_palette_shows_the_keys_that_work() {
        assert_eq!(desktop_key(Command::ShowDiff), Some("d"));
        assert_eq!(desktop_key(Command::Palette), Some("ctrl+k"));
        assert_eq!(desktop_key(Command::StopRun), Some("ctrl+."));
        assert_eq!(desktop_key(Command::Handoff), Some("h"));
        assert_eq!(desktop_key(Command::NewWorktree), Some("ctrl+shift+n"));
        assert_eq!(desktop_key(Command::NewSession), Some("ctrl+n"));
        // Every Ctrl or Alt key the palette shows is one the desktop binds as a shortcut.
        for bnd in KEYMAP {
            if let Some(key) = desktop_key(bnd.command) {
                if !is_typed(key) {
                    let bound = matches!(
                        bnd.command,
                        Command::Palette | Command::StopRun | Command::ShowDiff | Command::NewWorktree | Command::NewSession | Command::Triage
                    );
                    assert!(bound, "{key} is not bound");
                }
            }
        }
    }
}
