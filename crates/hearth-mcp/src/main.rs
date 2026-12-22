mod anvil_tools;
mod held_slots;
mod identity;
mod own_lock;
mod plan_tool;
mod quota_report;
mod read_tools;
mod server;

#[cfg(test)]
mod anvil_tools_tests;

use hearth_core::HearthPaths;
use std::io;

fn main() {
    hearth_core::key_vault::open();
    let paths = HearthPaths::discover();
    let stdin = io::stdin();
    let stdout = io::stdout();
    server::process_stream(&paths, stdin.lock(), stdout.lock());
}
