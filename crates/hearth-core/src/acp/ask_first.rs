//! What makes Antigravity ask before it uses a tool, whatever its own settings allow: a hook in a folder of Hearth's own,
//! given to it with `--add-dir`. The project's files and the person's settings stay as they are. And what Hearth answers
//! by itself in an ordinary turn: a file of the project is only read ([`reads_inside`]).
//!
//! agy reads the hooks again for each turn, and lets a call through when its hook fails. So they are tried out before its
//! program starts and put back before each turn, and a call that ran without asking ends the run (`super::Turn`). Measured
//! with agy 1.6.4 on 26 Dec 2026.

use crate::agy_box::hooks::{answer_script, write};
use crate::git::is_sensitive_file;
use crate::os::start_tracked;
use crate::path_key::{canonical_path, is_within, path_parts, strip_verbatim};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Refused: what a helper does without asking never shows here, so nothing could stop it.
pub(super) const HELPERS: [&str; 4] = ["invoke_subagent", "define_subagent", "manage_subagents", "browser_subagent"];

const ASK: &str = r#"{"decision":"force_ask","reason":"the person decides"}"#;
const NO_HELPERS: &str = r#"{"decision":"deny","reason":"no helper agents here; go on by yourself"}"#;

const ASK_SCRIPT: &str = "ask-first";
const NO_HELPERS_SCRIPT: &str = "no-helpers";
const AGENTS: &str = ".agents";

/// How long a hook may take when it is tried out: a virus scanner looks at a new file first. agy waits longer for it.
const HOOK_ANSWERS_WITHIN: Duration = Duration::from_secs(20);

/// The folder of one program. It goes with that program, and not before it.
pub(super) struct AskFirst {
    dir: PathBuf,
    /// Each file as Hearth wrote it.
    files: Vec<(PathBuf, String)>,
}

