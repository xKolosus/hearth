//! What the tray knows of one session, and the counts and icon state drawn from a set of them. Pure: `follow`
//! builds the views from serve's stored snapshot; `view`, `menu_model` and `notices` read them.

use chrono::{DateTime, Duration, Utc};
use hearth_core::{truncate_clean, LiveStatus, Provider, SessionRecord, SessionStatus, WorkspaceSnapshot};

/// A question left this long ago no longer counts as waiting on Cosmin. The desktop still lists it; the tray stops
/// counting it, so one abandoned ask cannot keep the badge lit for good.
pub const STALE_ASK_HOURS: i64 = 24;
/// Session titles are clipped to this many characters in menu rows and notices.
const TITLE_CHARS: usize = 48;
/// An idle session with no live process, quiet this long, is not tracked at all: no row shows it and no notice
/// can come from it, so the tray builds no view for it.
const FORGET_IDLE_MINUTES: i64 = 30;

/// What a waiting session asks for: an answer to its question, or leave to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Question,
    Permission,
}

impl Ask {
    pub fn word(self) -> &'static str {
        match self {
            Ask::Question => "question",
            Ask::Permission => "permission",
        }
    }

    pub fn phrase(self) -> &'static str {
        match self {
            Ask::Question => "asks a question",
            Ask::Permission => "waits for permission",
        }
    }
}

/// A session as the tray sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    NeedsYou(Ask),
    /// In a turn: its live process says busy, or (with no live registry) its transcript is answering or in a tool.
    Working,
    /// Open in a live process and waiting for its next prompt.
    Open,
    /// Its last step failed.
    Failed,
    /// No live process and not working.
    Idle,
}

/// Who wrote the session's last entry. A run that goes quiet right after a tool call is usually inside a long tool
/// (a build), not finished: transcripts say nothing while a tool runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastSpeaker {
    User,
    Assistant,
    Tool,
}

impl LastSpeaker {
    /// hearth-core's `SessionRecord::last_role` holds "user", "assistant" or "tool" (claude.rs, agy.rs).
    fn of(role: &str) -> LastSpeaker {
        match role {
            "user" => LastSpeaker::User,
            "tool" => LastSpeaker::Tool,
            _ => LastSpeaker::Assistant,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionView {
    pub id: String,
    /// Which agent runs the session; its short tag leads the menu row.
    pub provider: Provider,
    pub repo: String,
    pub title: String,
    pub activity: Activity,
    pub last_speaker: LastSpeaker,
    pub updated_at: Option<DateTime<Utc>>,
}

impl SessionView {
    /// `None` for sessions the tray leaves out: archived ones, subagents (their parent session stands for them), and
    /// idle ones long quiet.
    pub fn from_record(r: &SessionRecord, now: DateTime<Utc>) -> Option<SessionView> {
        if r.archived || r.is_subagent {
            return None;
        }
        let live = r.live.as_ref().map(|l| l.status);
        let activity = match (&r.status, live) {
            (SessionStatus::Waiting, _) if is_recent(r.updated_at, now) || r.live.as_ref().is_some_and(|l| l.asks) => {
                Activity::NeedsYou(if r.pending_questions.is_empty() { Ask::Permission } else { Ask::Question })
            }
            // A failed step is told whatever the process does next.
            (SessionStatus::Error(_), _) => Activity::Failed,
            // The live registry knows better than a transcript's age.
            (_, Some(LiveStatus::Busy)) => Activity::Working,
            (_, Some(LiveStatus::Idle)) => Activity::Open,
            (SessionStatus::Waiting | SessionStatus::Idle, None) => Activity::Idle,
            (SessionStatus::Answering | SessionStatus::ToolUse(_), None) => Activity::Working,
        };
        let quiet_long = !r.updated_at.is_some_and(|t| now - t < Duration::minutes(FORGET_IDLE_MINUTES));
        if activity == Activity::Idle && quiet_long {
            return None;
        }
        let title = if r.title.trim().is_empty() { r.short_id().to_string() } else { r.title.clone() };
        Some(SessionView {
            id: r.id.clone(),
            provider: r.provider,
            repo: r.repo.clone(),
            title,
            activity,
            last_speaker: LastSpeaker::of(&r.last_role),
            updated_at: r.updated_at,
        })
    }

    /// "repo · title" on one line, the title clipped; with `tagged`, "[TAG] " first to tell providers apart.
    pub fn label(&self, tagged: bool) -> String {
        let text = format!("{} · {}", self.repo, truncate_clean(&self.title, TITLE_CHARS));
        if tagged {
            format!("[{}] {text}", self.provider.short_tag())
        } else {
            text
        }
    }

    pub fn needs_you(&self) -> bool {
        matches!(self.activity, Activity::NeedsYou(_))
    }

    pub fn is_working(&self) -> bool {
        self.activity == Activity::Working
    }

    /// Open in a live process and waiting for a prompt.
    pub fn is_open(&self) -> bool {
        self.activity == Activity::Open
    }
}

fn is_recent(updated: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    updated.is_some_and(|t| now - t < Duration::hours(STALE_ASK_HOURS))
}

/// The sessions of a stored snapshot the tray shows or tracks.
pub fn sessions_of(ws: &WorkspaceSnapshot, now: DateTime<Utc>) -> Vec<SessionView> {
    ws.all_sessions.iter().filter_map(|r| SessionView::from_record(r, now)).collect()
}

/// `live` counts working sessions only, so a waiting one is counted once, under `needs_you`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub live: usize,
    pub needs_you: usize,
    pub unread_mail: u32,
}

impl Counts {
    pub fn of(sessions: &[SessionView], unread_mail: u32) -> Counts {
        Counts {
            live: sessions.iter().filter(|s| s.is_working()).count(),
            needs_you: sessions.iter().filter(|s| s.needs_you()).count(),
            unread_mail,
        }
    }
}

/// The badge on the tray's emblem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    Normal,
    Working,
    NeedsYou,
}

impl IconState {
    /// Needing Cosmin outranks working: it is the one state that waits on him.
    pub fn of(c: &Counts) -> IconState {
        if c.needs_you > 0 {
            IconState::NeedsYou
        } else if c.live > 0 {
            IconState::Working
        } else {
            IconState::Normal
        }
    }
}

/// "1 needs you", "2 need you".
pub fn needs_you_phrase(n: usize) -> String {
    if n == 1 {
        "1 needs you".into()
    } else {
        format!("{n} need you")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hearth_core::{QuestionPrompt, TokenUsage};

    pub fn record(id: &str, status: SessionStatus, updated_at: DateTime<Utc>) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            provider: Provider::Anthropic,
            model: "claude".into(),
            title: format!("title of {id}"),
            custom_title: None,
            live: None,
            repo: "hearth".into(),
            cwd: None,
            branch: None,
            status,
            last_role: "assistant".into(),
            last_message: String::new(),
            recent_messages: Vec::new(),
            started_at: Some(updated_at),
            updated_at: Some(updated_at),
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
        }
    }

