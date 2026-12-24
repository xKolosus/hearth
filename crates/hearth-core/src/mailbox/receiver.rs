//! What the receiver of a message is doing, in one line for its sender: when it can be expected to see the message.
//! Only signs that are cheap and sure are read (Claude's live registry, agy's presence lock, Hearth's own lock; never the
//! process list), and what they do not say is not said. Nothing is decided on this line: a resume asks `session_guard`.

use super::access::is_person;
use super::session_owner::SessionProbe;
use super::session_probe::SystemSessionProbe;
use crate::claude::live::read_live_with;
use crate::model::{LiveStatus, Provider, SessionRecord};
use crate::paths::HearthPaths;
use crate::session_guard::{agy_presence_lock, claude_holder, held_by_hearth, lock_path};

const BUSY: &str = "It is busy; it sees this at its next step.";
const IDLE: &str = "It is open and has finished its turn; it sees this at its next turn.";
const OPEN: &str = "It is open; it sees this at its next step or turn.";
pub const RECEIVER_CLOSED: &str = CLOSED;
const CLOSED: &str = "It is closed; it sees this when it is opened again.";
const BY_PROMPT: &str = "It sees this with the next prompt it is sent from Hearth.";
const CANNOT_TELL: &str = "Hearth cannot tell whether it is open.";
const NOT_KNOWN: &str = "Hearth knows no such session: check the id.";
const THE_PERSON: &str = "The person sees it in Hearth's agent chat.";

/// The line for a message just left for `id`. `sessions` are the ones Hearth knows; `provider` is what the sender said of
/// a session that is not among them.
pub fn receiver_line(paths: &HearthPaths, sessions: &[SessionRecord], id: &str, provider: Option<Provider>) -> String {
    line_with(paths, sessions, id.trim(), provider, &SystemSessionProbe)
}

fn line_with(
    paths: &HearthPaths,
    sessions: &[SessionRecord],
    id: &str,
    provider: Option<Provider>,
    probe: &dyn SessionProbe,
) -> String {
    if is_person(id) {
        return THE_PERSON.to_string();
    }
    let known = sessions.iter().find(|s| s.id == id);
    if let Some(sub) = known.filter(|s| s.is_subagent) {
        let lead = sub.parent_session_id.as_deref().map_or(String::new(), |lead| format!(": {lead}"));
        return format!("It is a subagent, which gets no mail: write to its lead{lead}.");
    }
    let Some(provider) = known.map(|s| s.provider).or(provider) else {
        // Any session may be a Claude one that Hearth has not listed yet: its registry would know.
        return match claude_line(paths, id, probe) {
            Some(open) if open != CLOSED => open,
            _ => NOT_KNOWN,
        }
        .to_string();
    };
    let line = match provider {
        Provider::Anthropic => claude_line(paths, id, probe).unwrap_or(CANNOT_TELL),
        Provider::Google => agy_line(paths, id, probe).unwrap_or(CANNOT_TELL),
        Provider::OpenCode => if in_hearth(paths, id) { BUSY } else { CANNOT_TELL },
        _ => BY_PROMPT,
    };
    // Closed is said only of a session that is there to be opened again.
    let line = if line == CLOSED && known.is_none() { NOT_KNOWN } else { line };
    line.to_string()
}

fn claude_line(paths: &HearthPaths, id: &str, probe: &dyn SessionProbe) -> Option<&'static str> {
    let registry = paths.claude_sessions_dir();
    let live = read_live_with(&registry, Some(id), |entry| probe.runs(entry)).ok()?;
    match claude_holder(&live, id).map(|s| s.status) {
        Some(LiveStatus::Busy) => Some(BUSY),
        Some(LiveStatus::Idle) => Some(IDLE),
        None if in_hearth(paths, id) => Some(BUSY),
        // A Claude Code that keeps no registry says nothing about who is open.
        None => registry.is_dir().then_some(CLOSED),
    }
}

fn agy_line(paths: &HearthPaths, id: &str, probe: &dyn SessionProbe) -> Option<&'static str> {
    // The Antigravity app was never seen to read mail.
    if paths.is_agy_app_session(id) {
        return None;
    }
    if in_hearth(paths, id) {
        return Some(BUSY);
    }
    let holders = probe.holders(&agy_presence_lock(paths, id)).ok()?;
    Some(if holders.is_empty() { CLOSED } else { OPEN })
}

