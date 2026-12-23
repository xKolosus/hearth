//! The key that stops the selected session's run. It comes from the shared keymap (`hearth_core::keymap`), so
//! the TUI, the command palette and the desktop never disagree about it.

use hearth_core::keymap::{key_for, Command, Scope};
use hyperpane::widgets::{Shortcut, ShortcutTarget, Ui};

/// The app action the stop key sends (the other actions are numbered in ui.rs).
pub const ACTION_STOP_RUN: u32 = 11;

/// The keymap's stop key, when this window system can bind it. Hyperpane names keys the way the keymap writes
/// them ("ctrl+k"), so the keymap's text is parsed as it is.
pub fn stop_key() -> Option<&'static str> {
    key_for(Command::StopRun, Scope::Desktop).filter(|key| Shortcut::parse(key).is_some())
}

/// Binds the stop key to [`ACTION_STOP_RUN`]. False when the keymap's key cannot be bound in this window system.
pub fn bind(ui: &mut Ui) -> bool {
    stop_key().is_some_and(|key| ui.add_shortcut(key, ShortcutTarget::Action(ACTION_STOP_RUN)))
}

/// The Stop button's text; it names the key only when the key works.
pub fn stop_button_label() -> String {
    match stop_key() {
        Some(key) => format!("Stop · {}", key_hint(key)),
        None => "Stop".to_string(),
    }
}

/// A keymap key as help writes it: "ctrl+shift+n" becomes "Ctrl+Shift+N".
pub fn key_hint(key: &str) -> String {
    key.split('+')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_works_while_the_message_box_has_the_keyboard() {
        use hyperpane::widgets::{Clipboard, UiEvent};
        struct NoClip;
        impl Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: &str) {}
        }
        let (mut ui, ids, _state) = crate::ui::build(crate::ui::tests_fixtures::multi_repo_snapshot());
        assert!(bind(&mut ui));
        ui.layout();
        ui.focus(Some(ids.composer), false);
        let key = Shortcut::parse(stop_key().unwrap()).unwrap();
        let sent = ui.key(key.key, key.mods, &mut NoClip);
        assert!(matches!(sent[..], [UiEvent::Action(ACTION_STOP_RUN)]), "{sent:?}");
    }

    #[test]
    fn a_run_stopped_here_is_over_at_once() {
        let mut snap = crate::ui::tests_fixtures::multi_repo_snapshot();
        let now = chrono::Utc::now();
        let s = &mut snap.all_sessions[0];
        (s.status, s.updated_at) = (hearth_core::SessionStatus::Answering, Some(now));
        let id = s.id.clone();
        let mut another_app = snap.clone();
        assert!(snap.settle(&id, now));
        assert!(matches!(snap.find_session(&id).unwrap().status, hearth_core::SessionStatus::Idle));
        // Written to well after the run here ended: another app works in it.
        assert!(!another_app.settle(&id, now - chrono::Duration::seconds(60)));
        assert!(another_app.find_session(&id).unwrap().status.is_active());
    }

    #[test]
    fn keys_read_as_help_writes_them() {
        assert_eq!(key_hint("ctrl+."), "Ctrl+.");
        assert_eq!(key_hint("ctrl+shift+n"), "Ctrl+Shift+N");
        assert_eq!(key_hint("f5"), "F5");
    }

    #[test]
    fn the_stop_key_is_the_keymaps() {
        // Whatever the window system can bind, it is never a key the keymap does not give StopRun.
        if let Some(key) = stop_key() {
            assert_eq!(Some(key), key_for(Command::StopRun, Scope::Desktop));
        }
        assert!(key_for(Command::StopRun, Scope::Desktop).is_some(), "the keymap gives the desktop a stop key");
    }
}
