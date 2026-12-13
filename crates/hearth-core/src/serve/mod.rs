//! `hearth serve`: the one process that writes Anvil's slots and the agent mailbox to hearth.db. Clients reach it
//! over loopback with a per-user token kept in the private `~/.hearth/serve.json`.

mod build_lock;
mod client;
mod endpoint;
mod external_lock;
mod instance;
mod job_tree;
mod protocol;
mod scan;
mod server;
mod service;
mod settings;

#[cfg(test)]
mod service_tests;

pub use build_lock::{lock_line, remove_if_slot, slot_marker, try_take, Taken};
pub use client::{hearth_exe, Client};
pub use endpoint::{endpoint_path, Endpoint};
pub use external_lock::{parse_lock_line, LockFile, LockSource};
pub use job_tree::{slot_job_name, JobTrees, SystemJobTrees, TreeEnd};
pub use protocol::{Envelope, Request, Response, SlotAsk, SlotView, StatusView};
pub use scan::{lock_state, LockState, Published, ScanBoard, MAX_WAIT};
pub use server::serve;
pub use service::{FreeRam, Service, SystemRam};
pub use settings::AnvilSettings;
