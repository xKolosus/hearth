mod anvil_cmd;
mod app;
mod cli;
mod follow;
mod inbox_hook;
mod input;
mod machine_lock;
mod mail_cmd;
mod state;
mod statusline_tee;
mod view;

use clap::Parser;

fn main() {
    hearth_core::key_vault::open();
    if let Err(e) = cli::execute(cli::Cli::parse()) {
        eprintln!("hearth: {e}");
        std::process::exit(1);
    }
}
