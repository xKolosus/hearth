//! Where Hearth's core meets the operating system: process liveness, the machine's memory, secrets, and the job
//! objects `hearth run` measures a build with. Windows first; other systems get the same functions, some reporting
//! "unknown" until their backend lands.

mod capped;
mod job;
mod machine;
mod process;
mod secret;

pub use capped::{wait_capped, Waited, TIMED_OUT_EXIT};
pub use job::{JobMeter, JobUsage};
pub use machine::{machine_totals, free_ram_mb, MachineTotals};
pub use process::{is_pid_alive, SystemProbe};
pub use secret::random_token;
