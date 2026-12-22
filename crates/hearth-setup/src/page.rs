//! What each screen says, as plain data: the words, the controls and what they do. [`crate::draw`] puts a page on the
//! window; the tests read it.

use crate::agents::Agent;
use crate::install::{Installed, Plan, Step, Wanted};
use crate::running::Window;
use std::path::{Path, PathBuf};

/// What a control does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Startup,
    Path,
    Tools,
    DeleteData,
    ChangeFolder,
    Install,
    Update,
    UpdateWhenDone,
    StopAndUpdate,
    Uninstall,
    Cancel,
    Again,
    Open,
    Close,
}

impl Act {
    /// A box to tick: Space turns it, Enter still presses the page's main button.
    pub fn is_tick(self) -> bool {
        matches!(self, Act::Startup | Act::Path | Act::Tools | Act::DeleteData)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Done,
    Now,
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Amber,
    Red,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// `command`: a word of the title that is typed in a terminal, set in the figures' font as the drawing has it.
    Tick { act: Act, on: bool, title: &'static str, command: &'static str, says: String },
    Bar(f32),
    Steps(Vec<(&'static str, Mark)>),
    Agents(Vec<(&'static str, String)>),
    Notice { tone: Tone, title: String, line: String },
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub title: String,
    pub says: String,
    pub parts: Vec<Part>,
    /// Small text at the bottom left, and a link at the end of its last line.
    pub note: Vec<String>,
    pub link: Option<(Act, &'static str)>,
    /// Left to right; the last one is the main button if `main` is set.
    pub buttons: Vec<(Act, &'static str)>,
    pub main: bool,
    /// What Esc does.
    pub escape: Option<Act>,
    /// The window's height in the drawing.
    pub height: f32,
}

impl Page {
    /// What Enter does when no button has the keyboard.
    pub fn main_act(&self) -> Option<Act> {
        self.main.then(|| self.buttons.last().map(|b| b.0)).flatten()
    }
}

/// Where the installer is.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Not a finished or not a whole installer.
    Broken(String),
    Ask { wanted: Wanted, problem: Option<String> },
    /// An older version, the same one again, or a Hearth that runs from the chosen folder (`from` is `None`), with what
    /// its window is doing.
    Update { wanted: Wanted, from: Option<Installed>, window: Window, waiting: bool },
    TooOld { from: Installed },
    Working { wanted: Wanted, step: Step, done: f32, cancelling: bool },
    Done { agents: Vec<(Agent, usize)>, notes: Vec<String> },
    AskUninstall { from: Installed, delete_data: bool, tools: Vec<Agent>, window: Window },
    Uninstalling,
    Uninstalled { notes: Vec<String> },
    /// `back`: the screen "Try again" returns to.
    Failed { why: String, back: Box<State> },
}

/// What the pages say about this installer and this PC.
#[derive(Debug, Clone)]
pub struct Facts {
    pub version: String,
    /// Bytes on disk once installed.
    pub size: u64,
    pub home: PathBuf,
}

/// The first screen of an install or an update.
pub fn first(plan: Plan, folder: PathBuf) -> State {
    use crate::running::How;
    let fresh = Wanted { folder, startup: true, path: true, tools: false, update: false, how: How::WhenIdle };
    let over = |from: &Installed| Wanted { folder: from.folder.clone(), update: true, ..fresh.clone() };
    match plan {
        Plan::Install => State::Ask { wanted: fresh, problem: None },
        Plan::Update { from } | Plan::Repair { from } => {
            State::Update { wanted: over(&from), from: Some(from), window: Window::Closed, waiting: false }
        }
        Plan::TooOld { from } => State::TooOld { from },
    }
}

pub fn page(state: &State, facts: &Facts) -> Page {
    match state {
        State::Broken(why) => ending("Hearth cannot be installed", why, Vec::new()),
        State::Ask { wanted, problem } => ask(wanted, problem.as_deref(), facts),
        State::Update { from, window, waiting, .. } => update(from.as_ref(), window, *waiting, facts),
        State::TooOld { from } => ending(
            "You have a newer Hearth",
            &format!("You have {}. This installer has {}.", from.version, facts.version),
            Vec::new(),
        ),
        State::Working { wanted, step, done, cancelling } => working(wanted, *step, *done, *cancelling),
        State::Done { agents, notes } => done(agents, notes),
        State::AskUninstall { from, delete_data, tools, window } => ask_uninstall(from, *delete_data, tools, window, facts),
        State::Uninstalling => Page {
            title: "Uninstalling Hearth".into(),
            says: "This takes a few seconds.".into(),
            buttons: Vec::new(),
            escape: None,
            ..ending("", "", Vec::new())
        },
        State::Uninstalled { notes } => ending("Hearth is uninstalled", "Your agents and their conversations are as they were.", texts(notes)),
        State::Failed { why, back } => failed(why, back),
    }
}

/// A page with only Close on it.
fn ending(title: &str, says: &str, parts: Vec<Part>) -> Page {
    Page {
        title: title.into(),
        says: says.into(),
        parts,
        note: Vec::new(),
        link: None,
        buttons: vec![(Act::Close, "Close")],
        main: false,
        escape: Some(Act::Close),
        height: 220.0,
    }
}

fn texts(notes: &[String]) -> Vec<Part> {
    notes.iter().cloned().map(Part::Text).collect()
}

fn ask(wanted: &Wanted, problem: Option<&str>, facts: &Facts) -> Page {
    let tick = |act, on, title, command, says: &str| Part::Tick { act, on, title, command, says: says.into() };
    let mut parts = vec![
        tick(Act::Startup, wanted.startup, "Start Hearth's tray icon with Windows", "", "So you hear when an agent needs you"),
        tick(Act::Path, wanted.path, "Use hearth in the terminal", "hearth", "Adds Hearth's folder to your PATH"),
        tick(
            Act::Tools,
            wanted.tools,
            "Let Claude Code and Antigravity use Hearth's tools",
            "",
            "Adds Hearth to their settings. You can do it later",
        ),
    ];
    parts.extend(problem.map(|p| Part::Notice { tone: Tone::Red, title: p.into(), line: String::new() }));
    Page {
        title: "Install Hearth".into(),
        says: "One place for the AI agents working on this PC.".into(),
        parts,
        note: vec![
            format!("For you only, no administrator needed · {}", megabytes(facts.size)),
            short_path(&wanted.folder, &facts.home),
        ],
        link: Some((Act::ChangeFolder, "Change…")),
        buttons: vec![(Act::Install, "Install")],
        main: true,
        escape: Some(Act::Close),
        height: 372.0,
    }
}

fn update(from: Option<&Installed>, window: &Window, waiting: bool, facts: &Facts) -> Page {
    let (title, says) = match from {
        Some(from) if from.version == facts.version => (
            format!("Hearth {} is installed", from.version),
            "Install it again to repair it. Your settings and history stay.".into(),
        ),
        Some(from) => (
            format!("Update Hearth to {}", facts.version),
            format!("You have {}. Your settings and history stay.", from.version),
        ),
        None => ("Install Hearth".into(), "A Hearth already runs from this folder. Its settings and history stay.".into()),
    };
    let main_word = match from {
        Some(from) if from.version != facts.version => "Update",
        Some(_) => "Install again",
        None => "Install",
    };
    let (parts, buttons) = match window {
        Window::Closed => (Vec::new(), vec![(Act::Update, main_word)]),
        Window::Idle => (
            vec![Part::Text("Hearth's window closes for this. Open it again when it is done.".into())],
            vec![(Act::Update, main_word)],
        ),
        Window::Working { agents, on } => {
            let title = match agents {
                1 => "One agent is still working in Hearth".to_string(),
                n => format!("{n} agents are still working in Hearth"),
            };
            busy(title, on.join(", "), *agents, waiting)
        }
        Window::Unknown => busy(
            "Hearth is open, and an agent may be working in it".into(),
            "Its window does not say. If none is working, close it.".into(),
            1,
            waiting,
        ),
    };
    let escape = Some(if waiting { Act::Cancel } else { Act::Close });
    // The drawing's height is for the screen with an agent on it; the others have little to say.
    let height = if window.may_be_working() { 322.0 } else { 220.0 };
    Page { title, says, parts, buttons, main: !waiting, escape, height, ..ending("", "", Vec::new()) }
}

/// An open window with agents in it: the notice, what can be done, and the two answers. While it waits, its button
/// takes the wait back.
fn busy(title: String, line: String, agents: usize, waiting: bool) -> (Vec<Part>, Vec<(Act, &'static str)>) {
    let stop = if agents == 1 { "Stop it and update" } else { "Stop them and update" };
    let (says, last) = match (waiting, agents) {
        (false, 1) => ("Hearth can wait for its answer and then update by itself.", (Act::UpdateWhenDone, "Update when done")),
        (false, _) => ("Hearth can wait for their answers and then update by itself.", (Act::UpdateWhenDone, "Update when done")),
        (true, 1) => ("Waiting for its answer. The update then starts by itself.", (Act::Cancel, "Do not wait")),
        (true, _) => ("Waiting for their answers. The update then starts by itself.", (Act::Cancel, "Do not wait")),
    };
    (vec![Part::Notice { tone: Tone::Amber, title, line }, Part::Text(says.into())], vec![(Act::StopAndUpdate, stop), last])
}

/// A step's words while it comes or runs, and once it is done.
fn step_words(step: Step) -> (&'static str, &'static str) {
    match step {
        Step::Check => ("Checking the files", "Checked the files"),
        Step::Copy => ("Copying Hearth", "Copied Hearth"),
        Step::StartMenu => ("Adding it to the Start menu", "Added it to the Start menu"),
        Step::Tray => ("Starting the tray icon", "Started the tray icon"),
        Step::Tools => ("Adding Hearth's tools", "Added Hearth's tools"),
    }
}

fn working(wanted: &Wanted, now: Step, done: f32, cancelling: bool) -> Page {
    let order = [Step::Check, Step::Copy, Step::StartMenu, Step::Tray, Step::Tools];
    let shown = |s: &Step| match s {
        // An update starts the tray only if it ran, which is known when its turn comes.
        Step::Tray => wanted.startup && !wanted.update || now == Step::Tray,
        Step::Tools => wanted.tools,
        _ => true,
    };
    let place = |s: Step| order.iter().position(|&o| o == s);
    let steps = order.iter().copied().filter(shown).map(|s| match place(s).cmp(&place(now)) {
        std::cmp::Ordering::Less => (step_words(s).1, Mark::Done),
        std::cmp::Ordering::Equal => (step_words(s).0, Mark::Now),
        std::cmp::Ordering::Greater => (step_words(s).0, Mark::Later),
    });
    // Past this step the install is whole, and there is nothing left to call off.
    let can_cancel = !matches!(now, Step::Tray | Step::Tools);
    Page {
        title: if wanted.update { "Updating Hearth" } else { "Installing Hearth" }.into(),
        says: if cancelling { "Putting everything back as it was." } else { "This takes a few seconds." }.into(),
        parts: vec![Part::Bar(done), Part::Steps(steps.collect())],
        buttons: if can_cancel && !cancelling { vec![(Act::Cancel, "Cancel")] } else { Vec::new() },
        escape: Some(Act::Cancel),
        height: 356.0,
        ..ending("", "", Vec::new())
    }
}

fn done(agents: &[(Agent, usize)], notes: &[String]) -> Page {
    let says = match agents {
        [] => "It found no Claude Code or Antigravity yet. When it opens, it shows you where to get one.".to_string(),
        [(a, _)] => format!("It found {} on this PC.", a.name()),
        [(a, _), (b, _), ..] => format!("It found {} and {} on this PC.", a.name(), b.name()),
    };
    let sessions = |n: usize| match n {
        0 => "no sessions yet".to_string(),
        1 => "1 session".to_string(),
        n => format!("{n} sessions"),
    };
    let mut parts = Vec::new();
    if !agents.is_empty() {
        parts.push(Part::Agents(agents.iter().map(|&(a, n)| (a.name(), sessions(n))).collect()));
    }
    parts.extend(texts(notes));
    Page {
        title: "Hearth is ready".into(),
        says,
        parts,
        note: vec!["Find it later in the Start menu.".into()],
        link: None,
        buttons: vec![(Act::Close, "Close"), (Act::Open, "Open Hearth")],
        main: true,
        escape: Some(Act::Close),
        height: 300.0,
    }
}

fn ask_uninstall(from: &Installed, delete_data: bool, tools: &[Agent], window: &Window, facts: &Facts) -> Page {
    let mut parts = Vec::new();
    if let Window::Working { .. } | Window::Unknown = window {
        parts.push(Part::Notice {
            tone: Tone::Amber,
            title: "Hearth is open, and an agent may be working in it".into(),
            line: "Uninstalling stops it.".into(),
        });
    }
    parts.push(Part::Tick {
        act: Act::DeleteData,
        on: delete_data,
        title: "Also delete Hearth's own data (~/.hearth)",
        command: "",
        says: "Its settings, saved keys, messages and history. This cannot be undone".into(),
    });
    parts.push(Part::Text(match tools {
        [] => "If you added Hearth's tools to Claude Code or Antigravity yourself, they stay in their settings.".into(),
        [a] => format!("Hearth's tools are taken out of {} too.", a.name()),
        _ => "Hearth's tools are taken out of Claude Code and Antigravity too.".into(),
    }));
    Page {
        title: "Uninstall Hearth".into(),
        says: format!("Removes Hearth {} from this PC. Your agents' conversations stay.", from.version),
        parts,
        note: vec![short_path(&from.folder, &facts.home)],
        link: None,
        buttons: vec![(Act::Close, "Cancel"), (Act::Uninstall, "Uninstall")],
        main: true,
        escape: Some(Act::Close),
        height: 300.0,
    }
}

fn failed(why: &str, back: &State) -> Page {
    let (title, says) = match back {
        State::AskUninstall { .. } => ("Hearth was not uninstalled", "Some of it is still there."),
        State::Update { from: Some(_), .. } => ("Hearth was not updated", "The version you had is still here."),
        _ => ("Hearth was not installed", "Nothing on this PC was changed."),
    };
    // When not everything could be put back, `why` says so and this must not claim otherwise.
    let says = if why.contains("could be put back") { "Some files or settings are left over." } else { says };
    Page {
        title: title.into(),
        says: says.into(),
        parts: vec![Part::Notice { tone: Tone::Red, title: why.into(), line: String::new() }],
        buttons: vec![(Act::Close, "Close"), (Act::Again, "Try again")],
        main: true,
        height: 260.0,
        ..ending("", "", Vec::new())
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

/// A folder as the pages show it: from the person's own folder on, when it is in there.
fn short_path(folder: &Path, home: &Path) -> String {
    folder.strip_prefix(home).unwrap_or(folder).display().to_string()
}
