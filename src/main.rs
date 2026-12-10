use clap::Parser;
use pk_cli_core::output;

use tiktok::cli::Cli;
use tiktok::commands;

fn main() {
    let cli = Cli::parse();
    if let Err(e) = commands::run(&cli) {
        std::process::exit(output::fail(&e, cli.common.json));
    }
}
