//! The key that opens the diff panel, from the shared keymap (`hearth_core::keymap`), so the TUI, the command
//! palette and the desktop agree on it. Hyperpane hands a plain letter to the app as typed text (and only when no
//! field has the keyboard, so typing a "d" in the composer never opens the panel), and a key with Ctrl or Alt as a
//! key: the first is matched in `App::text`, the second bound as a shortcut, as the stop key is.

use crate::stop_key::key_hint;
use hearth_core::keymap::{key_for, Command, Scope};
use hyperpane::widgets::{Mods, Shortcut, ShortcutTarget, Ui};

/// The app action a Ctrl or Alt diff key sends (the other actions are numbered in ui.rs and stop_key.rs).
pub const ACTION_SHOW_DIFF: u32 = 12;

/// The keymap's diff key, when this window system can read it.
pub fn diff_key() -> Option<&'static str> {
    key_for(Command::ShowDiff, Scope::Desktop).filter(|key| Shortcut::parse(key).is_some())
}

/// Binds a Ctrl or Alt diff key to [`ACTION_SHOW_DIFF`]. False for a plain key, which comes as typed text instead
/// (see [`is_typed_key`]).
pub fn bind(ui: &mut Ui) -> bool {
    match diff_key() {
        Some(key) if !is_plain(key) => ui.add_shortcut(key, ShortcutTarget::Action(ACTION_SHOW_DIFF)),
        _ => false,
    }
}

/// Whether typed text is the plain diff key.
pub fn is_typed_key(text: &str) -> bool {
    diff_key().is_some_and(|key| typed_matches(key, text))
}

/// The header button's text; it names the key only when the key works.
pub fn button_label() -> String {
    match diff_key() {
        Some(key) => format!("Changes \u{b7} {}", key_hint(key)),
        None => "Changes".to_string(),
    }
}

/// A key without Ctrl or Alt (Shift alone changes what is typed, so it counts as plain too).
fn is_plain(key: &str) -> bool {
    Shortcut::parse(key).is_some_and(|sc| !sc.mods.ctrl && !sc.mods.alt)
}

/// A plain one-character key matches exactly what was typed ("d", not "D").
fn typed_matches(key: &str, text: &str) -> bool {
    Shortcut::parse(key).is_some_and(|sc| sc.mods == Mods::NONE) && key.chars().count() == 1 && text == key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};

    #[test]
    fn a_plain_key_is_matched_as_typed_text() {
        assert!(typed_matches("d", "d"));
        assert!(!typed_matches("d", "D"), "Shift+D is someone typing a capital");
        assert!(!typed_matches("d", "x"));
        assert!(!typed_matches("ctrl+d", "d"));
        assert!(!typed_matches("f5", "f5"), "only one-character keys come as text");
    }

    #[test]
    fn the_diff_key_is_the_keymaps() {
        assert_eq!(diff_key(), key_for(Command::ShowDiff, Scope::Desktop));
        assert_eq!(diff_key(), Some("d"));
        assert!(is_typed_key("d"));
        assert_eq!(button_label(), "Changes \u{b7} D");
    }

    #[test]
    fn only_a_ctrl_or_alt_key_is_bound_as_a_shortcut() {
        assert!(is_plain("d") && is_plain("shift+d"));
        assert!(!is_plain("ctrl+d") && !is_plain("alt+d"));
        let mut ui = Ui::new(theme_for(&DARK));
        assert!(!bind(&mut ui), "the keymap's plain d comes as text, not as a key");
    }
}
