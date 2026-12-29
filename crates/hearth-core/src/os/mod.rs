//! Where Hearth's core meets the operating system: process liveness, the machine's memory, secrets, the job
//! objects `hearth run` measures a build with, and folder change notifications. Windows first; other systems get the same functions, some reporting
//! "unknown" until their backend lands.

mod capped;
mod exclusive;
mod file_lock;
mod file_users;
mod job;
mod machine;
mod networks;
mod own_window;
mod page_engine;
mod parent;
mod path_now;
mod process;
mod ready;
mod secret;
mod shell;
#[cfg(windows)]
pub mod startup;
pub mod vault;
mod watch;

pub use capped::{first_line_capped, output_capped, wait_capped, Waited, TIMED_OUT_EXIT};
pub use exclusive::listen_alone;
pub use file_lock::{lock_path_for, FileLock};
pub use file_users::file_users;
pub use job::{start_tracked, JobMeter, JobUsage};
pub use machine::{computer_name, machine_totals, os_info, free_ram_mb, MachineTotals};
pub use networks::{adapter_addresses, AdapterAddress, NetworkKind};
pub use own_window::spawn_in_window;
pub use page_engine::{get_page_engine, has_page_engine};
pub use parent::parent_pid;
pub use path_now::path_now;
#[cfg(windows)]
use path_now::{registry_text, CURRENT_USER};
pub use process::{end_process_tree, is_pid_alive, keep_handles_from_children, pid_state, process_started_filetime, SystemProbe};
pub use ready::wait_for_connection;
pub use secret::{random_token, same_secret};
pub use shell::{git_bash_candidates, is_bare_bash, is_wsl_launcher, resolve_run_program, resolve_with, RunProgram};
pub use watch::{watch_folder, FolderChange, FolderWatch};
