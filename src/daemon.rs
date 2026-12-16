//! Headless background loop that periodically runs `sync::sync_all`.

use crate::config;
use crate::sync;
use crate::tools;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Polls configured playlists on `sync_interval_minutes`, reloading config each cycle.
pub fn run(home: &Path) -> Result<(), String> {
    println!("ypm daemon started (home: {})", home.display());
    let mut last_update_check: Option<Instant> = None;

    loop {
        let mut cfg = config::load_or_create(home)?;
        let _ = sync::discover_folder_playlists(home, &mut cfg);
        if last_update_check.is_none_or(|t| t.elapsed() >= tools::YTDLP_UPDATE_INTERVAL) {
            match tools::update_ytdlp(home, &cfg) {
                Ok(msg) => println!("{msg}"),
                Err(err) => eprintln!("yt-dlp update check failed: {err}"),
            }
            last_update_check = Some(Instant::now());
        }

        if cfg.playlists.is_empty() {
            println!("No playlists configured; waiting...");
        } else if let Err(err) = sync::sync_all(home, &cfg, None) {
            eprintln!("Sync cycle error: {err}");
        }

        let minutes = cfg
            .sync_interval_minutes
            .max(crate::config::MIN_SYNC_INTERVAL_MINUTES);
        thread::sleep(Duration::from_secs(minutes * 60));
    }
}
