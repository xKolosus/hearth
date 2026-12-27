//! Which session this MCP server speaks for in the mailbox. The one Claude Code says the process that started this server
//! is in, or with another assistant the first session id its agent names (in any mailbox tool), binds the server for its
//! whole life; serve then knows the sender from the key it gave, not from what a message claims. A later call naming another id cannot send as it and
//! only peeks at its inbox. If serve no longer knows the key (it restarted), the same session registers again.

use hearth_core::mailbox::SessionKey;
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthPaths, Provider};
#[cfg(not(test))]
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub session: String,
    /// `None` until registered, and again after serve refused the key.
    key: Option<SessionKey>,
    /// True when bound automatically from the parent Claude Code process (never cleared on error).
    from_starter: bool,
}

/// The binding of this process. Its session never changes once set.
#[cfg(not(test))]
static BOUND: Mutex<Option<Binding>> = Mutex::new(None);

#[cfg(not(test))]
fn with_bound<T>(act: impl FnOnce(&mut Option<Binding>) -> T) -> Result<T, String> {
    let mut bound = BOUND.lock().map_err(|_| "the session binding is unusable; restart the agent".to_string())?;
    Ok(act(&mut bound))
}

// Each test plays an agent's process of its own, and they run side by side.
#[cfg(test)]
thread_local! {
    static BOUND: std::cell::RefCell<Option<Binding>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_bound<T>(act: impl FnOnce(&mut Option<Binding>) -> T) -> Result<T, String> {
    Ok(BOUND.with(|b| act(&mut b.borrow_mut())))
}

/// How every mailbox tool describes its `session_id`.
pub const SESSION_ID: &str = "Your own session id (your conversation's id), needed once: later calls remember it. Claude Code may leave it out.";

/// The session this server is bound to, binding it first if nothing is bound yet: to the Claude session that started this
/// server, whatever its agent names, or without one to `named`.
pub fn bind(paths: &HearthPaths, named: Option<&str>) -> Result<String, String> {
    if let Some(session) = current() {
        return Ok(session);
    }
    let starter_id = starter(paths);
    let from_starter = starter_id.is_some();
    let named = starter_id
        .or_else(|| named.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .ok_or(
            "Give your own session id once, as session_id (`hearth_agents` lists it): it binds this Hearth server to your \
             session, and later calls remember it.",
        )?;
    // Another call may have been quicker: the first stays.
    with_bound(|b| {
        b.get_or_insert_with(|| Binding { session: named, key: None, from_starter })
            .session
            .clone()
    })
}

/// The Claude session whose program started this server. Another assistant started from inside a Claude session starts
/// its own server, so it is never taken for that session.
fn starter(paths: &HearthPaths) -> Option<String> {
    hearth_core::claude::live::session_of_process(&paths.claude_sessions_dir(), hearth_core::os::parent_pid()?)
}

/// The session this server is bound to, if its agent has named one yet.
pub fn current() -> Option<String> {
    with_bound(|b| b.as_ref().map(|b| b.session.clone())).ok()?
}

/// Sends a mailbox request carrying this session's key, registering first when needed and once more if serve
/// refuses the key. `make` builds the request around the key.
pub fn call_with_key(
    paths: &HearthPaths,
    provider: Option<Provider>,
    make: impl Fn(SessionKey) -> Request,
) -> Result<Response, String> {
    for _ in 0..2 {
        let key = key(paths, provider)?;
        match Client::connect_or_start(paths)?.call(make(key))? {
            Response::KeyRefused { .. } => forget_key(),
            other => return Ok(other),
        }
    }
    Err("hearth serve refused this session's key twice; restart the agent".into())
}

/// Ensures the bound session is registered with `hearth serve` before starting a long wait.
pub fn ensure_registered(paths: &HearthPaths, provider: Option<Provider>) -> Result<(), String> {
    key(paths, provider).map(|_| ())
}

fn key(paths: &HearthPaths, provider: Option<Provider>) -> Result<SessionKey, String> {
    let Binding { session, key, from_starter } = with_bound(|b| b.clone())?.ok_or("no session bound yet")?;
    if let Some(key) = key {
        return Ok(key);
    }
    let register = Request::Register { session: session.clone(), provider, pid: std::process::id() };
    let key = match Client::connect_or_start(paths)?.call(register)? {
        Response::Registered { key } => key,
        Response::Error { message } => {
            if !from_starter {
                forget_binding(&session);
            }
            return Err(format!("{message} Do not retry with the same session_id."));
        }
        other => return Err(format!("Unexpected reply from hearth serve: {other:?}")),
    };
    with_bound(|b| {
        if let Some(b) = b.as_mut().filter(|b| b.session == session) {
            b.key = Some(key.clone());
        }
    })?;
    Ok(key)
}

fn forget_binding(session: &str) {
    let _ = with_bound(|b| {
        if b.as_ref().is_some_and(|cur| cur.session == session && !cur.from_starter) {
            *b = None;
        }
    });
}

fn forget_key() {
    let _ = with_bound(|b| {
        if let Some(b) = b.as_mut() {
            b.key = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_server_that_claude_started_knows_its_session_and_any_other_asks_for_it() {
        let dir = TempDir::new().unwrap();
        let paths = HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("projects"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        };
        let parent = hearth_core::os::parent_pid().expect("the program that runs the tests");
        let registry = paths.claude_sessions_dir();
        std::fs::create_dir_all(&registry).unwrap();
        let entry = |pid: u32, says: u32, session: &str| {
            std::fs::write(registry.join(format!("{pid}.json")), format!(r#"{{"pid":{says},"sessionId":"{session}"}}"#)).unwrap()
        };
        // A Claude that runs, but did not start this server; and an entry that is about another process.
        entry(std::process::id(), std::process::id(), "another");
        entry(parent, std::process::id(), "not-its-own");
        assert!(bind(&paths, None).unwrap_err().contains("Give your own session id once"));
        entry(parent, parent, "mine");
        assert_eq!(bind(&paths, Some("another-sessions-id")).as_deref(), Ok("mine"), "it is who it is, whatever it says");
        assert_eq!(bind(&paths, None).as_deref(), Ok("mine"));
        // Bound for good, as when its agent names it.
        entry(parent, parent, "later");
        assert_eq!(bind(&paths, Some("later")).as_deref(), Ok("mine"));
    }
}
