//! The app on a screen: a phone's, or a window on the PC for working on it.

#[cfg(not(any(windows, target_os = "android")))]
pub fn start() {
    eprintln!("this system has no window yet");
}

#[cfg(any(windows, target_os = "android"))]
pub use here::start;

#[cfg(any(windows, target_os = "android"))]
mod here {
    use crate::app::{App as Screens, Ask};
    use crate::link::{write_whole, Link};
    use hyperpane::platform::{self, App, Ctx, Insets, Options, SystemSettings, TitleBar};
    #[cfg(windows)]
    use hyperpane::widgets::Style;
    use hyperpane::widgets::{Ui, UiEvent};
    use std::path::PathBuf;
    use std::time::Instant;

    const TICK: usize = 1;
    /// How often it looks whether the PC said something.
    const TICK_MS: u32 = 120;

    struct Hearth {
        screens: Screens,
        link: Link,
        dir: PathBuf,
        second: Instant,
    }

    impl Hearth {
        fn ask(&mut self) {
            for ask in self.screens.asks() {
                match ask {
                    Ask::Pair(offer) => self.link.pair(offer, &phone_name(&self.dir)),
                    Ask::Talk(id) => self.screens.talk_number = self.link.talk(id.as_deref()),
                    Ask::Disconnect => {
                        self.link.disconnect();
                        let _ = std::fs::remove_file(self.dir.join("last.json"));
                    }
                }
            }
        }
        /// What another app shared with this one, once.
        fn shared(&mut self, ui: &mut Ui) {
            let file = self.dir.join("shared.txt");
            if let Ok(text) = std::fs::read_to_string(&file) {
                let _ = std::fs::remove_file(&file);
                self.screens.offered(ui, &text);
            }
        }
    }

    impl App for Hearth {
        fn event(&mut self, ui: &mut Ui, ev: UiEvent, _ctx: &Ctx) {
            self.screens.event(ui, ev);
            self.ask();
        }
        fn timer(&mut self, ui: &mut Ui, id: usize, _ctx: &Ctx) {
            if id != TICK {
                return;
            }
            let said = self.link.hear();
            self.screens.hear(ui, said);
            if self.second.elapsed().as_millis() >= 1_000 {
                self.second = Instant::now();
                self.screens.tick(ui);
                self.shared(ui);
            }
            self.ask();
        }
        fn back(&mut self, ui: &mut Ui, _ctx: &Ctx) -> bool {
            let used = self.screens.back(ui);
            self.ask();
            used
        }
        fn insets_changed(&mut self, ui: &mut Ui, insets: Insets, _ctx: &Ctx) {
            self.screens.keep_clear(ui, insets);
        }
        fn left_screen(&mut self, _ui: &mut Ui, _ctx: &Ctx) {
            if let Some(text) = self.screens.saved() {
                let _ = write_whole(&self.dir.join("last.json"), &text);
            }
        }
        /// Once before the first frame: from here on it listens.
        fn system_changed(&mut self, _ui: &mut Ui, _s: &SystemSettings, ctx: &Ctx) {
            ctx.set_timer(TICK, TICK_MS);
        }
    }

    /// The phone's name as its owner gave it, for the PC's list.
    fn phone_name(dir: &std::path::Path) -> String {
        let name = std::fs::read_to_string(dir.join("phone.txt")).unwrap_or_default();
        if name.trim().is_empty() { "Phone".into() } else { name.trim().to_string() }
    }

    pub fn start() {
        #[cfg(target_os = "android")]
        let dir = platform::data_dir();
        #[cfg(windows)]
        let dir = std::env::var_os("HEARTH_PHONE_DIR").map_or_else(|| std::env::temp_dir().join("hearth-phone"), PathBuf::from);
        let _ = std::fs::create_dir_all(&dir);
        let link = Link::new(&dir);
        let (mut ui, mut screens) = Screens::new(link.pc_name());
        if link.pc_name().is_some() {
            if let Ok(last) = std::fs::read_to_string(dir.join("last.json")) {
                screens.restore(&mut ui, &last);
            }
        }
        #[cfg(target_os = "android")]
        let bar = None::<TitleBar>;
        // The window for working on the app has no buttons of its own: Alt+F4 closes it.
        #[cfg(windows)]
        let bar = {
            ui.mouse_is_finger = true;
            let root = ui.root;
            let none = ui.column(root, Style::new().size(0.0, 0.0));
            TitleBar { height: 0.0, min: none, max: none, close: none }
        };
        let options = Options { title: "Hearth".into(), width: 412.0, height: 892.0, min_width: 320.0, min_height: 480.0, maximized: false };
        let _code = platform::run(options, ui, bar, Box::new(Hearth { screens, link, dir, second: Instant::now() }));
        #[cfg(windows)]
        std::process::exit(_code);
    }
}
