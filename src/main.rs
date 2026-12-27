//! Thin binary entry point that routes CLI commands to `commands`, `console_cli`, or `gui`.

mod cache;
mod cli;
mod commands;
mod config;
mod console_cli;
mod daemon;
mod gui;
mod markdown;
mod push;
mod sync;
mod tools;

use cli::Command;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

fn main() {
    let command = match cli::parse() {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(1);
        }
    };

    if let Command::Help(topic) = command {
        cli::print_help(topic.as_deref());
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

    let result = match command {
        Command::Gui => gui::run(&home, &mut cfg),
        Command::Console { log_path } => console_cli::run(&home, log_path.map(PathBuf::from)),
        Command::Clear => {
            let mut out = io::stdout();
            let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
            let _ = out.flush();
            Ok(())
        }
        Command::Exit => Ok(()),
        other => commands::run(&home, &mut cfg, other, true, cli::use_color()).map(|lines| {
            for line in lines {
                println!("{line}");
            }
        }),
    };

    if let Err(err) = result {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
