//! What makes Antigravity ask before it uses a tool, whatever its own settings allow: a hook in a folder of Hearth's own,
//! given to it with `--add-dir`. The project's files and the person's settings stay as they are.
//!
//! agy reads the hooks again for each turn, and lets a call through when its hook fails. So they are put back before each
//! turn, and a call that ran without asking ends the run (`super::Turn`). Measured with agy 1.6.4 on 26 Dec 2026.

use crate::agy_box::hooks::{answer_script, write};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Refused: what a helper does without asking never shows here, so nothing could stop it.
pub(super) const HELPERS: [&str; 4] = ["invoke_subagent", "define_subagent", "manage_subagents", "browser_subagent"];

const ASK: &str = r#"{"decision":"force_ask","reason":"the person decides"}"#;
const NO_HELPERS: &str = r#"{"decision":"deny","reason":"no helper agents here; go on by yourself"}"#;

/// The folder of one run. It goes with the run.
pub(super) struct AskFirst {
    dir: PathBuf,
}

impl AskFirst {
    pub(super) fn new(state_dir: &Path) -> Result<AskFirst, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f"), std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let own = AskFirst { dir: state_dir.join("agy-asks").join(name) };
        own.put_back()?;
        Ok(own)
    }

    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes what is not there as it should be.
    pub(super) fn put_back(&self) -> Result<(), String> {
        let hook = |matcher: &str, command: &str| -> Value {
            json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command, "timeout": 30 }] })
        };
        let refuse = answer_script(&self.dir, "no-helpers", NO_HELPERS)?;
        let ask = answer_script(&self.dir, "ask-first", ASK)?;
        // An empty matcher is every tool.
        let hooks: Vec<Value> = HELPERS.iter().map(|tool| hook(tool, &refuse)).chain([hook("", &ask)]).collect();
        write(&self.dir.join(".agents").join("hooks.json"), &json!({ "hearth": { "PreToolUse": hooks } }).to_string())
    }
}

impl Drop for AskFirst {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
