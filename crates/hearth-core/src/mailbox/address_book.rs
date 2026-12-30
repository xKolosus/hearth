//! The address book: each live session gets a short name from its repo and title ("hearth-auto-inbox"), so agents
//! and Cosmin can write to a name instead of a UUID. Pure: built from the snapshot's sessions.

use super::access::is_person;
use crate::model::{LiveStatus, Provider, SessionLifecycle, SessionRecord, SessionStatus};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;

/// Title words a name keeps after the repo.
const TITLE_WORDS: usize = 2;
/// Id characters added when two sessions would share a name.
const ID_SUFFIX: usize = 6;
/// A session with one prompt that was over this soon was a program's call (`claude --print`), not a session to talk to.
const SHORT_RUN_SECS: i64 = 120;
/// A session begun in Hearth has no process between two prompts: a quick first one is listed this long.
const SHORT_RUN_SHOWN_SECS: i64 = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentEntry {
    pub name: String,
    pub id: String,
    pub provider: Provider,
    pub repo: String,
    pub title: String,
    pub updated_at: Option<DateTime<Utc>>,
    /// The process's state from the agent's live registry; `None` when no live process is known (closed, or
    /// archived in the agent's own app). Mail to a closed session waits until it runs again.
    pub live: Option<LiveStatus>,
    /// It answers or runs a tool now, by its own transcript: the only sign of one that another app runs (Antigravity in
    /// T3 Code, say).
    pub working: bool,
    /// One prompt, over within two minutes, some time ago, and no process: lists fold these away. Its name still resolves.
    pub short_run: bool,
}

impl AgentEntry {
    /// What is known of it now: busy or idle by the agent's live registry, busy too when its transcript says it works.
    pub fn state(&self) -> Option<LiveStatus> {
        self.live.or_else(|| self.working.then_some(LiveStatus::Busy))
    }
}

fn is_working(s: &SessionRecord) -> bool {
    matches!(s.status, SessionStatus::Answering | SessionStatus::ToolUse(_))
}

fn is_short_run(s: &SessionRecord, now: DateTime<Utc>) -> bool {
    let over_soon = s.started_at.zip(s.updated_at).is_some_and(|(from, to)| (to - from).num_seconds() < SHORT_RUN_SECS);
    let long_ago = s.updated_at.is_some_and(|t| (now - t).num_seconds() >= SHORT_RUN_SHOWN_SECS);
    s.live.is_none() && !s.status.is_active() && s.turn_count <= 1 && over_soon && long_ago
}

