//! What went wrong when the window stopped because of a fault of its own: written to a file as it happens, and said the
//! next time Hearth opens. The file stays in Hearth's folder.

use hearth_core::paths::HearthPaths;
use std::path::{Path, PathBuf};

const FRESH: &str = "crash.txt";
const TOLD: &str = "crash-last.txt";

/// Writes the note of every fault from here on.
pub fn watch(paths: &HearthPaths) {
    let file = paths.hearth_state_dir.join(FRESH);
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |fault| {
        // A test build shows its own.
        let _ = std::fs::write(&file, note(&fault.to_string(), &std::backtrace::Backtrace::force_capture().to_string()));
        usual(fault);
    }));
}

fn note(fault: &str, trace: &str) -> String {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    format!("Hearth {} stopped on {now}\r\n\r\n{fault}\r\n\r\n{trace}\r\n", env!("CARGO_PKG_VERSION"))
}

/// Where the note of the last time is, when it has not been told yet.
pub fn untold(state_dir: &Path) -> Option<PathBuf> {
    let told = state_dir.join(TOLD);
    std::fs::rename(state_dir.join(FRESH), &told).ok().map(|()| told)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_is_told_once_and_its_note_stays() {
        let dir = std::env::temp_dir().join(format!("hearth-crash-note-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(untold(&dir), None);
        std::fs::write(dir.join(FRESH), note("panicked at made_up.rs:1:2: made up", "0: somewhere")).unwrap();
        let told = untold(&dir).unwrap();
        let text = std::fs::read_to_string(&told).unwrap();
        assert!(text.contains("made_up.rs:1:2") && text.contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(untold(&dir), None);
        assert!(told.is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
