//! `hearth serve`: the one process that writes Anvil's slots and the agent mailbox to hearth.db. Clients reach it
//! over loopback with a per-user token kept in the private `~/.hearth/serve.json`.

mod client;
mod endpoint;
mod external_lock;
mod protocol;
mod server;
mod service;
mod settings;

#[cfg(test)]
mod service_tests;

pub use client::{hearth_exe, Client};
pub use endpoint::{endpoint_path, Endpoint};
pub use external_lock::{parse_lock_line, LockFile, LockSource};
pub use protocol::{Envelope, Request, Response, SlotAsk, SlotView, StatusView};
pub use server::serve;
pub use service::{FreeRam, Service, SystemRam};
pub use settings::AnvilSettings;
