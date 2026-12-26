//! Whether a session works without asking its person first.

use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// As far back as the last prompt is looked for.
const TAIL: u64 = 4 * 1024 * 1024;

/// Whether its person let `session` work without asking. Read from its own record, since a session that has just begun
/// is on no list yet. False when nothing says so.
pub fn works_unasked(projects: &Path, session: &str) -> bool {
    let name = format!("{session}.jsonl");
    let folders = std::fs::read_dir(projects).into_iter().flatten().flatten();
    let record = folders.map(|folder| folder.path().join(&name)).find(|record| record.is_file());
    crate::runner::validate_session_id(session).is_ok()
        && record.is_some_and(|r| matches!(last_mode(&r).as_deref(), Some("auto" | "bypassPermissions")))
}

/// The mode that the session's record gives with its last prompt. One that was changed since then is not in it yet.
fn last_mode(record: &Path) -> Option<String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(record)?;
        let from = file.metadata()?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.take(TAIL).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().ok()?;
    let text = String::from_utf8_lossy(&bytes);
    text.lines().rev().filter(|l| l.contains("\"permissionMode\"")).find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        let of_the_session = v["type"] == "user" && v["isSidechain"] != true;
        v["permissionMode"].as_str().filter(|_| of_the_session).map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_last_prompt_says_how_it_works() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("s.jsonl");
        let mode = |lines: &[Value]| {
            std::fs::write(&file, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            last_mode(&file)
        };
        let prompt = |mode: &str| json!({"type": "user", "permissionMode": mode, "message": {"content": "hi"}});
        let quoted = json!({"type": "assistant", "message": {"content": "\"permissionMode\":\"default\""}});
        let helper = json!({"type": "user", "isSidechain": true, "permissionMode": "default"});
        assert_eq!(mode(&[prompt("auto"), prompt("default"), quoted.clone()]).as_deref(), Some("default"));
        assert_eq!(mode(&[prompt("default"), prompt("auto"), quoted.clone(), helper]).as_deref(), Some("auto"));
        assert_eq!(mode(&[quoted, json!({"type": "user"})]), None, "nothing says it");
        assert_eq!(last_mode(&tmp.path().join("none.jsonl")), None);

        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("new-1.jsonl"), prompt("auto").to_string()).unwrap();
        std::fs::write(project.join("new-2.jsonl"), prompt("default").to_string()).unwrap();
        let unasked = ["new-1", "new-2", "new-3"].map(|session| works_unasked(tmp.path(), session));
        assert_eq!(unasked, [true, false, false]);
    }
}
