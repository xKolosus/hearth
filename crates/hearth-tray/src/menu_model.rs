//! The tray menu as data: what rows it has and what clicking each does. Pure; `win::menu_view` mirrors it into a
//! real menu, and only when it differs from the one shown.

use crate::feed::Observation;
use crate::tray_state::{Activity, SessionView};
use hearth_core::truncate_clean;

/// Session rows per section; the rest are counted in a "+N more" line.
pub const MAX_ROWS: usize = 8;
/// Longest menu text, so the menu stays narrow.
const LABEL_CHARS: usize = 72;
/// Menu row ids are "<prefix><row>": rows are reused across menu changes (see `win::menu_view`), so an id names a
/// position and the action comes from the model shown.
const ROW_PREFIX: &str = "hearth-tray-row-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Open Hearth on this session.
    OpenSession(String),
    OpenHearth,
    /// Open Hearth's composer for a new session.
    NewSession,
    /// Start `hearth serve` when it is not running.
    StartServe,
    /// Turn starting the tray at Windows sign-in on or off.
    ToggleStartup,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A section title, greyed.
    Heading(String),
    Item { label: String, action: MenuAction },
    /// A line of information, greyed.
    Note(String),
    Separator,
}

impl MenuEntry {
    fn heading(text: &str) -> MenuEntry {
        MenuEntry::Heading(menu_text(text))
    }

    fn note(text: &str) -> MenuEntry {
        MenuEntry::Note(menu_text(text))
    }

    fn item(text: &str, action: MenuAction) -> MenuEntry {
        MenuEntry::Item { label: menu_text(text), action }
    }

    /// The row's text; `None` for a separator.
    pub fn label(&self) -> Option<&str> {
        match self {
            MenuEntry::Heading(t) | MenuEntry::Note(t) | MenuEntry::Item { label: t, .. } => Some(t.as_str()),
            MenuEntry::Separator => None,
        }
    }

    pub fn action(&self) -> Option<&MenuAction> {
        match self {
            MenuEntry::Item { action, .. } => Some(action),
            _ => None,
        }
    }
}

/// The menu while serve answers: who needs Cosmin, what is live, Anvil, mail, then the fixed actions.
pub fn live_menu(obs: &Observation, startup_enabled: bool) -> Vec<MenuEntry> {
    let needs = newest_first(obs.sessions.iter().filter(|s| s.needs_you()));
    let working = newest_first(obs.sessions.iter().filter(|s| s.is_working()));
    let mut out = Vec::new();
    if !needs.is_empty() {
        out.push(MenuEntry::heading(&format!("Needs you ({})", needs.len())));
        session_rows(&mut out, &needs, |s| match s.activity {
            Activity::NeedsYou(ask) => format!("{} ({})", s.label(), ask.word()),
            _ => s.label(),
        });
    }
    if !working.is_empty() {
        out.push(MenuEntry::heading(&format!("Live ({})", working.len())));
        session_rows(&mut out, &working, SessionView::label);
    }
    if needs.is_empty() && working.is_empty() {
        out.push(MenuEntry::note("No session is live"));
    }
    out.push(MenuEntry::Separator);
    out.push(MenuEntry::note(&obs.anvil.label()));
    if obs.unread_mail > 0 {
        out.push(MenuEntry::note(&format!("{} unread mail", obs.unread_mail)));
    }
    out.push(MenuEntry::Separator);
    push_actions(&mut out, startup_enabled);
    out
}

/// The menu while there is nothing live to show: one line saying why, a way to start serve, then the fixed actions.
pub fn offline_menu(why: &str, startup_enabled: bool) -> Vec<MenuEntry> {
    let mut out = vec![
        MenuEntry::note(why),
        MenuEntry::item("Start Hearth daemon", MenuAction::StartServe),
        MenuEntry::Separator,
    ];
    push_actions(&mut out, startup_enabled);
    out
}

fn push_actions(out: &mut Vec<MenuEntry>, startup_enabled: bool) {
    out.push(MenuEntry::item("Open Hearth", MenuAction::OpenHearth));
    out.push(MenuEntry::item("New Session...", MenuAction::NewSession));
    let startup = if startup_enabled { "Start with Windows (On)" } else { "Start with Windows" };
    out.push(MenuEntry::item(startup, MenuAction::ToggleStartup));
    out.push(MenuEntry::item("Quit tray", MenuAction::Quit));
}

fn newest_first<'a>(sessions: impl Iterator<Item = &'a SessionView>) -> Vec<&'a SessionView> {
    let mut v: Vec<&SessionView> = sessions.collect();
    v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    v
}

fn session_rows(out: &mut Vec<MenuEntry>, sessions: &[&SessionView], label: impl Fn(&SessionView) -> String) {
    for s in sessions.iter().take(MAX_ROWS) {
        out.push(MenuEntry::item(&label(s), MenuAction::OpenSession(s.id.clone())));
    }
    if sessions.len() > MAX_ROWS {
        out.push(MenuEntry::note(&format!("+{} more in Hearth", sessions.len() - MAX_ROWS)));
    }
}

/// One line, clipped, with `&` doubled: Windows menus read a single `&` as a mnemonic marker.
fn menu_text(text: &str) -> String {
    truncate_clean(text, LABEL_CHARS).replace('&', "&&")
}

pub fn row_id(row: usize) -> String {
    format!("{ROW_PREFIX}{row}")
}

