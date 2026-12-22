//! From one screen to the next: what each control does, and the work that runs beside the window. It knows nothing of
//! the window itself, so the tests go through whole installs with it.

use crate::agents::{self, Agent};
use crate::install::{self, Progress, Step, Stop, Wanted};
use crate::page::{self, Act, Facts, State};
use crate::payload::{Payload, PROGRAMS};
use crate::place::{check_folder, own_folder, Place};
use crate::running::{self, How, Window};
use crate::uninstall::{self, Uninstalled};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often Hearth's window is looked at while a screen shows what it does.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// What a control asks of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    Nothing,
    PickFolder,
    Close,
}

enum News {
    At(Step, f32),
    Installed(Result<Vec<String>, Stop>, Vec<(Agent, usize)>),
    Uninstalled(Result<Uninstalled, String>),
}

struct Job {
    news: Receiver<News>,
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    /// The screen it was started from: a cancel or "Try again" goes back there.
    back: State,
}

pub struct Flow {
    place: Arc<Place>,
    payload: Option<Arc<Payload>>,
    facts: Facts,
    state: State,
    job: Option<Job>,
    looking: Option<Receiver<Window>>,
    looked: Instant,
    /// The window was closed during an install: it closes once everything is back as it was.
    leaving: bool,
    /// This program itself, to be deleted once it has ended ([`crate::win::delete_after_exit`]).
    pub own_file: Option<(PathBuf, PathBuf)>,
}

impl Flow {
    pub fn new(place: Arc<Place>, payload: Option<Arc<Payload>>, facts: Facts, state: State) -> Flow {
        let mut flow = Flow { place, payload, facts, state, job: None, looking: None, looked: Instant::now(), leaving: false, own_file: None };
        if let Some(folder) = flow.watched().map(Path::to_path_buf) {
            let seen = running::look(&folder, &flow.place.paths);
            flow.saw(seen);
        }
        flow
    }

    pub fn page(&self) -> page::Page {
        page::page(&self.state, &self.facts)
    }

    /// Work is on its way that closing the window would cut in half.
    pub fn working(&self) -> bool {
        self.job.is_some()
    }

    /// The folder the dialog starts in.
    pub fn folder(&self) -> &Path {
        match &self.state {
            State::Ask { wanted, .. } => &wanted.folder,
            _ => &self.place.folder,
        }
    }

    pub fn picked(&mut self, folder: &Path) {
        if let State::Ask { wanted, problem } = &mut self.state {
            wanted.folder = own_folder(folder);
            *problem = check_folder(&wanted.folder).err();
        }
    }

    pub fn act(&mut self, act: Act) -> Wish {
        match (act, &mut self.state) {
            (Act::Close, _) => return Wish::Close,
            (Act::ChangeFolder, State::Ask { .. }) => return Wish::PickFolder,
            (Act::Startup, State::Ask { wanted, .. }) => wanted.startup ^= true,
            (Act::Path, State::Ask { wanted, .. }) => wanted.path ^= true,
            (Act::Tools, State::Ask { wanted, .. }) => wanted.tools ^= true,
            (Act::DeleteData, State::AskUninstall { delete_data, .. }) => *delete_data ^= true,
            (Act::Install, State::Ask { .. }) => self.ask_answered(),
            (Act::Update, State::Update { .. }) => self.install(How::WhenIdle),
            (Act::StopAndUpdate, State::Update { .. }) => self.install(How::Now),
            (Act::UpdateWhenDone, State::Update { waiting, .. }) => *waiting = true,
            (Act::Cancel, State::Update { waiting, .. }) => *waiting = false,
            (Act::Cancel, State::Working { cancelling, .. }) => {
                *cancelling = true;
                self.cancel();
            }
            (Act::Uninstall, State::AskUninstall { .. }) => self.uninstall(),
            (Act::Again, State::Failed { back, .. }) => self.state = (**back).clone(),
            (Act::Open, State::Done { .. }) => return self.open(),
            _ => {}
        }
        Wish::Nothing
    }

    /// The window was asked to close while it worked: as Cancel, and then it closes.
    pub fn leave(&mut self) {
        if matches!(self.state, State::Working { .. }) {
            self.leaving = true;
            self.act(Act::Cancel);
        }
    }

    /// Windows is signing out: stops the work and waits until everything is back as it was.
    pub fn stop_and_wait(&mut self) {
        self.cancel();
        if let Some(job) = self.job.take() {
            let _ = job.thread.join();
        }
    }

    fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Relaxed);
        }
    }

    fn open(&mut self) -> Wish {
        let desktop = self.place.installed_folder().join(PROGRAMS[0]);
        match self.place.outside.start(&desktop, &[]) {
            Ok(()) => Wish::Close,
            Err(why) => {
                if let State::Done { notes, .. } = &mut self.state {
                    *notes = vec![format!("It did not open ({why}).")];
                }
                Wish::Nothing
            }
        }
    }

    /// Install was pressed. A Hearth that already runs from the folder is asked about first.
    fn ask_answered(&mut self) {
        let State::Ask { wanted, problem } = &mut self.state else { return };
        *problem = check_folder(&wanted.folder).err();
        if problem.is_some() {
            return;
        }
        match running::look(&wanted.folder, &self.place.paths) {
            Window::Closed => self.install(How::WhenIdle),
            window => self.state = State::Update { wanted: wanted.clone(), from: None, window, waiting: false },
        }
    }

    fn install(&mut self, how: How) {
        let (State::Ask { wanted, .. } | State::Update { wanted, .. }) = &self.state else { return };
        let Some(payload) = self.payload.clone() else { return };
        let wanted = Wanted { how, ..wanted.clone() };
        let working = State::Working { wanted: wanted.clone(), step: Step::Check, done: 0.0, cancelling: false };
        let place = Arc::clone(&self.place);
        self.start(working, move |tell, cancel| {
            let progress = Progress { tell: &|step, done| tell(News::At(step, done)), cancel };
            let result = install::install(&place, &payload, &wanted, &progress);
            let found = if result.is_ok() { agents::found(&place) } else { Vec::new() };
            News::Installed(result, found)
        });
    }

    fn uninstall(&mut self) {
        let State::AskUninstall { from, delete_data, .. } = &self.state else { return };
        let (folder, delete_data, place) = (from.folder.clone(), *delete_data, Arc::clone(&self.place));
        self.start(State::Uninstalling, move |_, _| News::Uninstalled(uninstall::uninstall(&place, &folder, delete_data)));
    }

    /// Runs `work` on a thread of its own, so the window goes on painting; the last news is what it returns.
    fn start(&mut self, during: State, work: impl FnOnce(&dyn Fn(News), &AtomicBool) -> News + Send + 'static) {
        let (tx, news) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let thread = std::thread::spawn(move || {
            let tell = |n| drop(tx.send(n));
            let last = work(&tell, &cancelled);
            tell(last);
        });
        let mut back = std::mem::replace(&mut self.state, during);
        if let State::Update { waiting, .. } = &mut back {
            *waiting = false;
        }
        self.looking = None;
        self.job = Some(Job { news, cancel, thread, back });
    }

    /// Takes in what happened since the last call, several times a second. `true` in the second place: close now.
    pub fn tick(&mut self) -> (bool, bool) {
        let before = self.state.clone();
        self.hear_job();
        self.watch();
        (self.state != before, self.leaving && self.job.is_none())
    }

    fn hear_job(&mut self) {
        while let Some(job) = &self.job {
            let news = match job.news.try_recv() {
                Ok(n) => n,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => News::Uninstalled(Err("Setup stopped before it was done".into())),
            };
            if let News::At(at, part) = news {
                if let State::Working { step, done, .. } = &mut self.state {
                    (*step, *done) = (at, part);
                }
                continue;
            }
            let back = self.job.take().expect("the job that is heard").back;
            self.state = match news {
                News::Installed(Ok(notes), agents) => State::Done { agents, notes },
                News::Installed(Err(Stop::Cancelled), _) => back,
                News::Installed(Err(Stop::Failed(why)), _) | News::Uninstalled(Err(why)) => State::Failed { why, back: Box::new(back) },
                News::Uninstalled(Ok(done)) => {
                    self.own_file = done.own_file;
                    State::Uninstalled { notes: done.notes }
                }
                News::At(..) => unreachable!("handled above"),
            };
        }
    }

    /// The folder whose window the screen talks about.
    fn watched(&self) -> Option<&Path> {
        match &self.state {
            State::Update { wanted, .. } => Some(&wanted.folder),
            State::AskUninstall { from, .. } => Some(&from.folder),
            _ => None,
        }
    }

    /// Looks at Hearth's window now and then, beside the window's own thread: it asks about every program that runs.
    fn watch(&mut self) {
        if let Some(seen) = self.looking.as_ref().and_then(|l| l.try_recv().ok()) {
            self.looking = None;
            self.saw(seen);
        }
        let Some(folder) = self.watched().map(Path::to_path_buf) else { return };
        if self.looking.is_none() && self.looked.elapsed() >= LOOK_EVERY {
            self.looked = Instant::now();
            let (tx, rx) = channel();
            let place = Arc::clone(&self.place);
            std::thread::spawn(move || tx.send(running::look(&folder, &place.paths)));
            self.looking = Some(rx);
        }
    }

    fn saw(&mut self, seen: Window) {
        match &mut self.state {
            State::Update { window, waiting, .. } => {
                let go = *waiting && !seen.may_be_working();
                *window = seen;
                if go {
                    self.install(How::WhenIdle);
                }
            }
            State::AskUninstall { window, .. } => *window = seen,
            _ => {}
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::install::{installed, plan, Installed};
    use crate::payload::tests::packed;
    use crate::place::tests::TestPlace;
    use crate::registry;

    pub fn facts() -> Facts {
        Facts { version: "0.2.0".into(), size: 32 * 1024 * 1024, home: r"C:\Users\ana".into() }
    }

    fn flow(t: &TestPlace, version: &str) -> Flow {
        let payload = Payload::open(packed(version)).unwrap();
        let first = page::first(plan(&t.place, version), t.place.folder.clone());
        Flow::new(Arc::clone(&t.place), Some(Arc::new(payload)), Facts { version: version.into(), ..facts() }, first)
    }

    fn settle(f: &mut Flow) {
        let until = Instant::now() + Duration::from_secs(60);
        while f.working() && Instant::now() < until {
            f.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!f.working(), "still working after a minute");
    }

    #[test]
    fn install_open_update_and_uninstall() {
        let t = TestPlace::new();
        let mut f = flow(&t, "0.1.0");
        assert_eq!(f.page().title, "Install Hearth");
        assert_eq!(f.act(Act::ChangeFolder), Wish::PickFolder);
        let chosen = t.dir.path().join("Tools");
        f.picked(&chosen);
        f.act(Act::Path);
        f.act(Act::Install);
        assert!(f.working());
        settle(&mut f);
        assert_eq!(f.page().title, "Hearth is ready");
        let folder = chosen.join("Hearth");
        assert_eq!(installed(&t.place), Some(Installed { folder: folder.clone(), version: "0.1.0".into() }));
        assert_eq!(registry::get(&t.place.environment_key, "Path"), Ok(None), "it was unticked");
        t.said();
        assert_eq!(f.act(Act::Open), Wish::Close);
        assert_eq!(t.said(), ["start hearth-desktop.exe"]);

        let mut f = flow(&t, "0.2.0");
        assert_eq!(f.page().title, "Update Hearth to 0.2.0");
        f.act(Act::Update);
        settle(&mut f);
        assert_eq!(installed(&t.place).unwrap().version, "0.2.0");
        assert_eq!(flow(&t, "0.2.0").page().title, "Hearth 0.2.0 is installed");
        assert_eq!(flow(&t, "0.1.9").page().title, "You have a newer Hearth");

        let from = installed(&t.place).unwrap();
        let ask = State::AskUninstall { from, delete_data: false, tools: Vec::new(), window: Window::Closed };
        let mut f = Flow::new(Arc::clone(&t.place), None, facts(), ask);
        f.act(Act::Uninstall);
        settle(&mut f);
        assert_eq!(f.page().title, "Hearth is uninstalled");
        assert!(!folder.exists() && f.own_file.is_none());
    }

    #[test]
    fn a_folder_that_will_not_do_is_said_on_the_screen() {
        let t = TestPlace::new();
        let mut f = flow(&t, "0.2.0");
        f.picked(Path::new(r"\\server\share"));
        assert_eq!(f.act(Act::Install), Wish::Nothing);
        assert!(!f.working());
        assert!(matches!(f.page().parts.last(), Some(page::Part::Notice { .. })));
    }

    #[test]
    fn waiting_starts_the_update_once_the_agent_is_done() {
        let t = TestPlace::new();
        let mut f = flow(&t, "0.1.0");
        f.act(Act::Install);
        settle(&mut f);
        let mut f = flow(&t, "0.2.0");
        let busy = Window::Working { agents: 1, on: vec!["orchard: Fix the search order".into()] };
        f.saw(busy.clone());
        f.act(Act::UpdateWhenDone);
        f.saw(busy.clone());
        assert!(!f.working(), "it waits");
        f.act(Act::Cancel);
        f.saw(Window::Idle);
        assert!(!f.working(), "no longer waiting: nothing starts by itself");
        f.saw(busy);
        f.act(Act::UpdateWhenDone);
        f.saw(Window::Idle);
        assert!(f.working());
        settle(&mut f);
        assert_eq!(f.page().title, "Hearth is ready");
    }

    #[test]
    fn closing_the_window_undoes_and_then_closes() {
        let t = TestPlace::new();
        let mut f = flow(&t, "0.2.0");
        f.act(Act::Install);
        f.leave();
        assert!(f.page().buttons.is_empty(), "nothing more to press");
        settle(&mut f);
        assert_eq!(f.tick().1, true);
        // The cancel can come too late on a fast machine: then all of it is there, never half.
        let there = t.place.folder.join("hearth.exe").exists();
        assert_eq!(installed(&t.place).is_some(), there);
        assert_eq!(t.place.shortcut().exists(), there);
    }

    #[test]
    fn a_failure_can_be_tried_again() {
        let t = TestPlace::with(|p| p.start_menu = p.start_menu.join("not there"));
        let mut f = flow(&t, "0.2.0");
        f.act(Act::Install);
        settle(&mut f);
        assert_eq!(f.page().title, "Hearth was not installed");
        assert!(!t.place.folder.exists());
        std::fs::create_dir_all(&t.place.start_menu).unwrap();
        f.act(Act::Again);
        f.act(Act::Install);
        settle(&mut f);
        assert_eq!(f.page().title, "Hearth is ready");
    }
}
