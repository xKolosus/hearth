//! Serve's one shared scan. The desktop app and the TUI used to walk every transcript folder themselves every few
//! seconds (about 12,000 file checks each time). Now serve watches the folders, re-reads only the transcripts
//! Windows names, publishes a generation number, and the front ends read the stored result from hearth.db.
//!
//! - `lock_policy`: what the build lock allows (domain).
//! - `planner`: Parrots master's rules, pure (domain).
//! - `board`: the published generation front ends wait on.
//! - `scanner`: the thread that applies the planner to folders, transcripts and hearth.db.

mod board;
mod lock_policy;
mod planner;
mod scanner;

pub use board::{Published, ScanBoard, MAX_WAIT};
pub use lock_policy::{lock_state, LockState};
pub use scanner::start;
