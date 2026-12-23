//! When a per-tool hook looks at its session's inbox. It runs at every tool call, so it must cost next to nothing: two
//! file times say whether there is anything to look for, and hearth.db stays closed until then.
//!
//! - The stamp (`hook-tool/<session>`): when a hook last looked.
//! - The marker (`hook-tool/<session>.mail`): when mail for the session was last stored.
//!
//! A hook looks when the marker is not older than the stamp, or when its last look is a minute old (mail stored by an
//! older Hearth leaves no marker). No message is lost when the two cross: a hook stamps the time it had before it reads
//! the inbox, and the marker gets the time after the message is stored. So a message the read missed always has a
//! marker at least as new as that stamp, and the next call looks. The other way round costs one look for nothing.

use crate::db::HearthDb;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How often a per-tool hook looks when nothing says that mail came.
pub const TOOL_LOOK_EVERY: Duration = Duration::from_secs(60);

/// Whether a per-tool hook for `session` should look at the inbox at `now` (taken before it reads anything); if so,
/// records that it does. Any error reads as "look".
pub fn tool_look_due(state_dir: &Path, session: &str, now: SystemTime) -> bool {
    let Some((stamp, marker)) = files(state_dir, session) else { return true };
    if let Some(last) = time_of(&stamp) {
        let within = now.duration_since(last).is_ok_and(|since| since < TOOL_LOOK_EVERY);
        if within && time_of(&marker).is_none_or(|mail| mail < last) {
            return false;
        }
    }
    touch(&stamp, now);
    true
}

/// The session's stamp and marker; `None` for an id that no file can be named after.
fn files(state_dir: &Path, session: &str) -> Option<(PathBuf, PathBuf)> {
    let name: String = session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect();
    let dir = state_dir.join("hook-tool");
    (!name.is_empty()).then(|| (dir.join(&name), dir.join(format!("{name}.mail"))))
}

fn time_of(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// Creates the file if needed and gives it exactly this time. One that cannot be written is left: the hook then looks
/// too often, or after its minute.
fn touch(file: &Path, at: SystemTime) {
    let _ = file.parent().map(std::fs::create_dir_all);
    let opened = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(file);
    let _ = opened.and_then(|f| f.set_modified(at));
}

impl HearthDb {
    /// Says that mail for `session` was just stored, so its next tool call looks.
    pub(super) fn mark_new_mail(&self, session: &str) {
        let state_dir = self.conn.path().and_then(|db| Path::new(db).parent());
        if let Some((_, marker)) = state_dir.and_then(|dir| files(dir, session)) {
            touch(&marker, SystemTime::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::NewMessage;
    use chrono::Utc;
    use std::collections::BTreeSet;
    use tempfile::TempDir;

    fn note(to: &str) -> NewMessage {
        NewMessage {
            from_provider: None,
            from_session_id: Some("lead".into()),
            to_provider: None,
            to_session_id: to.into(),
            repo: None,
            body: "please stop the job".into(),
            needs_action: Default::default(),
        }
    }

    fn open(dir: &TempDir) -> HearthDb {
        HearthDb::open_path(&dir.path().join("hearth.db")).unwrap()
    }

    #[test]
    fn without_mail_ten_calls_look_once_a_minute() {
        let dir = TempDir::new().unwrap();
        let start = SystemTime::now();
        let look = |session, secs| tool_look_due(dir.path(), session, start + Duration::from_secs(secs));
        let looks = (0..10).filter(|i| look("me-1", i * 6)).count();
        assert_eq!(looks, 1, "the first of ten calls in 54 seconds");
        assert!(look("me-1", 60), "a minute later it looks again");
        assert!(!look("me-1", 61));
        assert!(look("other-2", 61), "each session has its own minute");
        assert!(look("me-1", 10), "a clock gone back looks rather than going quiet");
    }

    #[test]
    fn a_message_right_after_a_look_is_seen_at_the_very_next_call() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        assert!(tool_look_due(dir.path(), "me-1", SystemTime::now()));
        assert!(tool_look_due(dir.path(), "other-2", SystemTime::now()));
        db.send_agent_message(note("me-1"), Utc::now()).unwrap();
        // The next call can come within the clock's own step.
        assert!(tool_look_due(dir.path(), "me-1", SystemTime::now()), "the next call looks");
        assert!(!tool_look_due(dir.path(), "other-2", SystemTime::now()), "nobody else's does");
        std::thread::sleep(Duration::from_millis(20));
        let _ = tool_look_due(dir.path(), "me-1", SystemTime::now());
        assert!(!tool_look_due(dir.path(), "me-1", SystemTime::now()), "then it is quiet again");
    }

    #[test]
    fn a_message_stored_while_a_hook_starts_or_reads_is_still_seen() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        // Stored between the hook's taking the time and its stamp: the stamp is older than the marker.
        let hook_began = SystemTime::now();
        db.send_agent_message(note("me-1"), Utc::now()).unwrap();
        assert!(tool_look_due(dir.path(), "me-1", hook_began));
        assert!(tool_look_due(dir.path(), "me-1", SystemTime::now()), "that read may have been too early: look once more");
        // At the very same time as the last look, as a coarse clock would say.
        let same = SystemTime::now() + Duration::from_secs(1);
        assert!(tool_look_due(dir.path(), "me-2", same));
        touch(&files(dir.path(), "me-2").unwrap().1, same);
        assert!(tool_look_due(dir.path(), "me-2", same + Duration::from_millis(1)));
    }

    #[test]
    fn mail_stored_while_hooks_run_at_the_same_time_is_never_missed() {
        let dir = TempDir::new().unwrap();
        let db = open(&dir);
        let path = dir.path().to_path_buf();
        let sender = std::thread::spawn(move || {
            let db = HearthDb::open_path(&path.join("hearth.db")).unwrap();
            let sent = |_| {
                std::thread::sleep(Duration::from_micros(300));
                db.send_agent_message(note("me-1"), Utc::now()).unwrap()
            };
            (0..40).map(sent).collect::<BTreeSet<i64>>()
        });
        let mut seen = BTreeSet::new();
        let mut hook = || {
            if tool_look_due(dir.path(), "me-1", SystemTime::now()) {
                seen.extend(db.read_inbox("me-1", false, false, Utc::now()).unwrap().iter().map(|m| m.id));
            }
        };
        while !sender.is_finished() {
            hook();
        }
        // The last message may have come after the last look: one more call must be enough.
        hook();
        assert_eq!(seen, sender.join().unwrap());
    }

    #[test]
    fn an_id_no_file_can_be_named_after_looks_and_writes_nothing() {
        let dir = TempDir::new().unwrap();
        assert!(tool_look_due(dir.path(), "../..", SystemTime::now()));
        open(&dir).send_agent_message(note("../.."), Utc::now()).unwrap();
        assert!(!dir.path().join("hook-tool").exists());
    }
}
