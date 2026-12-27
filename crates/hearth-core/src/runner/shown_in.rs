//! Tells an assistant that its answers are read in Hearth. Left alone it takes the place for a terminal, draws with
//! characters, and says that it can show no picture.
//!
//! It costs the person's tokens, so it is short, and only a program that believes it is in a terminal gets it: Claude Code once
//! in a conversation, OpenCode's program in the instructions it keeps cached. A plain model behind an address gets none.

use crate::paths::HearthPaths;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub(crate) const NOTE: &str = "The person reads this in Hearth, a desktop app, not in a terminal. It shows pictures and runs \
interactive HTML pages (offline, so in one file): make the file, then put ![name](file:///C:/full/path.png) or \
[name](file:///C:/full/page.html) in your answer.";

const CALLBACK: &str = "hearth-shown-in";

/// The handshake that opens a turn with Claude Code. With `tell`, Claude Code asks for the note as the message goes in.
/// It goes with the message because the starting instructions of a conversation are not read again when it is resumed.
pub(crate) fn hello(tell: bool) -> Value {
    let mut request = json!({ "subtype": "initialize" });
    if tell {
        request["hooks"] = json!({ "UserPromptSubmit": [{ "hookCallbackIds": [CALLBACK] }] });
    }
    json!({ "type": "control_request", "request_id": "hearth-init", "request": request })
}

/// Whether `request` is Claude Code asking for the note. A program that stays for more than one turn asks with each message.
pub(crate) fn is_asked_for(request: &Value) -> bool {
    request["subtype"] == "hook_callback" && request["callback_id"] == CALLBACK
}

/// The answer to it: the note, or nothing to add when the conversation has it already.
pub(crate) fn answer(id: &str, tell: bool) -> Value {
    let output = if tell {
        json!({ "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": NOTE } })
    } else {
        json!({})
    };
    json!({ "type": "control_response", "response": { "subtype": "success", "request_id": id, "response": output } })
}

/// Whether this Claude conversation has yet to be told, or was told before a summary took the place of what came before.
pub(crate) fn must_tell(paths: &HearthPaths, session: Option<&str>) -> bool {
    let Some(id) = session.filter(|s| !s.trim().is_empty()) else { return true };
    transcript(paths, id).is_none_or(|f| !told(&f))
}

/// The file Claude Code keeps this conversation in.
pub(crate) fn transcript(paths: &HearthPaths, session: &str) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    let folders = std::fs::read_dir(&paths.claude_projects_dir).into_iter().flatten().flatten();
    folders.map(|d| d.path().join(&name)).find(|p| p.is_file())
}

fn told(transcript: &Path) -> bool {
    let Ok(file) = std::fs::File::open(transcript) else { return false };
    let (mut reader, mut line, mut told) = (BufReader::new(file), Vec::new(), false);
    loop {
        line.clear();
        if !matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            return told;
        }
        // Both are short lines; the long ones are answers and what tools gave back.
        if line.len() > 8_192 {
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        if text.contains("\"compact_boundary\"") {
            told = false;
        } else if text.contains("\"hook_additional_context\"") && text.contains(NOTE) {
            told = true;
        }
    }
}

/// The settings that make OpenCode's program read the note with its own instructions, which it does on every turn.
/// `None` when the person set such settings themselves, or the file could not be written.
pub(crate) fn opencode_config(state_dir: &Path) -> Option<(&'static str, String)> {
    const NAME: &str = "OPENCODE_CONFIG_CONTENT";
    if std::env::var_os(NAME).is_some() {
        return None;
    }
    let file: PathBuf = state_dir.join("shown-in-hearth.md");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(NOTE) {
        std::fs::create_dir_all(state_dir).ok()?;
        std::fs::write(&file, NOTE).ok()?;
    }
    Some((NAME, json!({ "instructions": [file.to_string_lossy().replace('\\', "/")] }).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> HearthPaths {
        HearthPaths { agy_brain_dir: root.join("agy"), claude_projects_dir: root.join("claude"), hearth_state_dir: root.join("state"), code_roots: vec![] }
    }

    #[test]
    fn a_conversation_is_told_once_and_again_after_a_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let file = paths.claude_projects_dir.join("C--work").join("s-1.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        assert!(must_tell(&paths, None) && must_tell(&paths, Some("s-1")));
        let mut kept = json!({ "type": "user", "message": { "content": NOTE } }).to_string() + "\n";
        std::fs::write(&file, &kept).unwrap();
        assert!(must_tell(&paths, Some("s-1")), "someone quoting it is not the note");
        kept += &(json!({ "type": "attachment", "attachment": { "type": "hook_additional_context", "content": [NOTE] } }).to_string() + "\n");
        kept += &format!("{{\"type\":\"assistant\",\"text\":\"{}\"}}\n", "x".repeat(20_000));
        std::fs::write(&file, &kept).unwrap();
        assert!(!must_tell(&paths, Some("s-1")) && must_tell(&paths, Some("s-2")));
        kept += "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";
        std::fs::write(&file, &kept).unwrap();
        assert!(must_tell(&paths, Some("s-1")));
    }

    #[test]
    fn the_note_is_short_and_only_asked_for_when_it_is_needed() {
        assert!(NOTE.len() < 260, "every person pays for it: {}", NOTE.len());
        assert!(hello(false)["request"].get("hooks").is_none());
        let asks = json!({ "subtype": "hook_callback", "callback_id": hello(true)["request"]["hooks"]["UserPromptSubmit"][0]["hookCallbackIds"][0] });
        assert!(is_asked_for(&asks) && !is_asked_for(&json!({ "subtype": "hook_callback", "callback_id": "other" })));
        let said = answer("r1", true);
        assert_eq!(said["response"]["request_id"], "r1");
        assert_eq!(said["response"]["response"]["hookSpecificOutput"]["additionalContext"], NOTE);
        let nothing = answer("r2", false);
        assert_eq!((&nothing["response"]["subtype"], &nothing["response"]["response"]), (&json!("success"), &json!({})));
    }

    #[test]
    fn opencode_reads_it_from_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((name, config)) = opencode_config(&tmp.path().join("state")) else { return };
        let v: Value = serde_json::from_str(&config).unwrap();
        assert_eq!(name, "OPENCODE_CONFIG_CONTENT");
        assert_eq!(std::fs::read_to_string(v["instructions"][0].as_str().unwrap()).unwrap(), NOTE);
    }
}
