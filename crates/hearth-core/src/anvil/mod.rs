//! Anvil: the machine's job queue. Jobs ask for a weight of the budget (cores, RAM, disk, or the whole machine for a
//! timed bench); lighter ones run side by side, heavy ones wait their turn, and a slot ends when its holder releases
//! it, its process dies or its lease lapses. Pure: the OS and storage meet it through `hearth serve`.

mod backfill;
mod budget;
mod focus;
mod focus_turns;
mod forecast;
mod keep_limit;
pub(crate) mod store;
mod learned;
mod night;
mod order;
mod release_secrets;
mod scheduler;
mod slot;
mod weight;

#[cfg(test)]
mod backfill_tests;
#[cfg(test)]
mod focus_replay;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod scheduler_tests;

pub use backfill::{
    BackfillRule, SlotCap, DEFAULT_SHORT_JOB_MINUTES, HEAD_AGING_MINUTES, LONG_HEAD_MINUTES, MAX_SHORT_JOB_MINUTES,
};
pub use budget::{Budget, Load, MOST_JOBS, RESERVE_CORES, RESERVE_RAM_MB};
pub use focus::{next_clock, Focus, FocusBook, SlotProject, MAX_FOCUS_HOURS};
pub use focus_turns::{MOST_MINUTES_OF_OTHERS, MOST_PASSES};
pub use forecast::expected_starts;
pub use keep_limit::{keep_limit, past_keep_limit, MIN_KEEP_MINUTES};
pub use store::{FinishedCount, RECENT_FINISHED};
pub use release_secrets::{check_release, ReleaseCheck};
pub use night::{
    expected_run_secs, Deferral, NightRule, NightWindow, DEFAULT_LONG_EXCLUSIVE_MINUTES, DEFAULT_NIGHT_WINDOW,
};
pub use order::Order;
pub use learned::{cmd_key, resolve_weight, LearnedWeight, Usage, EMA_ALPHA, HEAVY_DISK_MB, MIN_SAMPLES};
pub use scheduler::{BudgetSummary, Event, Policy, ProcessProbe, ReapReason, SchedError, Scheduler};
pub use slot::{Slot, SlotId, SlotRequest, SlotState};
pub use weight::{DiskLoad, JobKind, Weight};