/// Whether a run of Hearth's holds the session. Looks only at a lock file that is there, so none is made for a made-up id.
fn in_hearth(paths: &HearthPaths, id: &str) -> bool {
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    plain && lock_path(&paths.hearth_state_dir, id).is_file() && held_by_hearth(&paths.hearth_state_dir, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::live::EntryProcess;
    use crate::mailbox::RunningProcess;
    use crate::session_guard::try_lock;
    use chrono::{DateTime, Utc};
    use std::path::Path;
    use tempfile::TempDir;

    const ID: &str = "5747cee4-ef4c-4285-b84d-27dcefa0b650";

    /// Every registry entry's process runs, or none can be asked about; who holds agy's lock.
    struct Fake {
        runs: Option<bool>,
        holders: Result<Vec<u32>, String>,
    }

    impl SessionProbe for Fake {
        fn processes(&self) -> Result<Vec<RunningProcess>, String> {
            panic!("the process list is too slow to ask for a line")
        }
        fn written_at(&self, _: &Path) -> Result<Option<DateTime<Utc>>, String> {
            Ok(None)
        }
        fn runs(&self, _: &EntryProcess) -> Option<bool> {
            self.runs
        }
        fn holders(&self, _: &Path) -> Result<Vec<u32>, String> {
            self.holders.clone()
        }
    }

    fn fake() -> Fake {
        Fake { runs: Some(true), holders: Ok(vec![]) }
    }

    fn paths(dir: &TempDir) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: dir.path().join("agy").join("brain"),
            claude_projects_dir: dir.path().join("claude").join("projects"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        }
    }

    fn session(provider: Provider) -> SessionRecord {
        let json = serde_json::json!({
            "id": ID, "provider": provider, "model": "", "title": "t", "repo": "hearth", "cwd": null, "branch": null,
            "status": crate::model::SessionStatus::Idle, "last_role": "", "last_message": "", "recent_messages": [],
            "started_at": null, "updated_at": null, "last_turn_secs": null, "active_secs": 0.0, "turn_count": 1,
            "tokens": crate::model::TokenUsage::default(), "images": [], "source_path": null
        });
        serde_json::from_value(json).unwrap()
    }

    fn registry(p: &HearthPaths, session: &str, status: &str) {
        std::fs::create_dir_all(p.claude_sessions_dir()).unwrap();
        let entry = format!(r#"{{"pid":4242,"sessionId":"{session}","status":"{status}"}}"#);
        std::fs::write(p.claude_sessions_dir().join("4242.json"), entry).unwrap();
    }

    #[test]
    fn a_claude_session_is_busy_idle_or_closed_as_its_registry_says() {
        let dir = TempDir::new().unwrap();
        let p = paths(&dir);
        let known = [session(Provider::Anthropic)];
        let line = |probe: &Fake| line_with(&p, &known, ID, None, probe);
        assert_eq!(line(&fake()), CANNOT_TELL, "no registry, nothing known");
        registry(&p, ID, "busy");
        assert_eq!(line(&fake()), BUSY);
        registry(&p, ID, "idle");
        assert_eq!(line(&fake()), IDLE);
        assert_eq!(line(&Fake { runs: None, ..fake() }), CANNOT_TELL, "a process that cannot be asked about");
        assert_eq!(line(&Fake { runs: Some(false), ..fake() }), CLOSED, "its process is gone");
        registry(&p, "another-session-0001", "busy");
        assert_eq!(line(&fake()), CLOSED);
        let _held = try_lock(&p.hearth_state_dir, ID, (777, None)).unwrap();
        assert_eq!(line(&fake()), BUSY, "Hearth runs it now");
    }

    #[test]
    fn an_agy_session_is_open_while_its_presence_lock_is_held() {
        let dir = TempDir::new().unwrap();
        let p = paths(&dir);
        let known = [session(Provider::Google)];
        let line = |holders| line_with(&p, &known, ID, None, &Fake { holders, ..fake() });
        assert_eq!(line(Ok(vec![31])), OPEN);
        assert_eq!(line(Ok(vec![])), CLOSED);
        assert_eq!(line(Err("no answer".into())), CANNOT_TELL);
    }

    #[test]
    fn the_others_get_what_is_true_of_them() {
        let dir = TempDir::new().unwrap();
        let p = paths(&dir);
        assert_eq!(line_with(&p, &[session(Provider::Groq)], ID, None, &fake()), BY_PROMPT);
        assert_eq!(line_with(&p, &[session(Provider::OpenCode)], ID, None, &fake()), CANNOT_TELL);
        let mut sub = session(Provider::Anthropic);
        sub.is_subagent = true;
        sub.parent_session_id = Some("lead-1".into());
        let line = line_with(&p, &[sub], ID, None, &fake());
        assert_eq!(line, "It is a subagent, which gets no mail: write to its lead: lead-1.");
    }

    #[test]
    fn an_unknown_id_is_said_to_be_unknown_and_makes_no_file() {
        let dir = TempDir::new().unwrap();
        let p = paths(&dir);
        registry(&p, "new-session-0001", "busy");
        assert_eq!(line_with(&p, &[], ID, None, &fake()), NOT_KNOWN);
        assert_eq!(line_with(&p, &[], ID, Some(Provider::Anthropic), &fake()), NOT_KNOWN);
        assert_eq!(line_with(&p, &[], "../../x", None, &fake()), NOT_KNOWN);
        assert_eq!(line_with(&p, &[], "person", None, &fake()), THE_PERSON);
        assert_eq!(line_with(&p, &[], "new-session-0001", None, &fake()), BUSY, "its registry knows it first");
        assert!(!p.hearth_state_dir.exists());
    }
}
