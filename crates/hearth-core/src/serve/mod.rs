//! `hearth serve`: the one process that writes Anvil's slots and the agent mailbox to hearth.db. Clients reach it
//! over loopback with a per-user token kept in the private `~/.hearth/serve.json`.

mod artifact_refresh;
mod build_lock;
mod client;
mod endpoint;
mod external_lock;
mod focus_notes;
mod gateway_keeper;
mod instance;
mod job_tree;
mod mail_away;
mod mail_desk;
mod mail_waker;
mod phone_lease;
mod protocol;
mod quota_refresh;
mod rules;
mod scan;
mod server;
mod service;
mod settings;
mod ticker;
mod tree_ender;
mod wait;
mod woken_turn;

#[cfg(test)]
mod focus_service_tests;
#[cfg(test)]
mod mail_away_tests;
#[cfg(test)]
mod mail_waker_tests;
#[cfg(test)]
mod phone_lease_tests;
#[cfg(test)]
mod service_tests;

pub use build_lock::{lock_line, other_lock_held, remove_if_slot, slot_marker, try_take, written_by_anvil, Taken};
pub use client::{hearth_exe, Client};
pub use endpoint::{endpoint_path, Endpoint};
pub use external_lock::{effective_build_lock, parse_lock_line, LockFile, LockSource};
pub use gateway_keeper::{GatewayKeeper, GATEWAY_PROGRAM};
pub use job_tree::{slot_job_name, JobTrees, SystemJobTrees, TreeEnd};
pub(crate) use phone_lease::is_device_name;
pub use phone_lease::{conflict_message, normalize_device, PhoneHolder, PhoneLease, PhoneLeaseBook, MAX_TTL_SECS, TTL_SECS};
pub use protocol::{Envelope, GatewayOrder, HoldAge, Request, Response, SlotAsk, SlotView, StatusView};
pub use scan::{lock_state, LockState, Published, ScanBoard, MAX_WAIT};
pub use server::serve;
pub use service::{FreeRam, Service, SystemRam};
pub use settings::{AnvilSettings, LOCK_HANDOFF_SECS};
pub use tree_ender::EndOn;
pub use wait::{wait_for, KeptClient, SlotEvent, SlotWait, WaitEnd, WaitPlan, WAIT_PAUSE};
