//! The Windows shell around the pure modules: the notification-area icon (tray-icon), its custom Calm Charcoal popup
//! window (`hearth_popup`), balloons, and the message loop they need on the thread that made them. `follow` feeds it
//! from its own thread through a channel and a posted wake-up message, so the loop sleeps in `GetMessageW` between
//! changes.

mod balloon;
pub mod ffi;
mod hearth_popup;
mod launcher;
mod tray_icons;

use crate::feed::{at_work, Feed};
use crate::follow;
use crate::menu_model::{self, MenuAction};
use crate::notices::{self, Balloon, NoticeTracker};
use crate::trace;
use crate::tray_state::IconState;
use crate::view::TrayView;
use hearth_core::desktop_window::{self, DesktopWindow};
use hearth_core::os::startup;
use hearth_core::{HearthConfig, NoticeConfig};
use hearth_core::holder::{held_count, leave_all, stop_held};
use hearth_core::serve::Client;
use hearth_core::HearthPaths;
use hearth_popup::HearthPopup;
use launcher::{Launcher, Opened};
use std::sync::mpsc;
use std::time::Duration;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tray_icons::TrayIcons;

/// How long Hearth's window gets to close when quitting.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// Runs the tray until "Quit Hearth".
pub fn run(paths: HearthPaths) -> Result<(), String> {
    ffi::set_dpi_aware();
    let light_taskbar = ffi::light_taskbar();
    let icons = TrayIcons::new(ffi::small_icon_size(), light_taskbar)?;
    let startup_enabled = startup::is_enabled();
    let start = TrayView::starting(startup_enabled);
    // No native menu attached: right-click toggles Hearth's custom Calm Charcoal popup; left-click opens Hearth.
    let tray = TrayIconBuilder::new()
        .with_icon(icons.get(start.icon))
        .with_tooltip(&start.tooltip)
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| format!("tray icon: {e}"))?;

    // The icon's window made this thread's message queue, so background threads and the popup can post to it.
    let ui_thread = ffi::current_thread_id();
    let (popup_tx, popup_rx) = mpsc::channel::<MenuAction>();
    let popup = HearthPopup::new(&start.menu, popup_tx, ui_thread)?;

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
        light_taskbar,
        icons,
        popup,
        icon: start.icon,
        tooltip: start.tooltip,
        tracker: NoticeTracker::default(),
        launcher: Launcher::new(paths.hearth_state_dir.clone()),
        startup_enabled,
        awake: false,
        feed: None,
        paths,
        ui_thread,
        serve_tx,
        starting_serve: false,
        asking_to_quit: false,
    };
    while ffi::pump() {
        if ffi::take_theme_change() {
            app.follow_taskbar();
        }
        for action in popup_rx.try_iter() {
            if app.on_action(action) == Flow::Quit {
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
    /// The taskbar's colour `icons` was made for.
    light_taskbar: bool,
    icons: TrayIcons,
    popup: HearthPopup,
    /// The icon and tooltip shown, so each is set only when it changes.
    icon: IconState,
    tooltip: String,
    tracker: NoticeTracker,
    launcher: Launcher,
    /// Whether the tray's Run value is set, as the "Start with Windows" row shows it.
    startup_enabled: bool,
    /// The PC is being kept from sleeping.
    awake: bool,
    /// The newest feed, so the popup can be rebuilt when a setting changes; `None` before the first one.
    feed: Option<Feed>,
    paths: HearthPaths,
    ui_thread: u32,
    /// The serve-starting thread reports here, then wakes the loop.
    serve_tx: mpsc::Sender<Result<(), String>>,
    /// A start is under way, so a second click does not start another.
    starting_serve: bool,
    /// The popup asks whether to quit; news waits so it does not replace the question.
    asking_to_quit: bool,
}

impl App {
    /// Changes the icon when Windows goes from light to dark or back (the popup's window wakes the loop then).
    fn follow_taskbar(&mut self) {
        let light = ffi::light_taskbar();
        if light == self.light_taskbar {
            return;
        }
        self.light_taskbar = light;
        if let Ok(icons) = TrayIcons::new(ffi::small_icon_size(), light) {
            let _ = self.tray.set_icon(Some(icons.get(self.icon)));
            self.icons = icons;
        }
    }

    fn apply(&mut self, feed: Feed) {
        let told = match &feed {
            Feed::Live(obs) => self.tracker.observe(&obs.sessions),
            Feed::ServeDown => Vec::new(),
        };
        // Read each time: a change in Settings counts from the next news on.
        let config = HearthConfig::load(&self.paths);
        self.stay_awake(config.keep_awake && at_work(&feed));
        let view = TrayView::of_with_startup(&feed, self.startup_enabled);
        self.feed = Some(feed);
        if view.icon != self.icon && self.tray.set_icon(Some(self.icons.get(view.icon))).is_ok() {
            self.icon = view.icon;
        }
        if view.tooltip != self.tooltip && self.tray.set_tooltip(Some(view.tooltip.as_str())).is_ok() {
            self.tooltip = view.tooltip;
        }
        if !self.asking_to_quit {
            self.popup.set_entries(&view.menu);
        }
        if let Some(b) = notices::balloon(&notices::wanted(told, &config.notices, chrono::Local::now().time())) {
            self.show_notice(&b, &config.notices);
        }
    }

    /// Tells Windows once when it may not, and once when it may, sleep by itself.
    fn stay_awake(&mut self, awake: bool) {
        if awake != self.awake {
            self.awake = awake;
            ffi::keep_awake(awake);
        }
    }

    fn on_action(&mut self, action: MenuAction) -> Flow {
        trace::log(|| format!("click: popup {action:?}"));
        match action {
            MenuAction::Quit => match (DesktopWindow::find().map_or(0, |w| w.runs), held_count(&self.paths)) {
                (0, 0) => self.quit(),
                (ending, kept) => {
                    self.asking_to_quit = true;
                    self.popup.set_entries(&menu_model::quit_menu(ending, kept));
                    self.popup.show_again();
                    Flow::Continue
                }
            },
            MenuAction::QuitLetRun => self.quit(),
            MenuAction::QuitAnyway => {
                if !stop_held(&self.paths, CLOSE_WAIT) {
                    self.show_menu();
                    self.notify(&Balloon { title: "Hearth is still open".into(), body: "An agent did not stop.".into() });
                    return Flow::Continue;
                }
                self.quit()
            }
            MenuAction::KeepOpen => {
                self.show_menu();
                Flow::Continue
            }
            MenuAction::OpenHearth => {
                self.open(None);
                Flow::Continue
            }
            MenuAction::OpenSession(session) => {
                self.open(Some(&session));
                Flow::Continue
            }
            MenuAction::NewSession => {
                trace::log(|| "click: new session".into());
                let opened = self.launcher.open_compose();
                self.opened(opened);
                Flow::Continue
            }
            MenuAction::ToggleStartup => {
                self.toggle_startup();
                Flow::Continue
            }
            MenuAction::StartServe => {
                self.start_serve();
                Flow::Continue
            }
        }
    }

    fn toggle_startup(&mut self) {
        match startup::set(!self.startup_enabled) {
            Ok(now) => self.startup_enabled = now,
            Err(why) => {
                // Read back what the registry holds, so the row never claims a state it is not in.
                self.startup_enabled = startup::is_enabled();
                self.notify(&Balloon { title: "Start with Windows was not changed".into(), body: why });
            }
        }
        self.show_menu();
    }

    /// Puts the usual menu in the popup.
    fn show_menu(&mut self) {
        self.asking_to_quit = false;
        let view = match &self.feed {
            Some(feed) => TrayView::of_with_startup(feed, self.startup_enabled),
            None => TrayView::starting(self.startup_enabled),
        };
        self.popup.set_entries(&view.menu);
    }

    /// Closes Hearth's window, then the tray. `hearth serve` stays: agents and builds in other apps use its queue. Claude Code
    /// that only waited for the next message goes too: nobody is left to write one.
    fn quit(&mut self) -> Flow {
        if desktop_window::close_all(CLOSE_WAIT) {
            leave_all(&self.paths);
            return Flow::Quit;
        }
        self.show_menu();
        self.notify(&Balloon { title: "Hearth is still open".into(), body: "Its window did not close.".into() });
        Flow::Continue
    }

    /// Starts serve on its own thread: connecting waits for serve to answer, and the popup must not freeze meanwhile.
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
        match event {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                self.open(None);
            }
            TrayIconEvent::Click {
                button: MouseButton::Right,
                button_state: MouseButtonState::Up,
                position,
                ..
            } => {
                // A question left unanswered is dropped: the icon always opens the usual menu. Settings may have changed
                // whether Hearth starts with Windows.
                let startup = startup::is_enabled();
                if self.asking_to_quit || std::mem::replace(&mut self.startup_enabled, startup) != startup {
                    self.show_menu();
                }
                self.popup.toggle_at(position.x as i32, position.y as i32);
            }
            _ => {}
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
        self.show_notice(b, &NoticeConfig::default());
    }

    fn show_notice(&self, b: &Balloon, how: &NoticeConfig) {
        balloon::show(self.tray.window_handle() as *mut std::ffi::c_void, b, how.sound);
    }
}
