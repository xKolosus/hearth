//! The tray menu as data: what rows it has and what clicking each does. Pure; `win::menu_view` mirrors it into a
//! real menu, and only when it differs from the one shown.

use crate::feed::Observation;
use crate::tray_state::{Activity, SessionView};
use hearth_core::truncate_clean;

/// Session rows per section (needs you, running, waiting); the rest are one "+N more in Hearth" row.
pub const MAX_NEEDS_YOU: usize = 8;
pub const MAX_RUNNING: usize = 6;
pub const MAX_WAITING: usize = 5;
/// Longest menu text, so the menu stays narrow.
const LABEL_CHARS: usize = 72;
/// Menu row ids are "<prefix><row>": rows are reused across menu changes (see `win::menu_view`), so an id names a
/// position and the action comes from the model shown.
#[cfg_attr(not(test), allow(dead_code))]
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
    /// Close Hearth's window and the tray. Anvil's queue keeps going (`hearth serve` is left alone).
    Quit,
    /// The answers to `quit_menu`.
    QuitAnyway,
    QuitLetRun,
    KeepOpen,
}

/// The status dot drawn beside a session row (`icon_art::dot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dot {
    /// Needs you.
    Ember,
    /// Running.
    Green,
    /// Open and waiting for a prompt.
    Steel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A section title, greyed.
    Heading(String),
    Item { label: String, action: MenuAction, dot: Option<Dot> },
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
        MenuEntry::Item { label: menu_text(text), action, dot: None }
    }

    /// The row's text; `None` for a separator.
    #[cfg_attr(not(test), allow(dead_code))]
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

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn dot(&self) -> Option<Dot> {
        match self {
            MenuEntry::Item { dot, .. } => *dot,
            _ => None,
        }
    }
}

/// One section of session rows.
struct Section<'a> {
    title: &'static str,
    cap: usize,
    dot: Dot,
    sessions: Vec<&'a SessionView>,
}

