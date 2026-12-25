//! Which session this MCP server speaks for in the mailbox. The first session id its agent names (in
//! any mailbox tool) binds the server for its whole life; serve then knows the sender
//! from the key it gave, not from what a message claims. A later call naming another id cannot send as it and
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
pub const SESSION_ID: &str = "Your own session id (your conversation's id), needed once: later calls remember it.";

/// The session this server is bound to, binding it to `named` first if nothing is bound yet.
pub fn bind(named: Option<&str>) -> Result<String, String> {
    if let Some(session) = current() {
        return Ok(session);
    }
    let named = named.map(str::trim).filter(|s| !s.is_empty()).ok_or(
        "Give your own session id once, as session_id (`hearth_agents` lists it): it binds this Hearth server to your \
         session, and later calls remember it.",
    )?;
    // Another call may have been quicker: the first stays.
    with_bound(|b| b.get_or_insert_with(|| Binding { session: named.to_string(), key: None }).session.clone())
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

fn key(paths: &HearthPaths, provider: Option<Provider>) -> Result<SessionKey, String> {
    let Binding { session, key } = with_bound(|b| b.clone())?.ok_or("no session bound yet")?;
    if let Some(key) = key {
        return Ok(key);
    }
    let register = Request::Register { session: session.clone(), provider, pid: std::process::id() };
    let key = match Client::connect_or_start(paths)?.call(register)? {
        Response::Registered { key } => key,
        Response::Error { message } => return Err(message),
        other => return Err(format!("Unexpected reply from hearth serve: {other:?}")),
    };
    with_bound(|b| {
        if let Some(b) = b.as_mut().filter(|b| b.session == session) {
            b.key = Some(key.clone());
        }
    })?;
    Ok(key)
}

fn forget_key() {
    let _ = with_bound(|b| {
        if let Some(b) = b.as_mut() {
            b.key = None;
        }
    });
}
