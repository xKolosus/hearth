mod anvil_cmd;
mod app;
mod cli;
mod follow;
mod input;
mod machine_lock;
mod state;
mod view;
mod worktree_cmd;

use clap::Parser;

fn main() {
    if let Err(e) = cli::execute(cli::Cli::parse()) {
        eprintln!("hearth: {e}");
        std::process::exit(1);
    }
}
