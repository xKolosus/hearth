//! The mailbox's requests as serve answers them. Who is asking comes from the session key, never from the message:
//! a registered session sends only as itself and marks only its own mail read; a request with no key is a token
//! holder's shell. The rules are `mailbox::access`; this only applies them around hearth.db.

use super::protocol::{Request, Response};
use crate::anvil::ProcessProbe;
use crate::db::HearthDb;
use crate::mailbox::{may_mark_read, sender_for, Caller, SenderRegistry, SessionKey};
use crate::os::random_token;
use chrono::{DateTime, Utc};

/// Answers a mailbox request; anything else is refused.
pub(super) fn handle(
    db: &HearthDb,
    senders: &mut SenderRegistry,
    probe: &dyn ProcessProbe,
    req: Request,
    now: DateTime<Utc>,
) -> Response {
    match req {
        Request::Register { session, provider, pid } => {
            let secret = match random_token() {
                Ok(s) => s,
                Err(e) => return Response::error(e),
            };
            match senders.register(&session, provider, pid, secret, |p| probe.is_alive(p)) {
                Ok(key) => Response::Registered { key },
                Err(e) => Response::error(e.to_string()),
            }
        }
        Request::Send { mut message, key } => {
            let caller = match caller_of(senders, key.as_ref()) {
                Ok(c) => c,
                Err(refused) => return refused,
            };
            let (from, check) = match sender_for(&caller, message.from_session_id.as_deref()) {
                Ok(s) => s,
                Err(e) => return Response::error(e.to_string()),
            };
            if let Caller::Session(me) = &caller {
                message.from_provider = senders.provider_of(me).or(message.from_provider);
            }
            message.from_session_id = Some(from);
            match db.send_agent_message_as(message, check, now) {
                Ok(id) => Response::Sent { id },
                Err(e) => Response::error(e.to_string()),
            }
        }
        Request::Inbox { session, all, mark_read, key, route } => {
            let caller = match caller_of(senders, key.as_ref()) {
                Ok(c) => c,
                Err(refused) => return refused,
            };
            // Someone else's inbox is read as a peek, whatever was asked.
            let mark = mark_read && may_mark_read(&caller, &session);
            match db.read_inbox_via(&session, all, mark, route, now) {
                Ok(messages) => Response::Inbox { messages },
                Err(e) => Response::error(e),
            }
        }
        Request::Message { id, mark_read, key, route } => {
            let caller = match caller_of(senders, key.as_ref()) {
                Ok(c) => c,
                Err(refused) => return refused,
            };
            let found = match db.agent_message(id, false, now) {
                Ok(f) => f,
                Err(e) => return Response::error(e),
            };
            if let Some(m) = found.as_ref().filter(|m| mark_read && may_mark_read(&caller, &m.to_session_id)) {
                // Its whole body is shown: read, whatever delivered it first.
                if let Err(e) = db.mark_delivered(&m.to_session_id, &[m.id], route, true, now) {
                    return Response::error(e);
                }
            }
            Response::Inbox { messages: found.into_iter().collect() }
        }
        Request::MarkRead { session, ids, key, route, tell } => {
            let caller = match caller_of(senders, key.as_ref()) {
                Ok(c) => c,
                Err(refused) => return refused,
            };
            if !may_mark_read(&caller, &session) {
                return Response::error(format!("{session}'s inbox is peek-only for another session"));
            }
            // A digest: one line per message, so only a message that line held whole counts as read.
            match db.mark_delivered_ids(&session, &ids, route, false, now) {
                Ok(ids) if tell => Response::Marked { ids },
                Ok(_) => Response::Ok,
                Err(e) => Response::error(e),
            }
        }
        Request::Outbox { session, limit } => match db.sent_messages(&session, limit) {
            Ok(messages) => Response::Inbox { messages },
            Err(e) => Response::error(e),
        },
        _ => Response::error("not a mailbox request"),
    }
}

/// The caller a key proves, or the shell without one. A key serve does not know is refused, not read as a shell.
fn caller_of(senders: &SenderRegistry, key: Option<&SessionKey>) -> Result<Caller, Response> {
    match key {
        None => Ok(Caller::Shell),
        Some(k) => senders.caller(k).ok_or_else(|| Response::KeyRefused {
            message: format!("serve does not know this key for session {}: register again", k.session),
        }),
    }
}
