mod anvil_tools;
mod hand_over;
mod held_slots;
mod identity;
mod plan_tool;
mod read_tools;
mod server;
mod wait_tool;

#[cfg(test)]
mod anvil_tools_tests;

use hearth_core::HearthPaths;
use std::io;

fn main() {
    hearth_core::key_vault::open();
    let paths = HearthPaths::discover();
    let stdin = io::stdin();
    server::process_stream(&paths, stdin.lock(), io::stdout());
}
