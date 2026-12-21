//! Headless background loop that periodically runs `sync::sync_all`.

use crate::config;
use crate::sync;
use crate::tools;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const PAUSE_POLL_INTERVAL: Duration = Duration::from_secs(5);

pub fn paused_flag_path(home: &Path) -> PathBuf {
    home.join("cache").join("daemon.paused")
}

/// Returns true when the user has paused background syncing via the GUI or CLI.
pub fn is_paused(home: &Path) -> bool {
    paused_flag_path(home).is_file()
}

/// Persists pause state as a tiny marker file shared between the GUI and background daemon.
pub fn set_paused(home: &Path, paused: bool) -> Result<(), String> {
    let path = paused_flag_path(home);
    if paused {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
        fs::write(&path, b"paused\n")
            .map_err(|e| format!("Failed writing {}: {e}", path.display()))
    } else if path.exists() {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed removing {}: {e}", path.display()))
    } else {
        Ok(())
    }
}

/// Polls configured playlists on `sync_interval_minutes`, reloading config each cycle.
pub fn run(home: &Path) -> Result<(), String> {
    println!("ypm daemon started (home: {})", home.display());
    let mut last_update_check: Option<Instant> = None;
    let mut was_paused = false;

    loop {
        if is_paused(home) {
            if !was_paused {
                println!("Daemon paused; waiting...");
                was_paused = true;
            }
            thread::sleep(PAUSE_POLL_INTERVAL);
            continue;
        }
        if was_paused {
            println!("Daemon resumed.");
            was_paused = false;
        }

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
        let sleep_until = Instant::now() + Duration::from_secs(minutes * 60);
        while Instant::now() < sleep_until {
            if is_paused(home) {
                break;
            }
            let remaining = sleep_until.saturating_duration_since(Instant::now());
            thread::sleep(remaining.min(PAUSE_POLL_INTERVAL));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_pause_flag_file() {
        let home = std::env::temp_dir().join(format!("ypm_daemon_pause_{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);

        assert!(!is_paused(&home));
        set_paused(&home, true).expect("set paused");
        assert!(is_paused(&home));
        set_paused(&home, false).expect("clear paused");
        assert!(!is_paused(&home));
        // Clearing when already unpaused stays a no-op.
        set_paused(&home, false).expect("clear again");

        let _ = fs::remove_dir_all(&home);
    }
}
