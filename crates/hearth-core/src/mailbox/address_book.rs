//! The address book: each live session gets a short name from its repo and title ("hearth-auto-inbox"), so agents
//! and Cosmin can write to a name instead of a UUID. Pure: built from the snapshot's sessions.

use crate::model::{Provider, SessionLifecycle, SessionRecord};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;

/// Title words a name keeps after the repo.
const TITLE_WORDS: usize = 2;
/// Id characters added when two sessions would share a name.
const ID_SUFFIX: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentEntry {
    pub name: String,
    pub id: String,
    pub provider: Provider,
    pub repo: String,
    pub title: String,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Live sessions (active now or within a day), newest first, each with a unique short name. Subagents and
/// archived sessions have no mailbox worth writing to.
pub fn address_book(sessions: &[SessionRecord], now: DateTime<Utc>) -> Vec<AgentEntry> {
    let mut live: Vec<&SessionRecord> = sessions
        .iter()
        .filter(|s| !s.is_subagent)
        .filter(|s| matches!(s.lifecycle(now), SessionLifecycle::Live | SessionLifecycle::Fresh))
        .collect();
    live.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let names: Vec<String> = live.iter().map(|s| base_name(&s.repo, &s.title, &s.id)).collect();
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for n in &names {
        *uses.entry(n.as_str()).or_default() += 1;
    }
    live.iter()
        .zip(&names)
        .map(|(s, n)| AgentEntry {
            name: if uses[n.as_str()] > 1 { format!("{n}-{}", id_prefix(&s.id)) } else { n.clone() },
            id: s.id.clone(),
            provider: s.provider,
            repo: s.repo.clone(),
            title: s.title.clone(),
            updated_at: s.updated_at,
        })
        .collect()
}

/// The entry `to` names: a full id, or a short name (any case). `None` leaves `to` as it was given.
pub fn resolve<'a>(book: &'a [AgentEntry], to: &str) -> Option<&'a AgentEntry> {
    let to = to.trim();
    book.iter()
        .find(|e| e.id == to)
        .or_else(|| book.iter().find(|e| e.name.eq_ignore_ascii_case(to)))
}

/// "repo-first-words"; a session without a title is named by its id.
fn base_name(repo: &str, title: &str, id: &str) -> String {
    let repo = slug(repo);
    let words: Vec<String> = slug(title).split('-').filter(|w| !w.is_empty()).take(TITLE_WORDS).map(str::to_string).collect();
    let tail = if words.is_empty() { id_prefix(id) } else { words.join("-") };
    if repo.is_empty() {
        tail
    } else {
        format!("{repo}-{tail}")
    }
}

/// Lowercase letters and digits, everything else one dash.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn id_prefix(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).take(ID_SUFFIX).collect::<String>().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionStatus, TokenUsage};
    use chrono::{Duration, TimeZone};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap()
    }

    fn rec(id: &str, repo: &str, title: &str, hours_ago: i64) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider: Provider::Google,
            model: "Gemini 4 Neon".into(),
            title: title.into(),
            repo: repo.into(),
            cwd: None,
            branch: None,
            status: SessionStatus::Idle,
            last_role: "assistant".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: None,
            updated_at: Some(now() - Duration::hours(hours_ago)),
            last_turn_secs: None,
            active_secs: 0.0,
            turn_count: 1,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            source_path: None,
            is_subagent: false,
            pending_questions: Vec::new(),
            archived: false,
            pinned: false,
            notes: String::new(),
            parent_session_id: None,
            custom_title: None,
            live: None,
        }
    }

    #[test]
    fn live_sessions_are_named_from_repo_and_title_newest_first() {
        let sessions = [
            rec("aaaa1111-x", "hearth", "Neon: the auto inbox plan", 2),
            rec("bbbb2222-y", "Parrots", "", 1),
            rec("cccc3333-z", "hearth", "old work", 48),
        ];
        let book = address_book(&sessions, now());
        let names: Vec<&str> = book.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["parrots-bbbb22", "hearth-neon-the"], "a day old is no longer live");
        assert_eq!(resolve(&book, "HEARTH-NEON-THE").unwrap().id, "aaaa1111-x");
        assert_eq!(resolve(&book, " aaaa1111-x ").unwrap().name, "hearth-neon-the");
        assert!(resolve(&book, "nobody").is_none());
    }

    #[test]
    fn two_sessions_with_the_same_name_are_told_apart_by_their_ids() {
        let sessions = [rec("1111aaaa-1", "hearth", "Review", 1), rec("2222bbbb-2", "hearth", "review!", 2)];
        let book = address_book(&sessions, now());
        assert_eq!(book.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["hearth-review-1111aa", "hearth-review-2222bb"]);
    }

    #[test]
    fn subagents_and_archived_sessions_have_no_address() {
        let mut sub = rec("s-1", "hearth", "sub", 1);
        sub.is_subagent = true;
        let mut gone = rec("g-1", "hearth", "gone", 1);
        gone.archived = true;
        assert!(address_book(&[sub, gone], now()).is_empty());
    }

    #[test]
    fn slugs_keep_letters_and_digits_with_single_dashes() {
        assert_eq!(slug("  Hearth / Desktop -- v2 "), "hearth-desktop-v2");
        assert_eq!(slug("¿Qué?"), "qu");
        assert_eq!(base_name("", "", "ABCD-1234-ef"), "abcd12");
    }
}
