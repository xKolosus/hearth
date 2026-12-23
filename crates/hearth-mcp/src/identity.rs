//! Which session this MCP server speaks for in the mailbox. The first session id its agent names (as
//! `from_session_id` or as the inbox to read) binds the server for its whole life; serve then knows the sender
//! from the key it gave, not from what a message claims. A later call naming another id cannot send as it and
//! only peeks at its inbox. If serve no longer knows the key (it restarted), the same session registers again.

use hearth_core::mailbox::SessionKey;
use hearth_core::serve::{Client, Request, Response};
use hearth_core::{HearthPaths, Provider};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub session: String,
    /// `None` until registered, and again after serve refused the key.
    key: Option<SessionKey>,
}

/// The binding of this process. Its session never changes once set.
static BOUND: Mutex<Option<Binding>> = Mutex::new(None);

/// The session this server is bound to, binding it to `named` first if nothing is bound yet.
pub fn bind(named: Option<&str>) -> Result<String, String> {
    let mut bound = BOUND.lock().map_err(|_| "the session binding is unusable; restart the agent".to_string())?;
    if let Some(b) = bound.as_ref() {
        return Ok(b.session.clone());
    }
    let named = named.map(str::trim).filter(|s| !s.is_empty()).ok_or(
        "Give your own session id (from_session_id, or session_id when reading): the first one binds this Hearth \
         server to your session.",
    )?;
    *bound = Some(Binding { session: named.to_string(), key: None });
    Ok(named.to_string())
}

/// The session this server is bound to, if its agent has named one yet.
pub fn current() -> Option<String> {
    BOUND.lock().ok()?.as_ref().map(|b| b.session.clone())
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

fn key(paths: &HearthPaths, provider: Option<Provider>) -> Result<SessionKey, String> {
    let session = {
        let bound = BOUND.lock().map_err(|_| "the session binding is unusable".to_string())?;
        let b = bound.as_ref().ok_or("no session bound yet")?;
        if let Some(k) = &b.key {
            return Ok(k.clone());
        }
        b.session.clone()
    };
    let register = Request::Register { session: session.clone(), provider, pid: std::process::id() };
    let key = match Client::connect_or_start(paths)?.call(register)? {
        Response::Registered { key } => key,
        Response::Error { message } => return Err(message),
        other => return Err(format!("Unexpected reply from hearth serve: {other:?}")),
    };
    if let Ok(mut bound) = BOUND.lock() {
        if let Some(b) = bound.as_mut().filter(|b| b.session == session) {
            b.key = Some(key.clone());
        }
    }
    Ok(key)
}

fn forget_key() {
    if let Ok(mut bound) = BOUND.lock() {
        if let Some(b) = bound.as_mut() {
            b.key = None;
        }
    }
}

/// Unbinds (tests only: each test plays a fresh agent process).
#[cfg(test)]
pub fn reset() {
    if let Ok(mut bound) = BOUND.lock() {
        *bound = None;
    }
}
