//! Puts away mail that nobody is there to read: unread for three days, in a session that is closed. "Closed" is what
//! `session_guard::open_state` says before it would resume a session for its mail, by every sign it reads. A session that
//! is open, or that cannot be told, keeps its mail where it is.

use crate::db::HearthDb;
use crate::mailbox::{is_session_id, OncePerPass, SessionProbe, HELD_PUT_AWAY};
use crate::model::{Provider, SessionRecord};
use crate::paths::HearthPaths;
use crate::session_guard::{open_state, Check};
use chrono::{DateTime, Duration, Utc};
use std::path::Path;

/// How long mail waits unread before it may be put away.
const AWAY_AFTER_DAYS: i64 = 3;
/// How often serve looks for such mail.
pub(super) const LOOK_EVERY_MINUTES: i64 = 60;

/// One look over the unread mail; `sessions` are the ones Hearth knows. Returns how many messages were put away.
pub(super) fn put_away(
    paths: &HearthPaths,
    db: &HearthDb,
    sessions: &[SessionRecord],
    probe: &dyn SessionProbe,
    now: DateTime<Utc>,
) -> usize {
    // The process list is slow: read once for all, and only when some mail is old enough.
    let probe = OncePerPass::new(probe);
    let mut away = 0;
    // What is for the person stays until they have seen it.
    for (to, _) in db.unread_message_counts().unwrap_or_default().into_iter().filter(|(to, _)| !to.is_empty()) {
        let Ok(mail) = db.read_inbox(&to, false, false, now) else { continue };
        let old: Vec<i64> =
            mail.iter().filter(|m| now - m.created_at >= Duration::days(AWAY_AFTER_DAYS)).map(|m| m.id).collect();
        if !old.is_empty() && closed(paths, sessions, &to, &probe, now) {
            away += db.note_held(&to, &old, HELD_PUT_AWAY, None, now).unwrap_or(0);
        }
    }
    away
}

/// Whether every sign was read and none says that `id` is open.
fn closed(paths: &HearthPaths, sessions: &[SessionRecord], id: &str, probe: &dyn SessionProbe, now: DateTime<Utc>) -> bool {
    let is_closed = |provider: Provider, transcript: Option<&Path>| {
        open_state(paths, provider, id, &Check::Mail { transcript }, probe, now).is_closed()
    };
    match sessions.iter().find(|s| s.id == id) {
        // OpenCode gives no sign of who has a session open.
        Some(s) => s.provider != Provider::OpenCode && is_closed(s.provider, s.source_path.as_deref()),
        // A name no session goes by: nobody opens it.
        None if !is_session_id(id) => true,
        // Gone from Hearth's list, and by its id a Claude or an agy session: closed for both, or it stays.
        None => is_closed(Provider::Anthropic, None) && is_closed(Provider::Google, None),
    }
}
