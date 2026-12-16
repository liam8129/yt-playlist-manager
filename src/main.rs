//! CLI entry point and command router.

mod cache;
mod cli;
mod config;
mod daemon;
mod gui;
mod markdown;
mod push;
mod sync;
mod tools;

use cli::Command;
use std::process;

fn main() {
    let command = match cli::parse() {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(1);
        }
    };

    if command == Command::Help {
        cli::print_help();
        return;
    }

    let home = config::default_home_dir();
    let mut cfg = match config::load_or_create(&home) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(1);
        }
    };

    let result: Result<(), String> = match command {
        Command::Check => {
            tools::print_report(&home, &cfg);
            Ok(())
        }
        Command::Connect { url } => sync::connect(&home, &mut cfg, &url).map(|_| ()),
        Command::Sync { target } => {
            let _ = sync::discover_folder_playlists(&home, &mut cfg);
            sync::sync_all(&home, &cfg, target.as_deref()).map(|_| ())
        }
        Command::Daemon => daemon::run(&home),
        Command::Push {
            target,
            dry_run,
            yes,
        } => {
            let _ = sync::discover_folder_playlists(&home, &mut cfg);
            push::run(&home, &cfg, &target, dry_run, yes)
        }
        Command::Gui => gui::run(&home, &cfg),
        Command::Help => Ok(()),
    };

    if let Err(err) = result {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
