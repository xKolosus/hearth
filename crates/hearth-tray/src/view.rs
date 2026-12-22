//! Everything the tray shows for one feed: the icon's badge, the tooltip and the menu. Pure; `win` applies only
//! the parts that changed.

use crate::feed::Feed;
use crate::menu_model::{live_menu, offline_menu, MenuEntry};
use crate::tray_state::{needs_you_phrase, Counts, IconState};

/// A notification-area tooltip holds 128 UTF-16 units with its terminating zero.
const TOOLTIP_UNITS: usize = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    pub icon: IconState,
    pub tooltip: String,
    pub menu: Vec<MenuEntry>,
}

impl TrayView {
    /// Before `follow` has said anything.
    pub fn starting(startup_enabled: bool) -> TrayView {
        TrayView {
            icon: IconState::Normal,
            tooltip: "Hearth: connecting to serve…".into(),
            menu: offline_menu("Connecting to hearth serve…", startup_enabled),
        }
    }

    /// The view with "Start with Windows" shown off; see `of_with_startup`. The shell passes its real setting, so
    /// outside tests nothing calls this yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn of(feed: &Feed) -> TrayView {
        TrayView::of_with_startup(feed, false)
    }

    pub fn of_with_startup(feed: &Feed, startup_enabled: bool) -> TrayView {
        match feed {
            Feed::ServeDown => TrayView {
                icon: IconState::Normal,
                tooltip: "Hearth: serve not running".into(),
                menu: offline_menu("hearth serve is not running", startup_enabled),
            },
            Feed::Live(obs) => {
                let counts = Counts::of(&obs.sessions, obs.unread_mail);
                TrayView {
                    icon: IconState::of(&counts),
                    tooltip: tooltip(&counts),
                    menu: live_menu(obs, startup_enabled),
                }
            }
        }
    }
}

/// "Hearth: 3 live, 1 needs you, 2 unread in agent chat", leaving out what is zero.
pub fn tooltip(c: &Counts) -> String {
    let mut parts = Vec::new();
    if c.live > 0 {
        parts.push(format!("{} live", c.live));
    }
    if c.needs_you > 0 {
        parts.push(needs_you_phrase(c.needs_you));
    }
    if c.unread_mail > 0 {
        parts.push(format!("{} unread in agent chat", c.unread_mail));
    }
    let text = if parts.is_empty() { "Hearth: all quiet".to_string() } else { format!("Hearth: {}", parts.join(", ")) };
    clip_utf16(&text, TOOLTIP_UNITS)
}

/// At most `units` UTF-16 units, never splitting a character.
pub fn clip_utf16(text: &str, units: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for ch in text.chars() {
        used += ch.len_utf16();
        if used > units {
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anvil_line::AnvilLine;
    use crate::feed::Observation;
    use crate::tray_state::tests::view;
    use crate::tray_state::{Activity, Ask};

    #[test]
    fn the_tooltip_counts_live_waiting_and_mail() {
        let c = Counts { live: 3, needs_you: 1, unread_mail: 2 };
        assert_eq!(tooltip(&c), "Hearth: 3 live, 1 needs you, 2 unread in agent chat");
        assert_eq!(tooltip(&Counts { needs_you: 2, ..Counts::default() }), "Hearth: 2 need you");
        assert_eq!(tooltip(&Counts::default()), "Hearth: all quiet");
    }

    #[test]
    fn a_feed_sets_icon_tooltip_and_menu_together() {
        let live = Feed::Live(Observation {
            sessions: vec![view("n", Activity::NeedsYou(Ask::Question)), view("w", Activity::Working)],
            anvil: AnvilLine::default(),
            unread_mail: 0,
            quota: Vec::new(),
        });
        let v = TrayView::of(&live);
        assert_eq!(v.icon, IconState::NeedsYou);
        assert_eq!(v.tooltip, "Hearth: 1 live, 1 needs you");
        assert_eq!(v.menu[0], MenuEntry::Heading("Needs you (1)".into()));

        let down = TrayView::of(&Feed::ServeDown);
        assert_eq!((down.icon, down.tooltip.as_str()), (IconState::Normal, "Hearth: serve not running"));
        assert_ne!(TrayView::starting(false), down);
    }

    #[test]
    fn of_shows_startup_off_and_of_with_startup_passes_it_through() {
        use crate::menu_model::MenuAction;
        let startup_label = |v: &TrayView| {
            v.menu.iter().find(|e| e.action() == Some(&MenuAction::ToggleStartup)).and_then(|e| e.label()).map(String::from)
        };
        let down = Feed::ServeDown;
        assert_eq!(TrayView::of(&down), TrayView::of_with_startup(&down, false));
        assert_eq!(startup_label(&TrayView::of(&down)).as_deref(), Some("Start with Windows"));
        assert_eq!(startup_label(&TrayView::of_with_startup(&down, true)).as_deref(), Some("Start with Windows (On)"));
        assert_eq!(startup_label(&TrayView::starting(true)).as_deref(), Some("Start with Windows (On)"));
        let offers_serve = TrayView::of(&down).menu.iter().any(|e| e.action() == Some(&MenuAction::StartServe));
        assert!(offers_serve, "a down serve can be started from the menu");
    }

    #[test]
    fn clipping_counts_utf16_units_and_keeps_characters_whole() {
        assert_eq!(clip_utf16("abc", 2), "ab");
        assert_eq!(clip_utf16("a😀b", 2), "a", "the emoji takes two units and does not fit");
        assert_eq!(clip_utf16("a😀b", 3), "a😀");
        assert_eq!(clip_utf16(&"x".repeat(300), TOOLTIP_UNITS).len(), TOOLTIP_UNITS);
    }
}
