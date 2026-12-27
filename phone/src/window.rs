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
    use crate::link::{write_whole, Link, Said};
    use hyperpane::platform::{self, App, Ctx, Insets, Options, SystemSettings, TitleBar};
    #[cfg(windows)]
    use hyperpane::widgets::Style;
    use hyperpane::widgets::{Ui, UiEvent};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const TICK: usize = 1;
    /// How long a tapped notification's conversation is waited for: at the start the PC may not have answered yet.
    const OPEN_WITHIN: Duration = Duration::from_secs(10);
    /// How often it looks whether the PC said something.
    const TICK_MS: u32 = 120;

    struct Hearth {
        screens: Screens,
        /// One for each PC this phone knows.
        links: Vec<Link>,
        /// The one that is being connected.
        new: Option<Link>,
        dir: PathBuf,
        second: Instant,
        /// A tapped notification's PC and session, and since when they are wanted.
        open: Option<(String, String, Instant)>,
    }

    impl Hearth {
        fn ask(&mut self) {
            for ask in self.screens.asks() {
                match ask {
                    Ask::Pair(offer) => self.new = Some(Link::pair(&self.dir, offer, &phone_name(&self.dir))),
                    Ask::Talk(pc, id) => {
                        if let Some(link) = self.links.iter_mut().find(|l| l.key == pc) {
                            self.screens.talk_number = link.talk(id.as_deref());
                        }
                    }
                    Ask::Act { pc, path, mark, body } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.act(path, mark, body);
                        }
                    }
                    Ask::TryAgain(pc) => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.try_again();
                        }
                    }
                    Ask::Sessions(pc) => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.sessions();
                        }
                    }
                    Ask::Projects(pc) => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.projects();
                        }
                    }
                    Ask::Diff { pc, id, file } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.diff(&id, file.as_deref());
                        }
                    }
                    Ask::ProjectDiff { pc, project, file } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.project_diff(&project, file.as_deref());
                        }
                    }
                    Ask::ProjectFiles { pc, project, path } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.project_files(&project, &path);
                        }
                    }
                    Ask::ProjectFile { pc, project, path } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.project_file(&project, &path);
                        }
                    }
                    Ask::CleanWorktree { pc, project, branch, mark } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.clean_worktree(&project, &branch, mark);
                        }
                    }
                    Ask::Models(pc) => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.models();
                        }
                    }
                    Ask::NewSession { pc, mark, body } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.new_session(mark, body);
                        }
                    }
                    Ask::PlanLand { pc, project, branch } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.plan_land(&project, &branch);
                        }
                    }
                    Ask::LandWorktree { pc, project, branch, expected_head, expected_base_head, mark } => {
                        if let Some(link) = self.links.iter().find(|l| l.key == pc) {
                            link.land_worktree(&project, &branch, &expected_head, &expected_base_head, mark);
                        }
                    }
                    Ask::Disconnect(pc) => {
                        if let Some(at) = self.links.iter().position(|l| l.key == pc) {
                            self.links.remove(at).disconnect();
                        }
                        self.keep();
                    }
                }
            }
        }
        /// What is on the screen, for the next start.
        fn keep(&self) {
            let file = self.dir.join("last.json");
            let _ = match self.screens.saved() {
                Some(text) => write_whole(&file, &text),
                None => std::fs::remove_file(&file),
            };
        }
        fn hear(&mut self, ui: &mut Ui) {
            for link in &self.links {
                self.screens.hear(ui, &link.key, link.hear());
            }
            let Some(new) = &self.new else { return };
            let said = new.hear();
            let paired = said.iter().any(|s| matches!(s, Said::Paired(_)));
            let over = paired || said.iter().any(|s| matches!(s, Said::NotPaired(_)));
            self.screens.hear(ui, &new.key, said);
            if let Some(new) = self.new.take_if(|_| over).filter(|_| paired) {
                // A PC that was known already goes on over its new connection.
                self.links.retain(|l| l.key != new.key);
                self.links.push(new);
            }
        }
        /// The conversation a notification was tapped for.
        fn tapped(&mut self, ui: &mut Ui) {
            let file = self.dir.join("open.txt");
            if let Ok(text) = std::fs::read_to_string(&file) {
                let _ = std::fs::remove_file(&file);
                let mut lines = text.lines();
                self.open = lines.next().zip(lines.next()).map(|(pc, id)| (pc.to_string(), id.to_string(), Instant::now()));
            }
            if let Some((pc, id, since)) = &self.open {
                if self.screens.open(ui, pc, id) || since.elapsed() > OPEN_WITHIN {
                    self.open = None;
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
            // The PC's code, read by the camera.
            let file = self.dir.join("scanned.txt");
            if let Ok(text) = std::fs::read_to_string(&file) {
                let _ = std::fs::remove_file(&file);
                self.screens.scanned(ui, &text);
            }
        }
    }

    impl App for Hearth {
        fn event(&mut self, ui: &mut Ui, ev: UiEvent, _ctx: &Ctx) {
            // The person went on to something else: nothing is put in front of it later.
            if matches!(ev, UiEvent::Clicked(_)) {
                self.open = None;
            }
            self.screens.event(ui, ev);
            self.ask();
        }
        fn timer(&mut self, ui: &mut Ui, id: usize, _ctx: &Ctx) {
            if id != TICK {
                return;
            }
            self.hear(ui);
            self.tapped(ui);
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
            self.keep();
        }
        /// Once before the first frame: from here on it listens.
        fn system_changed(&mut self, _ui: &mut Ui, _s: &SystemSettings, ctx: &Ctx) {
            ctx.set_timer(TICK, TICK_MS);
        }
    }

    /// The phone's name as its owner gave it, for the PC's list.
    fn phone_name(dir: &Path) -> String {
        let name = std::fs::read_to_string(dir.join("phone.txt")).unwrap_or_default();
        if name.trim().is_empty() { "Phone".into() } else { name.trim().to_string() }
    }

    pub fn start() {
        #[cfg(target_os = "android")]
        let dir = platform::data_dir();
        #[cfg(windows)]
        let dir = std::env::var_os("HEARTH_PHONE_DIR").map_or_else(|| std::env::temp_dir().join("hearth-phone"), PathBuf::from);
        let _ = std::fs::create_dir_all(&dir);
        let links = Link::all(&dir);
        let (mut ui, mut screens) = Screens::new(links.iter().filter_map(|l| Some((l.key.clone(), l.pc_name()?))).collect());
        if let Ok(last) = std::fs::read_to_string(dir.join("last.json")) {
            screens.restore(&mut ui, &last);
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
        let _code = platform::run(options, ui, bar, Box::new(Hearth { screens, links, new: None, dir, second: Instant::now(), open: None }));
        #[cfg(windows)]
        std::process::exit(_code);
    }
}
