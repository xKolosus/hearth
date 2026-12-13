mod anvil_tools;
mod server;

use hearth_core::HearthPaths;
use std::io;

fn main() {
    let paths = HearthPaths::discover();
    let stdin = io::stdin();
    let stdout = io::stdout();
    server::process_stream(&paths, stdin.lock(), stdout.lock());
}
