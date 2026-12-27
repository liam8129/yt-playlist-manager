//! Desktop GUI entry point (`ypm-gui`), built with the `gui` feature.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process;
use yt_playlist_manager::{config, gui};

fn main() {
    let home = config::default_home_dir();
    let cfg = match config::load_or_create(&home) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(1);
        }
    };

    if let Err(err) = gui::run(&home, &cfg) {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