    pub fn view(id: &str, activity: Activity) -> SessionView {
        SessionView {
            id: id.into(),
            provider: Provider::Google,
            repo: "hearth".into(),
            title: format!("title of {id}"),
            activity,
            last_speaker: LastSpeaker::Assistant,
            updated_at: Some(Utc::now()),
        }
    }

    #[test]
    fn statuses_map_to_what_the_tray_shows() {
        let now = Utc::now();
        let act = |status| SessionView::from_record(&record("a", status, now), now).unwrap().activity;
        assert_eq!(act(SessionStatus::Answering), Activity::Working);
        assert_eq!(act(SessionStatus::ToolUse("Bash".into())), Activity::Working);
        assert_eq!(act(SessionStatus::Idle), Activity::Idle);
        assert_eq!(act(SessionStatus::Error("step failed".into())), Activity::Failed);
        assert_eq!(act(SessionStatus::Waiting), Activity::NeedsYou(Ask::Permission));
    }

    #[test]
    fn a_live_process_says_busy_or_open_and_a_dead_one_falls_back_to_the_transcript() {
        use hearth_core::LiveState;
        let now = Utc::now();
        let act = |status, live: Option<LiveStatus>| {
            let mut r = record("a", status, now);
            r.live = live.map(|status| LiveState { status, since: Some(now), name: None, asks: false });
            SessionView::from_record(&r, now).unwrap().activity
        };
        // Busy in a long tool call though the transcript went quiet; open and idle though it just wrote.
        assert_eq!(act(SessionStatus::Idle, Some(LiveStatus::Busy)), Activity::Working);
        assert_eq!(act(SessionStatus::Answering, Some(LiveStatus::Idle)), Activity::Open);
        assert_eq!(act(SessionStatus::Error("x".into()), Some(LiveStatus::Idle)), Activity::Failed, "a failure wins");
        assert_eq!(act(SessionStatus::Error("x".into()), None), Activity::Failed);
        // A question outranks what the process says.
        assert_eq!(act(SessionStatus::Waiting, Some(LiveStatus::Busy)), Activity::NeedsYou(Ask::Permission));
        // No live process: the transcript's status, as before.
        assert_eq!(act(SessionStatus::Answering, None), Activity::Working);
        assert_eq!(act(SessionStatus::Idle, None), Activity::Idle);
    }

