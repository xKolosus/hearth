//! `HEARTH_TRAY_TRACE=1`: the tray appends one line per event (a feed, a menu applied or skipped, a click and what
//! came of it) to `~/.hearth/tray.log`. Off, it costs one check of a cached flag.

use chrono::{DateTime, Utc};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const VAR: &str = "HEARTH_TRAY_TRACE";
const FILE_NAME: &str = "tray.log";

static LOG: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Whether the variable's value turns tracing on: anything but empty, "0" or "false".
pub fn enabled(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        None | Some("" | "0") => false,
        Some(v) => !v.eq_ignore_ascii_case("false"),
    }
}

/// Reads the variable once, at start-up.
pub fn init(state_dir: &Path) {
    let on = enabled(std::env::var(VAR).ok().as_deref());
    let _ = LOG.set(on.then(|| state_dir.join(FILE_NAME)));
}

/// "2026-12-19T10:00:00.000Z click: open session abc", on one line.
pub fn format_line(now: DateTime<Utc>, text: &str) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("{} {flat}\n", now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Appends `text()` to the log when tracing is on; `text` is not even built otherwise.
pub fn log(text: impl FnOnce() -> String) {
    let Some(Some(path)) = LOG.get() else { return };
    let line = format_line(Utc::now(), &text());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_turns_tracing_on_unless_it_says_no() {
        assert!(enabled(Some("1")));
        assert!(enabled(Some("yes")));
        assert!(!enabled(None));
        assert!(!enabled(Some("")));
        assert!(!enabled(Some(" 0 ")));
        assert!(!enabled(Some("FALSE")));
    }

    #[test]
    fn a_line_is_stamped_and_kept_on_one_line() {
        let at = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        assert_eq!(format_line(at, "menu\napplied"), "2027-01-15T08:00:00.000Z menu applied\n");
    }
}
