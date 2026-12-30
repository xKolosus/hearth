//! Another Hearth on this PC, in a folder of its own: what still uses that one after an install. Only looked at, never
//! changed: it may be there on purpose.

use crate::payload::PROGRAMS;
use crate::place::Place;
use crate::{registry, running, win};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A line for each other Hearth that something still uses, now that this one is in `folder`.
pub fn notes(place: &Place, folder: &Path) -> Vec<String> {
    let mut others: Vec<(PathBuf, Vec<&str>)> = Vec::new();
    let here = folder.canonicalize().ok();
    for (dir, user) in used(place) {
        // One that is gone can not be used; what names it is no other Hearth.
        let Ok(real) = dir.canonicalize() else { continue };
        if Some(&real) == here.as_ref() || !PROGRAMS.iter().any(|p| real.join(p).is_file()) {
            continue;
        }
        match others.iter_mut().find(|(d, _)| d.canonicalize().is_ok_and(|d| d == real)) {
            Some((_, users)) if users.contains(&user) => {}
            Some((_, users)) => users.push(user),
            None => others.push((dir, vec![user])),
        }
    }
    others.iter().map(|(dir, users)| format!("Another Hearth is in {}, still used by {}.", dir.display(), users.join(" and "))).collect()
}

/// Folders something finds a Hearth in, and what that is.
fn used(place: &Place) -> Vec<(PathBuf, &'static str)> {
    let mut found = Vec::new();
    let path = registry::get_text(&place.environment_key, "Path").unwrap_or_default();
    found.extend(path.split(';').map(|e| (PathBuf::from(win::expand(e.trim().trim_matches('"'))), "your PATH")));
    found.extend(running::serve_folder(&place.paths).map(|dir| (dir, "the background service")));
    // `~/.claude/settings.json` has the hooks, `~/.claude.json` the tools.
    let claude = place.paths.claude_projects_dir.parent();
    let files = [claude.map(|d| d.join("settings.json")), claude.and_then(Path::parent).map(|home| home.join(".claude.json"))];
    for file in files.into_iter().flatten() {
        let Some(all) = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else { continue };
        for part in ["hooks", "mcpServers", "statusLine"] {
            named_in(&all[part], &mut |dir| found.push((dir, "Claude Code's settings")));
        }
    }
    found.retain(|(dir, _)| dir.is_absolute());
    found
}

/// Tells of the folder of every Hearth program that a command in `value` names in full.
fn named_in(value: &Value, tell: &mut impl FnMut(PathBuf)) {
    match value {
        Value::String(text) => PROGRAMS.iter().filter_map(|p| folder_of(text, p)).for_each(tell),
        Value::Array(all) => all.iter().for_each(|v| named_in(v, tell)),
        Value::Object(all) => all.values().for_each(|v| named_in(v, tell)),
        _ => {}
    }
}

/// The folder of `program` in a command line such as `"C:/a b/hearth.exe" hook`.
fn folder_of(command: &str, program: &str) -> Option<PathBuf> {
    // Only letters of ASCII change, so places in the one are places in the other.
    let before = &command[..command.to_ascii_lowercase().find(program)?];
    let dir = before.rsplit(['"', '\'']).next()?.strip_suffix(['/', '\\'])?;
    Some(PathBuf::from(dir.replace('/', "\\")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::tests::TestPlace;
    use std::fs;

    #[test]
    fn another_hearth_is_named_with_what_still_uses_it() {
        let t = TestPlace::new();
        let p = &t.place;
        let old = t.dir.path().join("old tools").join("bin");
        for dir in [&p.folder, &old] {
            fs::create_dir_all(dir).unwrap();
            PROGRAMS.iter().for_each(|name| fs::write(dir.join(name), "x").unwrap());
        }
        let claude = p.paths.claude_projects_dir.parent().unwrap();
        fs::create_dir_all(claude).unwrap();
        let settings = |dir: &Path| {
            let command = format!("\"{}/hearth.exe\" hook", dir.display().to_string().replace('\\', "/"));
            let all = serde_json::json!({ "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": command }] }] } });
            fs::write(claude.join("settings.json"), all.to_string()).unwrap();
        };
        let path = |text: String| registry::set(&p.environment_key, "Path", &registry::Value::text(&text)).unwrap();

        assert_eq!(notes(p, &p.folder), Vec::<String>::new(), "nothing uses the other one");
        settings(&p.folder);
        path(format!(r"C:\Windows;{};C:\no such folder", p.folder.display()));
        assert_eq!(notes(p, &p.folder), Vec::<String>::new(), "this one is no other");
        settings(&old);
        assert_eq!(notes(p, &p.folder), [format!("Another Hearth is in {}, still used by Claude Code's settings.", old.display())]);
        path(format!("{};{}", old.display(), p.folder.display()));
        assert_eq!(notes(p, &p.folder), [format!("Another Hearth is in {}, still used by your PATH and Claude Code's settings.", old.display())]);
        fs::remove_dir_all(&old).unwrap();
        assert_eq!(notes(p, &p.folder), Vec::<String>::new(), "it is gone");
    }
}
