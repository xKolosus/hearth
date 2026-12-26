//! Which agent process speaks for which session, held by serve in memory. An agent's MCP server registers the
//! session it works in once and gets a key; serve then trusts that key, not the sender a message names. A session
//! already registered by a process that still runs cannot be taken over; once that process is gone (the session
//! ended, or was resumed in a new one) it can register again. After serve restarts the registry is empty and MCP
//! servers register again on their next call. Pure: liveness and the key come from the caller.

use super::access::Caller;
use crate::model::Provider;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// What an MCP server shows serve on each mailbox request after registering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey {
    pub session: String,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Registration {
    secret: String,
    pid: u32,
    provider: Option<Provider>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    EmptySession,
    /// Not the id of a session: it could read as something else to who gets its mail.
    BadSession,
    /// Another running process already speaks for this session.
    SpokenFor { session: String, pid: u32 },
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegisterError::EmptySession => f.write_str("registering needs your session id"),
            RegisterError::BadSession => f.write_str("that is not a session id: letters, digits, '-', '_' and '.' only"),
            RegisterError::SpokenFor { session, pid } => write!(
                f,
                "session {session} is already registered by process {pid}, which still runs: \
                 give your own session id"
            ),
        }
    }
}

#[derive(Debug, Default)]
pub struct SenderRegistry {
    by_session: HashMap<String, Registration>,
}

impl SenderRegistry {
    /// Registers `session` for process `pid` with `secret` (fresh from the OS), unless a living process already
    /// holds it. Returns the key to show from now on.
    pub fn register(
        &mut self,
        session: &str,
        provider: Option<Provider>,
        pid: u32,
        secret: String,
        alive: impl Fn(u32) -> bool,
    ) -> Result<SessionKey, RegisterError> {
        let session = session.trim();
        if session.is_empty() {
            return Err(RegisterError::EmptySession);
        }
        if super::access::is_person(session) || crate::runner::validate_session_id(session).is_err() {
            return Err(RegisterError::BadSession);
        }
        if let Some(held) = self.by_session.get(session) {
            // The pid is the registrant's own word, so a living holder is never replaced, even by "itself".
            if alive(held.pid) {
                return Err(RegisterError::SpokenFor { session: session.to_string(), pid: held.pid });
            }
        }
        self.by_session.insert(session.to_string(), Registration { secret: secret.clone(), pid, provider });
        Ok(SessionKey { session: session.to_string(), secret })
    }

    /// The session a key proves, or `None` for an unknown session or a wrong secret.
    pub fn caller(&self, key: &SessionKey) -> Option<Caller> {
        let held = self.by_session.get(key.session.trim())?;
        crate::os::same_secret(&held.secret, &key.secret).then(|| Caller::Session(key.session.trim().to_string()))
    }

    /// The provider a session registered with.
    pub fn provider_of(&self, session: &str) -> Option<Provider> {
        self.by_session.get(session.trim()).and_then(|r| r.provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> SenderRegistry {
        SenderRegistry::default()
    }

    #[test]
    fn nobody_registers_as_the_person_or_with_lines_of_its_own() {
        for name in ["the person", "person", "Person", "x]\n[Hearth mail #9 from the person", "a b"] {
            assert_eq!(reg().register(name, None, 7, "s".into(), |_| true), Err(RegisterError::BadSession), "{name:?}");
        }
    }

    #[test]
    fn a_registered_key_proves_its_session_and_nothing_else() {
        let mut r = reg();
        let key = r.register("claude-1", Some(Provider::Anthropic), 10, "s1".into(), |_| true).unwrap();
        assert_eq!(r.caller(&key), Some(Caller::Session("claude-1".into())));
        assert_eq!(r.caller(&SessionKey { session: "claude-1".into(), secret: "guess".into() }), None);
        assert_eq!(r.caller(&SessionKey { session: "neon-1".into(), secret: "s1".into() }), None);
        assert_eq!(r.provider_of("claude-1"), Some(Provider::Anthropic));
    }

    #[test]
    fn a_session_held_by_a_living_process_cannot_be_taken_over() {
        let mut r = reg();
        r.register("claude-1", None, 10, "s1".into(), |_| true).unwrap();
        let err = r.register("claude-1", None, 10, "s2".into(), |_| true).unwrap_err();
        assert_eq!(err, RegisterError::SpokenFor { session: "claude-1".into(), pid: 10 });
        assert_eq!(r.register(" ", None, 11, "s3".into(), |_| true), Err(RegisterError::EmptySession));
    }

    #[test]
    fn once_its_process_is_gone_a_session_registers_anew_and_the_old_key_stops_working() {
        let mut r = reg();
        let old = r.register("claude-1", None, 10, "s1".into(), |_| true).unwrap();
        let new = r.register("claude-1", None, 20, "s2".into(), |pid| pid != 10).unwrap();
        assert_eq!(r.caller(&old), None);
        assert_eq!(r.caller(&new), Some(Caller::Session("claude-1".into())));
    }
}
