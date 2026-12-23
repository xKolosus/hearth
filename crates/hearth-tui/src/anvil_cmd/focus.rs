//! `hearth anvil focus`: the person puts one project first until a time, or ends that. The one place a focus is set
//! from: agents see it (`hearth anvil`, hearth_anvil) and have no tool for it. An agent with a shell can still run the
//! command, so a focus set from inside an agent's session says so to everyone.

use super::format::{focus_line, local_clock};
use super::{call, Serve};
use chrono::{Local, Utc};
use clap::Subcommand;
use hearth_core::anvil::{next_clock, Focus};
use hearth_core::mailbox::shell_sender;
use hearth_core::repo::{discover_repos, main_folder};
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthConfig, HearthPaths};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AnvilCmd {
    /// Put one project first until a time: its waiting jobs start before all others, whichever agent asks. `focus off`
    /// ends it. Nothing that runs is stopped, and it ends by itself.
    ///
    /// Other jobs still use the room that is left when they are sure to be done before a waiting job of the project
    /// could start: a --max-minutes within the short limit (short_job_minutes, default 10). While none of the project's
    /// waits, a longer one starts only if the others together leave half the cores and half the memory free, and it
    /// does not lean on the disk. A job that needs the whole PC waits for the end. Inside the project, short checks go
    /// before long jobs; a long one is passed at most twice. Afterwards the jobs that waited longest go first, and a
    /// focus set again lets one of them through before it.
    Focus {
        /// The project's name or folder (every worktree of its repository counts), or `off`.
        project: String,
        /// When it ends: a time of day, at most 24 hours ahead, such as 21:45.
        #[arg(long, value_name = "HH:MM")]
        until: Option<String>,
        /// The others wait until the end, even when there is room.
        #[arg(long)]
        only: bool,
        /// Why, for everyone who waits.
        #[arg(long)]
        why: Option<String>,
    },
}

/// The focus that is on. `None` also from a serve that does not know of one.
pub(super) fn current(paths: &HearthPaths) -> Option<Focus> {
    match call(paths, Request::Focus) {
        Ok(Response::Focus { focus }) => focus,
        _ => None,
    }
}

pub fn cmd_anvil_action(paths: &HearthPaths, action: AnvilCmd, out: &mut impl Write) -> Result<(), String> {
    let AnvilCmd::Focus { project, until, only, why } = action;
    let mut serve = super::Loopback(paths);
    if project.trim().eq_ignore_ascii_case("off") {
        // Nothing to start serve for: with none running, none is on.
        if Client::connect(paths).is_err() {
            return Err("no project goes first right now".into());
        }
        return end(&mut serve, out);
    }
    let until = until.ok_or("say when it ends: --until 21:45")?;
    let until = next_clock(&until, Local::now())?;
    let in_claude = std::env::var_os("CLAUDECODE").is_some_and(|v| !v.is_empty());
    let (project, folder) = find_project(&project, &known_projects(paths))?;
    let focus = Focus {
        project,
        folder: folder.map(|f| f.to_string_lossy().to_string()),
        until,
        only,
        why,
        set_by: Some(setter(&shell_sender(), std::env::var("CLAUDE_CODE_SESSION_ID").ok(), in_claude)),
    };
    set(&mut serve, focus.checked(Utc::now())?, out)
}

/// Who set the focus, as everyone sees it: the account's name, and the agent's session when it came from inside one.
pub(super) fn setter(person: &str, session: Option<String>, in_claude: bool) -> String {
    match session.map(|s| s.trim().chars().take(8).collect::<String>()).filter(|s| !s.is_empty()) {
        Some(id) => format!("{person}, through Claude session {id}"),
        None if in_claude => format!("{person}, through a Claude session"),
        None => person.to_string(),
    }
}

pub(super) fn set(serve: &mut impl Serve, focus: Focus, out: &mut impl Write) -> Result<(), String> {
    let kept = match answer(serve.call(Request::SetFocus { focus })?)? {
        Some(kept) => kept,
        None => return Err("serve did not keep the focus".into()),
    };
    let mut text = focus_line(&kept);
    if kept.folder.is_none() {
        text.push_str(&format!(
            "No repository named {0} was found: it counts the jobs whose --repo or folder is called {0}.\n",
            kept.project
        ));
    }
    text.push_str(&format!("Nothing that runs is stopped. It ends by itself at {}.\n", local_clock(kept.until)));
    write!(out, "{text}").map_err(|e| e.to_string())
}

pub(super) fn end(serve: &mut impl Serve, out: &mut impl Write) -> Result<(), String> {
    answer(serve.call(Request::EndFocus)?)?;
    writeln!(out, "No project goes first any more: the jobs that waited longest start next.").map_err(|e| e.to_string())
}

fn answer(reply: Response) -> Result<Option<Focus>, String> {
    match reply {
        Response::Focus { focus } => Ok(focus),
        Response::Error { message } if message.starts_with("bad request") => {
            Err("the running hearth serve is from before this command: stop it with `hearth serve --stop`, then try again"
                .into())
        }
        Response::Error { message } => Err(message),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// The projects on this machine: the listed ones by the name they were given, then the repositories in the code
/// folders.
fn known_projects(paths: &HearthPaths) -> Vec<(String, PathBuf)> {
    let listed = HearthConfig::load(paths).machine.projects;
    listed
        .into_iter()
        .map(|p| (p.display_name(), PathBuf::from(p.path)))
        .chain(discover_repos(&paths.code_roots).into_iter().map(|r| (r.name, r.path)))
        .collect()
}

/// The project `asked` means and its repository's main folder: a path, or a known name with case ignored. A name nobody
/// knows is kept as it is, with no folder.
pub(super) fn find_project(asked: &str, known: &[(String, PathBuf)]) -> Result<(String, Option<PathBuf>), String> {
    let asked = asked.trim();
    if asked == "." || asked.contains(['/', '\\']) {
        let folder = main_folder(Path::new(asked)).ok_or_else(|| format!("{asked} is not in a git repository"))?;
        let name = folder.file_name().map_or_else(|| asked.to_string(), |n| n.to_string_lossy().to_string());
        return Ok((name, Some(folder)));
    }
    match known.iter().find(|(name, _)| name.to_lowercase() == asked.to_lowercase()) {
        Some((name, path)) => Ok((name.clone(), main_folder(path))),
        None => Ok((asked.to_string(), None)),
    }
}
