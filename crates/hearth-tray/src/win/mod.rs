//! The Windows shell around the pure modules: the notification-area icon (tray-icon), its menu (muda), balloons,
//! and the message loop they need on the thread that made them. `follow` feeds it from its own thread through a
//! channel and a posted wake-up message, so the loop sleeps in `GetMessageW` between changes.

mod balloon;
pub mod ffi;
mod launcher;
mod menu_view;
mod startup;
mod tray_icons;

use crate::feed::Feed;
use crate::follow;
use crate::menu_model::MenuAction;
use crate::notices::{self, Balloon, NoticeTracker};
use crate::trace;
use crate::tray_state::IconState;
use crate::view::TrayView;
use hearth_core::serve::Client;
use hearth_core::HearthPaths;
use launcher::{Launcher, Opened};
use menu_view::MenuView;
use muda::{MenuEvent, MenuId};
use std::sync::mpsc;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tray_icons::TrayIcons;

/// Runs the tray until "Quit tray".
pub fn run(paths: HearthPaths) -> Result<(), String> {
    ffi::set_dpi_aware();
    let icons = TrayIcons::new(ffi::small_icon_size())?;
    let startup_enabled = startup::is_enabled();
    let start = TrayView::starting(startup_enabled);
    let mut menu = MenuView::new(ffi::small_icon_size());
    menu.apply(&start.menu)?;
    // The menu opens on a right click; a left click opens Hearth itself, as Windows tray icons usually do.
    let tray = TrayIconBuilder::new()
        .with_icon(icons.get(start.icon))
        .with_tooltip(&start.tooltip)
        .with_menu(menu.context_menu())
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| format!("tray icon: {e}"))?;

    // The icon's window made this thread's message queue, so the follow thread can post to it from now on.
    let ui_thread = ffi::current_thread_id();
    let (tx, rx) = mpsc::channel::<Feed>();
    follow::spawn(paths.clone(), move |feed| {
        if tx.send(feed).is_err() {
            return false;
        }
        ffi::wake(ui_thread);
        true
    });
    let (serve_tx, serve_rx) = mpsc::channel::<Result<(), String>>();

    let mut app = App {
        tray,
        icons,
        menu,
        icon: start.icon,
        tooltip: start.tooltip,
        tracker: NoticeTracker::default(),
        launcher: Launcher::new(paths.hearth_state_dir.clone()),
        startup_enabled,
        feed: None,
        paths,
        ui_thread,
        serve_tx,
        starting_serve: false,
    };
    while ffi::pump() {
        for event in MenuEvent::receiver().try_iter() {
            if app.on_menu(&event.id) == Flow::Quit {
                return Ok(());
            }
        }
        // Drained every time: tray-icon queues every mouse move over the icon here.
        for event in TrayIconEvent::receiver().try_iter() {
            app.on_tray_event(&event);
        }
        // Each feed goes through the notice tracker in order; the view simply ends at the newest.
        for feed in rx.try_iter() {
            app.apply(feed);
        }
        for started in serve_rx.try_iter() {
            app.on_serve_started(started);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Quit,
}

struct App {
    tray: TrayIcon,
    icons: TrayIcons,
    menu: MenuView,
    /// The icon and tooltip shown, so each is set only when it changes.
    icon: IconState,
    tooltip: String,
    tracker: NoticeTracker,
    launcher: Launcher,
    /// Whether the tray's Run value is set, as the "Start with Windows" row shows it.
    startup_enabled: bool,
    /// The newest feed, so the menu can be rebuilt when a setting changes; `None` before the first one.
    feed: Option<Feed>,
    paths: HearthPaths,
    ui_thread: u32,
    /// The serve-starting thread reports here, then wakes the loop.
    serve_tx: mpsc::Sender<Result<(), String>>,
    /// A start is under way, so a second click does not start another.
    starting_serve: bool,
}

impl App {
    fn apply(&mut self, feed: Feed) {
        let told = match &feed {
            Feed::Live(obs) => self.tracker.observe(&obs.sessions),
            Feed::ServeDown => Vec::new(),
        };
        let view = TrayView::of_with_startup(&feed, self.startup_enabled);
        self.feed = Some(feed);
        if view.icon != self.icon && self.tray.set_icon(Some(self.icons.get(view.icon))).is_ok() {
            self.icon = view.icon;
        }
        if view.tooltip != self.tooltip && self.tray.set_tooltip(Some(view.tooltip.as_str())).is_ok() {
            self.tooltip = view.tooltip;
        }
        // A failed menu update leaves the old menu, which still works; the next change tries again.
        let _ = self.menu.apply(&view.menu);
        if let Some(b) = notices::balloon(&told) {
            self.notify(&b);
        }
    }

    fn on_menu(&mut self, id: &MenuId) -> Flow {
        let action = self.menu.action_for(id).cloned();
        trace::log(|| format!("click: menu {action:?}"));
        match action {
            Some(MenuAction::Quit) => Flow::Quit,
            Some(MenuAction::OpenHearth) => {
                self.open(None);
                Flow::Continue
            }
            Some(MenuAction::OpenSession(session)) => {
                self.open(Some(&session));
                Flow::Continue
            }
            Some(MenuAction::NewSession) => {
                trace::log(|| "click: new session".into());
                let opened = self.launcher.open_compose();
                self.opened(opened);
                Flow::Continue
            }
            Some(MenuAction::ToggleStartup) => {
                self.toggle_startup();
                Flow::Continue
            }
            Some(MenuAction::StartServe) => {
                self.start_serve();
                Flow::Continue
            }
            None => Flow::Continue,
        }
    }

    fn toggle_startup(&mut self) {
        match startup::toggle(self.startup_enabled) {
            Ok(now) => self.startup_enabled = now,
            Err(why) => {
                // Read back what the registry holds, so the row never claims a state it is not in.
                self.startup_enabled = startup::is_enabled();
                self.notify(&Balloon { title: "Start with Windows was not changed".into(), body: why });
            }
        }
        let view = match &self.feed {
            Some(feed) => TrayView::of_with_startup(feed, self.startup_enabled),
            None => TrayView::starting(self.startup_enabled),
        };
        let _ = self.menu.apply(&view.menu);
    }

    /// Starts serve on its own thread: connecting waits for serve to answer, and the menu must not freeze meanwhile.
    /// `follow` sees serve come up by itself; only a failure is told.
    fn start_serve(&mut self) {
        if self.starting_serve {
            return;
        }
        self.starting_serve = true;
        let (paths, tx, ui_thread) = (self.paths.clone(), self.serve_tx.clone(), self.ui_thread);
        std::thread::spawn(move || {
            let started = Client::connect_or_start(&paths).map(drop);
            if tx.send(started).is_ok() {
                ffi::wake(ui_thread);
            }
        });
    }

    fn on_serve_started(&mut self, started: Result<(), String>) {
        self.starting_serve = false;
        if let Err(why) = started {
            self.notify(&Balloon { title: "Hearth daemon did not start".into(), body: why });
        }
    }

    fn on_tray_event(&mut self, event: &TrayIconEvent) {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            self.open(None);
        }
    }

    fn open(&mut self, session: Option<&str>) {
        trace::log(|| format!("click: open {}", session.unwrap_or("Hearth")));
        let opened = self.launcher.open_hearth(session);
        self.opened(opened);
    }

    fn opened(&self, opened: Result<Opened, String>) {
        trace::log(|| format!("result: {opened:?}"));
        if let Err(why) = opened {
            self.notify(&Balloon { title: "Hearth could not open".into(), body: why });
        }
    }

    fn notify(&self, b: &Balloon) {
        balloon::show(self.tray.window_handle() as *mut std::ffi::c_void, b);
    }
}