impl AskFirst {
    pub(super) fn new(state_dir: &Path) -> Result<AskFirst, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f"), std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let mut own = AskFirst { dir: state_dir.join("agy-asks").join(name), files: Vec::new() };
        own.write_down()?;
        let read = |path: PathBuf| std::fs::read_to_string(&path).map(|text| (path.clone(), text)).map_err(|e| format!("read {}: {e}", path.display()));
        own.files = own.places().into_iter().map(read).collect::<Result<_, _>>()?;
        Ok(own)
    }

    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    fn script(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.{}", if cfg!(windows) { "cmd" } else { "sh" }))
    }

    /// Where each of its files is.
    fn places(&self) -> [PathBuf; 3] {
        [self.script(ASK_SCRIPT), self.script(NO_HELPERS_SCRIPT), self.dir.join(AGENTS).join("hooks.json")]
    }

    /// Writes what is not there as it should be, and takes away what is not Hearth's: agy reads rules and hooks here.
    pub(super) fn put_back(&self) -> Result<(), String> {
        for stray in self.strays()? {
            remove(&stray).map_err(|e| format!("remove {}: {e}", stray.display()))?;
        }
        self.write_down()
    }

    fn write_down(&self) -> Result<(), String> {
        let hook = |matcher: &str, command: &str| -> Value {
            json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command, "timeout": 30 }] })
        };
        let refuse = answer_script(&self.dir, NO_HELPERS_SCRIPT, NO_HELPERS)?;
        let ask = answer_script(&self.dir, ASK_SCRIPT, ASK)?;
        // An empty matcher is every tool.
        let hooks: Vec<Value> = HELPERS.iter().map(|tool| hook(tool, &refuse)).chain([hook("", &ask)]).collect();
        write(&self.dir.join(AGENTS).join("hooks.json"), &json!({ "hearth": { "PreToolUse": hooks } }).to_string())
    }

    /// What lies in the folder and is not Hearth's.
    fn strays(&self) -> Result<Vec<PathBuf>, String> {
        let said = |dir: &Path, e: std::io::Error| format!("look in {}: {e}", dir.display());
        let (agents, own) = (self.dir.join(AGENTS), self.places());
        let mut strays = Vec::new();
        for dir in [&self.dir, &agents] {
            match std::fs::symlink_metadata(dir) {
                Ok(there) if there.is_dir() => {}
                // Never through a link: what lies behind it is somebody else's. The link itself is a stray above.
                Ok(_) if *dir == agents => continue,
                Ok(_) => return Err(format!("{} is no folder of Hearth's any more", dir.display())),
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(said(dir, e)),
            }
            for entry in std::fs::read_dir(dir).map_err(|e| said(dir, e))? {
                let entry = entry.map_err(|e| said(dir, e))?;
                let (path, kind) = (entry.path(), entry.file_type().map_err(|e| said(dir, e))?);
                let is_own = if path == agents { kind.is_dir() } else { kind.is_file() && own.contains(&path) };
                if !is_own {
                    strays.push(path);
                }
            }
        }
        Ok(strays)
    }

    /// Whether everything is as Hearth wrote it, and nothing else is there.
    pub(super) fn is_whole(&self) -> bool {
        let as_written = |(path, text): &(PathBuf, String)| std::fs::read_to_string(path).is_ok_and(|now| now == *text);
        self.strays().is_ok_and(|strays| strays.is_empty()) && self.files.iter().all(as_written)
    }

    /// Runs each hook once, as agy will: one that does not answer lets every tool through.
    pub(super) fn try_out(&self) -> Result<(), String> {
        for (name, answer) in [(ASK_SCRIPT, ASK), (NO_HELPERS_SCRIPT, NO_HELPERS)] {
            let said = self.said_by(&self.script(name))?;
            if said.trim_end_matches(['\r', '\n']) != answer {
                return Err(format!("the hook {name} did not answer as it must"));
            }
        }
        Ok(())
    }

    fn said_by(&self, script: &Path) -> Result<String, String> {
        let failed = |e: std::io::Error| format!("the hook {} did not run: {e}", script.display());
        let mut cmd = if cfg!(windows) {
            Command::new(script)
        } else {
            let mut sh = Command::new("sh");
            sh.arg(script);
            sh
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        // The job ends whatever is left of it when it is dropped.
        let (mut child, _job) = start_tracked(&mut cmd).map_err(failed)?;
        let until = Instant::now() + HOOK_ANSWERS_WITHIN;
        while child.try_wait().map_err(failed)?.is_none() {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("the hook {} did not answer in time", script.display()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut said = String::new();
        // Its answer is one short line, which the pipe holds.
        child.stdout.take().map(|mut out| out.read_to_string(&mut said)).transpose().map_err(failed)?;
        Ok(said)
    }
}

impl Drop for AskFirst {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Removes a file, a folder, or a link without what it leads to.
fn remove(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        return std::fs::remove_dir_all(path);
    }
    std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
}

/// Folders of the assistants and of T3 Code: settings, sign-ins, other conversations.
const OF_PROGRAMS: [&str; 3] = [".claude", ".gemini", ".t3"];
/// Where such a program, and Hearth, keep copies of projects to work in.
const COPIES: &str = "worktrees";

/// Whether this file is asked about though it lies inside the project: one that may hold a secret, git's own, Hearth's own
/// or another program's. A project that is itself a copy in one of those folders is a project like any other.
fn is_private(file: &[String], root: &[String], state_dir: &Path) -> bool {
    let is_git = |part: &String| part.eq_ignore_ascii_case(".git");
    if file.iter().any(is_git) || file.last().is_none_or(|name| is_sensitive_file(name)) {
        return true;
    }
    // Whether the project is a copy that lies in the folder whose parts are the first `n`.
    let is_copy_in = |n: usize| root.len() > n + 1 && root[n].eq_ignore_ascii_case(COPIES);
    let of_a_program = |(at, part): (usize, &String)| OF_PROGRAMS.iter().any(|name| part.eq_ignore_ascii_case(name)) && !is_copy_in(at + 1);
    if file.iter().enumerate().any(of_a_program) {
        return true;
    }
    let state = path_parts(&canonical_path(state_dir));
    let is_pasted = root.len() == state.len() + 1 && root[state.len()] == "pasted";
    is_within(file, &state) && !(is_within(root, &state) && (is_copy_in(state.len()) || is_pasted))
}

/// Whether this call only reads a file inside `folder` that is not private ([`is_private`]), wherever the links on the way
/// lead. What is not known for sure is not: another tool, an argument nobody has seen yet, a path with `..` in it, a file
/// that is not there. The person is then asked.
pub(super) fn reads_inside(folder: &Path, state_dir: &Path, tool: &str, input: &Value) -> bool {
    if !matches!(tool, "read_file" | "view_file") {
        return false;
    }
    let mut named = None;
    for (key, value) in input.as_object().into_iter().flatten() {
        let known = match key.as_str() {
            // One file: with two names it could be the other one that is read.
            "Path" | "AbsolutePath" | "path" => value.is_string() && named.replace(value.as_str().unwrap_or_default()).is_none(),
            "StartLine" | "EndLine" | "ByteOffset" => value.is_number() || value.is_null(),
            "toolSummary" | "toolAction" => value.is_string(),
            "ImageOptions" => value.as_object().is_some_and(|all| all.iter().all(|(k, v)| k == "MediaResolution" && v.is_string())),
            _ => false,
        };
        if !known {
            return false;
        }
    }
    // With a colon in its name it is a stream of a file, under another name than the file's.
    let odd = |c: Component| matches!(c, Component::ParentDir) || matches!(c, Component::Normal(name) if name.to_string_lossy().contains(':'));
    let Some(file) = named.map(Path::new).filter(|f| f.is_absolute() && !f.components().any(odd)) else { return false };
    let Ok(root) = std::fs::canonicalize(folder).map(strip_verbatim) else { return false };
    let (root_parts, file_parts) = (path_parts(&root), path_parts(file));
    // As it is written first: only to look at a path on another PC would sign in there.
    if ![path_parts(folder), root_parts.clone()].iter().any(|r| is_within(&file_parts, r)) {
        return false;
    }
    let Ok(real) = std::fs::canonicalize(file).map(|real| path_parts(&strip_verbatim(real))) else { return false };
    let inside = is_within(&real, &root_parts) && real.len() > root_parts.len();
    // By the name it was given too: a link called `.env` leads to one that is called otherwise.
    inside && !is_private(&real, &root_parts, state_dir) && !file_parts.last().is_none_or(|name| is_sensitive_file(name))
}