pub fn row_of(id: &str) -> Option<usize> {
    id.strip_prefix(ROW_PREFIX)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anvil_line::AnvilLine;
    use crate::tray_state::tests::view;
    use crate::tray_state::Ask;
    use chrono::{Duration, Utc};

    fn obs(sessions: Vec<SessionView>) -> Observation {
        Observation { sessions, anvil: AnvilLine::default(), unread_mail: 0 }
    }

    fn labels(menu: &[MenuEntry]) -> Vec<String> {
        menu.iter().map(|e| e.label().unwrap_or("---").to_string()).collect()
    }

    #[test]
    fn sessions_needing_you_come_first_then_live_ones_then_anvil_and_the_actions() {
        let mut mail = obs(vec![
            view("i", Activity::Idle),
            view("w", Activity::Working),
            view("n", Activity::NeedsYou(Ask::Permission)),
        ]);
        mail.unread_mail = 2;
        let menu = live_menu(&mail, false);
        assert_eq!(
            labels(&menu),
            vec![
                "Needs you (1)",
                "[AGY] hearth · title of n (permission)",
                "Live (1)",
                "[AGY] hearth · title of w",
                "---",
                "Anvil: idle",
                "2 unread mail",
                "---",
                "Open Hearth",
                "New Session...",
                "Start with Windows",
                "Quit tray",
            ]
        );
        assert_eq!(menu[1].action(), Some(&MenuAction::OpenSession("n".into())));
        assert_eq!(menu[3].action(), Some(&MenuAction::OpenSession("w".into())));
        assert_eq!(menu[0].action(), None);
        assert_eq!(menu.last().and_then(MenuEntry::action), Some(&MenuAction::Quit));
    }

    #[test]
    fn a_quiet_machine_says_so() {
        let menu = live_menu(&obs(vec![view("i", Activity::Idle)]), false);
        assert_eq!(labels(&menu)[0], "No session is live");
        assert_eq!(labels(&offline_menu("hearth serve is not running", false)), vec![
            "hearth serve is not running",
            "Start Hearth daemon",
            "---",
            "Open Hearth",
            "New Session...",
            "Start with Windows",
            "Quit tray",
        ]);
    }

    fn row<'a>(menu: &'a [MenuEntry], action: &MenuAction) -> Option<&'a MenuEntry> {
        menu.iter().find(|e| e.action() == Some(action))
    }

    #[test]
    fn start_serve_is_offered_only_while_serve_is_down() {
        let down = offline_menu("hearth serve is not running", false);
        assert_eq!(row(&down, &MenuAction::StartServe).and_then(MenuEntry::label), Some("Start Hearth daemon"));
        let live = live_menu(&obs(vec![view("w", Activity::Working)]), false);
        assert!(row(&live, &MenuAction::StartServe).is_none());
    }

    #[test]
    fn new_session_sits_right_below_open_hearth() {
        for menu in [live_menu(&obs(vec![]), false), offline_menu("down", true)] {
            let open = menu.iter().position(|e| e.action() == Some(&MenuAction::OpenHearth)).unwrap();
            assert_eq!(menu[open + 1].action(), Some(&MenuAction::NewSession));
            assert_eq!(menu[open + 1].label(), Some("New Session..."));
        }
    }

    #[test]
    fn the_startup_row_says_whether_it_is_on() {
        let label = |on: bool| {
            let menu = live_menu(&obs(vec![]), on);
            row(&menu, &MenuAction::ToggleStartup).and_then(MenuEntry::label).map(str::to_string)
        };
        assert_eq!(label(true).as_deref(), Some("Start with Windows (On)"));
        assert_eq!(label(false).as_deref(), Some("Start with Windows"));
        let off = offline_menu("down", true);
        assert_eq!(row(&off, &MenuAction::ToggleStartup).and_then(MenuEntry::label), Some("Start with Windows (On)"));
    }

    #[test]
    fn session_rows_carry_their_provider_tag() {
        let mut c = view("c", Activity::Working);
        c.provider = hearth_core::Provider::Anthropic;
        let mut g = view("g", Activity::Working);
        g.provider = hearth_core::Provider::Groq;
        g.updated_at = c.updated_at.map(|t| t - Duration::seconds(1));
        let menu = live_menu(&obs(vec![c, g]), false);
        assert_eq!(menu[1].label(), Some("[CLAUDE] hearth · title of c"));
        assert_eq!(menu[2].label(), Some("[GROQ] hearth · title of g"));
    }

    #[test]
    fn long_sections_are_capped_newest_first() {
        let now = Utc::now();
        let sessions: Vec<SessionView> = (0..MAX_ROWS + 2)
            .map(|i| {
                let mut v = view(&format!("w{i}"), Activity::Working);
                v.updated_at = Some(now - Duration::seconds(i as i64));
                v
            })
            .collect();
        let menu = live_menu(&obs(sessions), false);
        assert_eq!(menu[0], MenuEntry::Heading(format!("Live ({})", MAX_ROWS + 2)));
        assert_eq!(menu[1].action(), Some(&MenuAction::OpenSession("w0".into())));
        assert_eq!(menu[MAX_ROWS + 1], MenuEntry::Note("+2 more in Hearth".into()));
    }

    #[test]
    fn ampersands_are_doubled_and_long_titles_clipped() {
        let mut v = view("a", Activity::Working);
        v.title = "Fix R&D\tlog ".repeat(20);
        let menu = live_menu(&obs(vec![v]), false);
        let row = menu[1].label().unwrap();
        assert!(row.contains("R&&D"));
        assert!(!row.contains('\t'));
        assert!(row.chars().count() <= LABEL_CHARS + 1 + 8, "clipped: {row}");
    }

    #[test]
    fn row_ids_round_trip_and_reject_strangers() {
        assert_eq!(row_of(&row_id(7)), Some(7));
        assert_eq!(row_of("12"), None);
        assert_eq!(row_of("hearth-tray-row-x"), None);
    }
}