    #[test]
    fn long_quiet_idle_sessions_are_not_tracked_but_open_ones_are() {
        use hearth_core::LiveState;
        let now = Utc::now();
        let old = now - Duration::minutes(FORGET_IDLE_MINUTES + 1);
        assert!(SessionView::from_record(&record("i", SessionStatus::Idle, old), now).is_none());
        assert!(SessionView::from_record(&record("i", SessionStatus::Idle, now), now).is_some());
        let mut open = record("o", SessionStatus::Idle, old);
        open.live = Some(LiveState { status: LiveStatus::Idle, since: None, name: None, asks: false });
        assert_eq!(SessionView::from_record(&open, now).unwrap().activity, Activity::Open);
    }

    #[test]
    fn a_waiting_session_with_a_question_asks_one_and_an_old_one_no_longer_counts() {
        let now = Utc::now();
        let mut r = record("q", SessionStatus::Waiting, now);
        r.pending_questions = vec![QuestionPrompt { question: "Which?".into(), options: vec![], is_multi_select: false }];
        assert_eq!(SessionView::from_record(&r, now).unwrap().activity, Activity::NeedsYou(Ask::Question));
        let old = record("o", SessionStatus::Waiting, now - Duration::hours(STALE_ASK_HOURS + 1));
        assert_eq!(SessionView::from_record(&old, now), None, "an abandoned ask is not tracked at all");
    }

    #[test]
    fn archived_and_subagent_sessions_are_left_out() {
        let now = Utc::now();
        let mut archived = record("a", SessionStatus::Answering, now);
        archived.archived = true;
        let mut sub = record("s", SessionStatus::Answering, now);
        sub.is_subagent = true;
        assert!(SessionView::from_record(&archived, now).is_none());
        assert!(SessionView::from_record(&sub, now).is_none());
    }

    #[test]
    fn the_last_role_and_an_empty_title_are_read() {
        let now = Utc::now();
        let mut r = record("0123456789abcdef", SessionStatus::Idle, now);
        r.title = "  ".into();
        r.last_role = "tool".into();
        let v = SessionView::from_record(&r, now).unwrap();
        assert_eq!(v.title, "01234567");
        assert_eq!(v.last_speaker, LastSpeaker::Tool);
        assert_eq!(v.provider, Provider::Anthropic, "the record's provider is carried over");
        assert_eq!(v.label(true), "[CLAUDE] hearth · 01234567");
        assert_eq!(v.label(false), "hearth · 01234567");
        r.last_role = "user".into();
        assert_eq!(SessionView::from_record(&r, now).unwrap().last_speaker, LastSpeaker::User);
    }

    #[test]
    fn every_provider_gets_its_own_tag_in_the_label() {
        let tags: Vec<String> = Provider::ALL
            .iter()
            .map(|&p| {
                let mut v = view("x", Activity::Working);
                v.provider = p;
                let label = v.label(true);
                assert!(label.ends_with("] hearth · title of x"), "{label}");
                label[..label.find(']').unwrap() + 1].to_string()
            })
            .collect();
        assert_eq!(tags[0], "[AGY]");
        assert_eq!(tags[1], "[CLAUDE]");
        assert!(tags.contains(&"[OC]".to_string()));
        assert!(tags.contains(&"[GROQ]".to_string()));
        let mut unique = tags.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), Provider::ALL.len(), "tags must tell all providers apart: {tags:?}");
    }

    #[test]
    fn counts_keep_waiting_and_working_apart_and_pick_the_icon() {
        let sessions = vec![
            view("w1", Activity::Working),
            view("w2", Activity::Working),
            view("n", Activity::NeedsYou(Ask::Question)),
            view("i", Activity::Idle),
            view("o", Activity::Open),
        ];
        let c = Counts::of(&sessions, 2);
        assert_eq!(c, Counts { live: 2, needs_you: 1, unread_mail: 2 });
        assert_eq!(IconState::of(&c), IconState::NeedsYou);
        assert_eq!(IconState::of(&Counts { live: 1, ..Counts::default() }), IconState::Working);
        assert_eq!(IconState::of(&Counts { unread_mail: 3, ..Counts::default() }), IconState::Normal);
    }

    #[test]
    fn needs_you_is_said_in_good_english() {
        assert_eq!(needs_you_phrase(1), "1 needs you");
        assert_eq!(needs_you_phrase(3), "3 need you");
    }
}