/// Sessions worth writing to (active now or within a day), those with a live process or at work first, then newest first,
/// each with a unique short name. Subagents and archived sessions have no mailbox worth writing to.
pub fn address_book(sessions: &[SessionRecord], now: DateTime<Utc>) -> Vec<AgentEntry> {
    let mut live: Vec<&SessionRecord> = sessions
        .iter()
        .filter(|s| !s.is_subagent)
        .filter(|s| matches!(s.lifecycle(now), SessionLifecycle::Live | SessionLifecycle::Fresh))
        .collect();
    let runs = |s: &SessionRecord| s.live.is_some() || is_working(s);
    live.sort_by(|a, b| runs(b).cmp(&runs(a)).then_with(|| b.updated_at.cmp(&a.updated_at)));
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
            live: s.live.as_ref().map(|l| l.status),
            working: is_working(s),
            short_run: is_short_run(s, now),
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

/// Who a message to `to` goes to: the id, and the assistant when Hearth knows the session. `to` is a short name, the id
/// of a session Hearth knows, one shaped like an id, or the person. Anything else is refused: a message stored under a
/// name that is no longer one would never reach anyone.
pub fn receiver(sessions: &[SessionRecord], to: &str, now: DateTime<Utc>) -> Result<(String, Option<Provider>), String> {
    let to = to.trim();
    let book = address_book(sessions, now);
    if let Some(e) = resolve(&book, to) {
        return Ok((e.id.clone(), Some(e.provider)));
    }
    let known = sessions.iter().find(|s| s.id == to).map(|s| s.provider);
    if known.is_some() || (!to.is_empty() && is_person(to)) || is_session_id(to) {
        return Ok((to.to_string(), known));
    }
    Err(unknown_name(&book, to))
}

/// Whether `s` has a session id's shape (a UUID: 8-4-4-4-12 hex digits), so it may be sent to as it is.
pub fn is_session_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The refusal for a `to` that is neither a known name nor an id: names follow titles, so an old one can stop
/// resolving, and a message stored under it would never reach anyone. Suggests names sharing its repo prefix
/// (or all of them), live ones first as the book orders them.
pub fn unknown_name(book: &[AgentEntry], to: &str) -> String {
    let to = to.trim();
    let repo = to.split('-').next().unwrap_or_default().to_ascii_lowercase();
    let same: Vec<&str> = book.iter().filter(|e| e.name.starts_with(&format!("{repo}-"))).map(|e| e.name.as_str()).collect();
    let pool: Vec<&str> = if same.is_empty() { book.iter().map(|e| e.name.as_str()).collect() } else { same };
    let list = pool.iter().take(8).copied().collect::<Vec<_>>().join(", ");
    let hint = if list.is_empty() { "no session has been active in the last day".to_string() } else { format!("try {list}") };
    format!("No session is named '{to}' (names follow titles and can change): {hint}. A full session id always works; `hearth agents` lists the names.")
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
            work: Default::default(),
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
    fn a_message_goes_to_a_name_an_id_or_the_person_and_never_to_a_name_nobody_has() {
        let sessions = [rec("aaaa1111-x", "hearth", "Neon: the auto inbox plan", 2), rec("cccc3333-z", "hearth", "old work", 48)];
        let to = |to: &str| receiver(&sessions, to, now());
        let known = Some(sessions[0].provider);
        assert_eq!(to("Hearth-Neon-The"), Ok(("aaaa1111-x".into(), known)));
        assert_eq!(to(" cccc3333-z "), Ok(("cccc3333-z".into(), known)), "too old for a name, its id still works");
        assert_eq!(to("person"), Ok(("person".into(), None)));
        let new = "0e0e0e0e-1111-4222-8333-444455556666";
        assert_eq!(to(new), Ok((new.into(), None)), "a session Hearth has not listed yet");
        assert!(to("hearth-old-plan").unwrap_err().contains("try hearth-neon-the"));
        assert!(to(" ").is_err());
    }

    #[test]
    fn two_sessions_with_the_same_name_are_told_apart_by_their_ids() {
        let sessions = [rec("1111aaaa-1", "hearth", "Review", 1), rec("2222bbbb-2", "hearth", "review!", 2)];
        let book = address_book(&sessions, now());
        assert_eq!(book.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["hearth-review-1111aa", "hearth-review-2222bb"]);
    }

    #[test]
    fn one_quick_prompt_with_no_process_is_a_short_run() {
        let short = |change: &dyn Fn(&mut SessionRecord)| {
            let mut s = rec("p-1", "payments", "The refund is retried", 1);
            s.started_at = s.updated_at.map(|t| t - Duration::seconds(40));
            change(&mut s);
            address_book(&[s], now())[0].short_run
        };
        assert!(short(&|_| ()));
        assert!(!short(&|s| s.turn_count = 2));
        assert!(!short(&|s| s.started_at = s.updated_at.map(|t| t - Duration::minutes(3))));
        assert!(!short(&|s| s.started_at = None), "not known");
        let just_now = |s: &mut SessionRecord| (s.started_at, s.updated_at) = (Some(now() - Duration::seconds(90)), Some(now() - Duration::seconds(50)));
        assert!(!short(&just_now), "its second prompt may be on its way");
        assert!(!short(&|s| s.live = Some(crate::model::LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false })));
        assert!(!short(&|s| s.status = SessionStatus::Answering));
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

    #[test]
    fn sessions_with_a_live_process_come_first_and_say_so() {
        // A session closed an hour ago (archived in the desktop app: no live process) is still addressable,
        // but must not read as live, and a live one five hours quiet must not sink below it.
        let closed = rec("c-1", "gatafy", "lead", 1);
        let mut running = rec("r-1", "hearth", "lead", 5);
        running.live = Some(crate::model::LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false });
        let book = address_book(&[closed, running], now());
        let order: Vec<(&str, Option<LiveStatus>)> = book.iter().map(|e| (e.id.as_str(), e.live)).collect();
        assert_eq!(order, vec![("r-1", Some(LiveStatus::Idle)), ("c-1", None)]);
    }

    #[test]
    fn a_session_at_work_is_busy_without_a_registry_that_says_so() {
        let mut works = rec("w-1", "hearth", "lead", 2);
        works.status = SessionStatus::ToolUse("Edit".into());
        let mut waits = rec("q-1", "hearth", "other", 1);
        waits.status = SessionStatus::Waiting;
        let book = address_book(&[waits, works], now());
        let states: Vec<_> = book.iter().map(|e| (e.id.as_str(), e.state())).collect();
        assert_eq!(states, [("w-1", Some(LiveStatus::Busy)), ("q-1", None)]);
    }

    #[test]
    fn only_uuids_pass_as_ids_and_an_unknown_name_is_refused_with_neighbours() {
        assert!(is_session_id("a3ea2d32-4f48-41c9-84d4-047ef816f03d"));
        assert!(!is_session_id("hearth-hearth-and"));
        assert!(!is_session_id("a3ea2d32-4f48-41c9-84d4"));
        let book = address_book(&[rec("a-1", "hearth", "from the other", 1), rec("b-2", "parrots", "props", 2)], now());
        let msg = unknown_name(&book, "hearth-hearth-and");
        assert!(msg.contains("'hearth-hearth-and'") && msg.contains("hearth-from-the") && !msg.contains("parrots"), "{msg}");
        assert!(unknown_name(&book, "zzz-x").contains("parrots-props"));
    }
}