/// The menu while serve answers: who needs Cosmin, what runs, what waits open, then quota, Anvil and mail, then the
/// fixed actions.
pub fn live_menu(obs: &Observation, startup_enabled: bool) -> Vec<MenuEntry> {
    let sections = [
        Section { title: "Needs you", cap: MAX_NEEDS_YOU, dot: Dot::Ember, sessions: newest_first(obs, SessionView::needs_you) },
        Section { title: "Running", cap: MAX_RUNNING, dot: Dot::Green, sessions: newest_first(obs, SessionView::is_working) },
        Section { title: "Idle", cap: MAX_WAITING, dot: Dot::Steel, sessions: newest_first(obs, SessionView::is_open) },
    ];
    // Provider tags only when the rows come from more than one provider.
    let mut providers = sections.iter().flat_map(|s| s.sessions.iter().map(|v| v.provider));
    let first = providers.next();
    let tagged = providers.any(|p| Some(p) != first);
    let mut out = Vec::new();
    for section in &sections {
        session_rows(&mut out, section, tagged);
    }
    if out.is_empty() {
        out.push(MenuEntry::note("No session is open"));
    }
    out.push(MenuEntry::Separator);
    for line in &obs.quota {
        out.push(MenuEntry::note(line));
    }
    out.push(MenuEntry::note(&obs.anvil.label()));
    if obs.unread_mail > 0 {
        out.push(MenuEntry::note(&format!("{} unread in agent chat", obs.unread_mail)));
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

/// Asked in the popup before a quit while agents answer: `ending` of them would end with Hearth's window, and `kept`
/// go on without it unless they are stopped.
pub fn quit_menu(ending: usize, kept: usize) -> Vec<MenuEntry> {
    let runs = ending + kept;
    let (who, stop) = match runs {
        1 => ("1 agent is still answering".to_string(), "Quit and stop it"),
        n => (format!("{n} agents are still answering"), "Quit and stop them"),
    };
    let let_run = MenuEntry::item(if runs == 1 { "Quit, let it finish" } else { "Quit, let them finish" }, MenuAction::QuitLetRun);
    let mut out = vec![
        MenuEntry::heading("Quit Hearth?"),
        MenuEntry::note(&who),
        MenuEntry::note("Jobs in the queue keep going"),
        MenuEntry::Separator,
        MenuEntry::item("Keep Hearth open", MenuAction::KeepOpen),
    ];
    if ending == 0 {
        out.push(let_run);
    }
    out.push(MenuEntry::item(stop, MenuAction::QuitAnyway));
    out
}

fn push_actions(out: &mut Vec<MenuEntry>, startup_enabled: bool) {
    out.push(MenuEntry::item("Open Hearth", MenuAction::OpenHearth));
    out.push(MenuEntry::item("New Session...", MenuAction::NewSession));
    let startup = if startup_enabled { "Start with Windows (On)" } else { "Start with Windows" };
    out.push(MenuEntry::item(startup, MenuAction::ToggleStartup));
    out.push(MenuEntry::item("Quit Hearth", MenuAction::Quit));
}

fn newest_first(obs: &Observation, keep: impl Fn(&SessionView) -> bool) -> Vec<&SessionView> {
    let mut v: Vec<&SessionView> = obs.sessions.iter().filter(|s| keep(s)).collect();
    v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    v
}

fn session_rows(out: &mut Vec<MenuEntry>, section: &Section<'_>, tagged: bool) {
    if section.sessions.is_empty() {
        return;
    }
    out.push(MenuEntry::heading(&format!("{} ({})", section.title, section.sessions.len())));
    for s in section.sessions.iter().take(section.cap) {
        let label = match s.activity {
            Activity::NeedsYou(ask) => format!("{} ({})", s.label(tagged), ask.word()),
            _ => s.label(tagged),
        };
        out.push(MenuEntry::Item {
            label: menu_text(&label),
            action: MenuAction::OpenSession(s.id.clone()),
            dot: Some(section.dot),
        });
    }
    if section.sessions.len() > section.cap {
        let more = format!("+{} more in Hearth", section.sessions.len() - section.cap);
        out.push(MenuEntry::item(&more, MenuAction::OpenHearth));
    }
}

/// One line, clipped, with `&` doubled: Windows menus read a single `&` as a mnemonic marker.
fn menu_text(text: &str) -> String {
    truncate_clean(text, LABEL_CHARS).replace('&', "&&")
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn row_id(row: usize) -> String {
    format!("{ROW_PREFIX}{row}")
}

#[cfg_attr(not(test), allow(dead_code))]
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
    use hearth_core::Provider;

    fn obs(sessions: Vec<SessionView>) -> Observation {
        Observation { sessions, anvil: AnvilLine::default(), unread_mail: 0, quota: Vec::new() }
    }

    fn labels(menu: &[MenuEntry]) -> Vec<String> {
        menu.iter().map(|e| e.label().unwrap_or("---").to_string()).collect()
    }

    #[test]
    fn the_menu_runs_needs_you_running_waiting_then_quota_anvil_mail_and_the_actions() {
        let mut o = obs(vec![
            view("i", Activity::Idle),
            view("w", Activity::Working),
            view("o", Activity::Open),
            view("f", Activity::Failed),
            view("n", Activity::NeedsYou(Ask::Permission)),
        ]);
        o.unread_mail = 2;
        o.quota = vec!["CLAUDE quota: 5h 40% (2h) · Wk 70%".into()];
        let menu = live_menu(&o, false);
        assert_eq!(
            labels(&menu),
            vec![
                "Needs you (1)",
                "hearth · title of n (permission)",
                "Running (1)",
                "hearth · title of w",
                "Idle (1)",
                "hearth · title of o",
                "---",
                "CLAUDE quota: 5h 40% (2h) · Wk 70%",
                "Anvil: idle",
                "2 unread in agent chat",
                "---",
                "Open Hearth",
                "New Session...",
                "Start with Windows",
                "Quit Hearth",
            ]
        );
        assert_eq!(menu[1].action(), Some(&MenuAction::OpenSession("n".into())));
        assert_eq!(menu[3].action(), Some(&MenuAction::OpenSession("w".into())));
        assert_eq!(menu[5].action(), Some(&MenuAction::OpenSession("o".into())));
        let dots: Vec<Option<Dot>> = menu.iter().take(6).map(MenuEntry::dot).collect();
        assert_eq!(dots, vec![None, Some(Dot::Ember), None, Some(Dot::Green), None, Some(Dot::Steel)]);
        assert_eq!(menu[0].action(), None);
        assert_eq!(menu.last().and_then(MenuEntry::action), Some(&MenuAction::Quit));
        assert!(menu.iter().skip(6).all(|e| e.dot().is_none()), "only session rows carry a dot");
    }

    #[test]
    fn quitting_asks_first_when_it_would_cut_an_agent_off() {
        let one = quit_menu(1, 0);
        assert_eq!(labels(&one), vec![
            "Quit Hearth?",
            "1 agent is still answering",
            "Jobs in the queue keep going",
            "---",
            "Keep Hearth open",
            "Quit and stop it",
        ]);
        assert_eq!(one[4].action(), Some(&MenuAction::KeepOpen));
        assert_eq!(one[5].action(), Some(&MenuAction::QuitAnyway));
        assert_eq!(labels(&quit_menu(2, 1))[1], "3 agents are still answering");
        let kept = quit_menu(0, 2);
        assert_eq!(labels(&kept)[4..], ["Keep Hearth open", "Quit, let them finish", "Quit and stop them"]);
        assert_eq!(kept[5].action(), Some(&MenuAction::QuitLetRun));
        assert_eq!(quit_menu(1, 2).len(), 6, "no promise that one of them would not keep");
    }

    #[test]
    fn a_quiet_machine_says_so() {
        let menu = live_menu(&obs(vec![view("i", Activity::Idle)]), false);
        assert_eq!(labels(&menu)[0], "No session is open");
        assert_eq!(labels(&offline_menu("hearth serve is not running", false)), vec![
            "hearth serve is not running",
            "Start Hearth daemon",
            "---",
            "Open Hearth",
            "New Session...",
            "Start with Windows",
            "Quit Hearth",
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
    fn provider_tags_show_only_when_the_rows_mix_providers() {
        let mut c = view("c", Activity::Working);
        c.provider = Provider::Anthropic;
        let mut g = view("g", Activity::Open);
        g.provider = Provider::Groq;
        let menu = live_menu(&obs(vec![c.clone(), g]), false);
        assert_eq!(menu[1].label(), Some("[CLAUDE] hearth · title of c"));
        assert_eq!(menu[3].label(), Some("[GROQ] hearth · title of g"));
        let mut c2 = view("c2", Activity::Open);
        c2.provider = Provider::Anthropic;
        let menu = live_menu(&obs(vec![c, c2]), false);
        assert_eq!(menu[1].label(), Some("hearth · title of c"));
    }

    #[test]
    fn sections_are_capped_newest_first_and_the_rest_opens_hearth() {
        let now = Utc::now();
        let many = |activity, n: usize| -> Vec<SessionView> {
            (0..n)
                .map(|i| {
                    let mut v = view(&format!("{activity:?}{i}"), activity);
                    v.updated_at = Some(now - Duration::seconds(i as i64));
                    v
                })
                .collect()
        };
        let mut sessions = many(Activity::NeedsYou(Ask::Question), MAX_NEEDS_YOU + 1);
        sessions.extend(many(Activity::Working, MAX_RUNNING + 2));
        sessions.extend(many(Activity::Open, MAX_WAITING + 3));
        let menu = live_menu(&obs(sessions), false);
        let rows = |dot| menu.iter().filter(|e| e.dot() == Some(dot)).count();
        assert_eq!((rows(Dot::Ember), rows(Dot::Green), rows(Dot::Steel)), (MAX_NEEDS_YOU, MAX_RUNNING, MAX_WAITING));
        let mores: Vec<MenuEntry> =
            menu.iter().filter(|e| e.label().is_some_and(|l| l.contains("more in"))).cloned().collect();
        assert_eq!(labels(&mores), vec![
            "+1 more in Hearth",
            "+2 more in Hearth",
            "+3 more in Hearth",
        ]);
        assert!(mores.iter().all(|e| e.action() == Some(&MenuAction::OpenHearth)));
        assert_eq!(menu[0], MenuEntry::Heading(format!("Needs you ({})", MAX_NEEDS_YOU + 1)));
        assert_eq!(menu[1].action(), Some(&MenuAction::OpenSession(format!("{:?}0", Activity::NeedsYou(Ask::Question)))));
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
