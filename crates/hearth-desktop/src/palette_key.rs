//! The key that opens the command palette, from the shared keymap (`hearth_core::keymap`), bound as a shortcut
//! the way the stop key is (it has Ctrl, so Hyperpane hands it to the app as a key, even from the composer).

use hearth_core::keymap::{key_for, Command, Scope};
use hyperpane::widgets::{Shortcut, ShortcutTarget, Ui};

/// The app action the palette key sends (1–10 are ui.rs's, 11 stop_key.rs's, 12 diff_key.rs's).
pub const ACTION_PALETTE: u32 = 13;

/// The keymap's palette key, when this window system can bind it.
pub fn palette_key() -> Option<&'static str> {
    key_for(Command::Palette, Scope::Desktop).filter(|key| Shortcut::parse(key).is_some())
}

/// Binds the palette key to [`ACTION_PALETTE`]. False when the keymap's key cannot be bound here.
pub fn bind(ui: &mut Ui) -> bool {
    palette_key().is_some_and(|key| ui.add_shortcut(key, ShortcutTarget::Action(ACTION_PALETTE)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hyperpane::widgets::{Key, Mods};

    #[test]
    fn the_palette_key_is_the_keymaps_ctrl_k() {
        assert_eq!(palette_key(), key_for(Command::Palette, Scope::Desktop));
        assert_eq!(palette_key(), Some("ctrl+k"));
        let mut ui = Ui::new(theme_for(&DARK));
        assert!(bind(&mut ui));
        assert!(ui.has_shortcut(Key::Letter('K'), Mods::CTRL));
    }
}
