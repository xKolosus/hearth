//! The tools a boxed run is refused by a hook, beside agy's own permission layer. A hook's denial lets the agent go on
//! and answer; the permission layer's ends the turn with an empty reply, and lets web search through. agy reads
//! `.agents/hooks.json` when a run starts, so Hearth writes it into the job's worktree before the first snapshot: it is
//! part of the start tree, never of a fix's diff, and it replaces any hooks the project keeps there, whose commands
//! would otherwise run in the box.

use super::{jobs, BoxMode};
use std::path::Path;

/// Shell, web, MCP, other agents and the like: refused whatever the mode. A subagent reads the hooks afresh, so a fix
/// that wrote its own hooks file and then started one would run any command it liked (done in a probe, 21 Dec 2026).
const NEVER: &[&str] = &[
    "run_command",
    "send_command_input",
    "run_workflow",
    "notebook_execution",
    "call_mcp_tool",
    "search_web",
    "read_url_content",
    "open_browser_url",
    "browser_subagent",
    "execute_browser_javascript",
    "generate_image",
    "schedule",
    "invoke_subagent",
    "define_subagent",
    "manage_subagents",
    "send_message",
];
/// Refused in a review.
const WRITES: &[&str] = &[
    "write_file",
    "write_to_file",
    "edit_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
];

/// Whether the box refuses `tool` in every mode. One that agy's stream reports as done means a hook did not run (agy
/// lets a call through when its hook fails), and the run is stopped.
pub(crate) fn never(tool: &str) -> bool {
    NEVER.contains(&tool)
}

/// Folders, at any depth, whose files run commands or set permissions for agents, git or editors, and files that do:
/// a fix that changes one fails.
const COMMAND_FOLDERS: &[&str] = &[".agents", ".gemini", ".claude", ".githooks", ".husky", ".vscode", ".git"];
const COMMAND_FILES: &[&str] = &[".mcp.json", "mcp_config.json", ".gitmodules"];

const DENY: &str = r#"{"decision":"deny","reason":"not available in this boxed run; go on without it"}"#;

/// Writes the job's hooks into its worktree, and the script they run into Hearth's state folder.
pub(super) fn install(worktree: &Path, mode: BoxMode, state: &Path) -> Result<(), String> {
    let command = answer_script(&jobs::jobs_dir(state), "deny-tool", DENY)?;
    write(&worktree.join(".agents").join("hooks.json"), &hooks_json(mode, &command))
}

/// Writes the script of a hook that always gives `answer` (JSON without a quote mark of the shell's); returns the command
/// that runs it.
pub(crate) fn answer_script(dir: &Path, name: &str, answer: &str) -> Result<String, String> {
    let (name, script) = if cfg!(windows) {
        (format!("{name}.cmd"), format!("@echo off\r\necho {answer}\r\n"))
    } else {
        (format!("{name}.sh"), format!("echo '{answer}'\n"))
    };
    let path = dir.join(name);
    write(&path, &script)?;
    let path = path.to_string_lossy().replace('\\', "/");
    let quoted = if path.contains(' ') { format!("\"{path}\"") } else { path };
    Ok(if cfg!(windows) { quoted } else { format!("sh {quoted}") })
}

pub(crate) fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    // Never rewritten in place: another job's hook may be reading the script, and an empty one denies nothing.
    if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(|e| format!("write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("write {}: {e}", path.display()))
}

pub(super) fn hooks_json(mode: BoxMode, command: &str) -> String {
    let writes: &[&str] = if mode == BoxMode::Review { WRITES } else { &[] };
    let deny: Vec<_> = NEVER
        .iter()
        .chain(writes)
        .map(|tool| {
            serde_json::json!({ "matcher": tool, "hooks": [{ "type": "command", "command": command, "timeout": 30 }] })
        })
        .collect();
    serde_json::json!({ "hearth-box": { "PreToolUse": deny } }).to_string()
}

/// The changes (`M path`) that touch a file which can run commands later. Windows ignores case, so this does too.
pub(super) fn command_files(changes: &[String]) -> Vec<&str> {
    let hit = |change: &&String| {
        let path = change.split_once(' ').map_or(change.as_str(), |(_, path)| path).to_lowercase();
        let parts: Vec<&str> = path.split(['/', '\\']).collect();
        parts.iter().any(|part| COMMAND_FOLDERS.contains(part)) || parts.last().is_some_and(|f| COMMAND_FILES.contains(f))
    };
    changes.iter().filter(hit).map(String::as_str).collect()
}
