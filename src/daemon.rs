//! Headless background sync loop with detached launch and loopback control (`STATUS`/`STOP`/`SYNC`).

use crate::cache;
use crate::config;
use crate::sync::{self, SyncEvent};
use crate::tools;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const PAUSE_POLL_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonStatus {
    pub pid: u32,
    pub paused: bool,
    pub next_sync_epoch: Option<u64>,
}

pub fn paused_flag_path(home: &Path) -> PathBuf {
    home.join("cache").join("daemon.paused")
}

pub const GUI_PORT_FILE: &str = "cache/gui.port";

pub fn port_file_path(home: &Path) -> PathBuf {
    home.join("cache").join("daemon.port")
}

pub fn gui_port_file_path(home: &Path) -> PathBuf {
    home.join(GUI_PORT_FILE)
}

pub fn log_file_path(home: &Path) -> PathBuf {
    cache::logs_dir(home).join("daemon.log")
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
        fs::remove_file(&path).map_err(|e| format!("Failed removing {}: {e}", path.display()))
    } else {
        Ok(())
    }
}

fn send_port_control(port_file: &Path, cmd: &str) -> Option<String> {
    let raw = fs::read_to_string(port_file).ok()?;
    let port = raw.trim().parse::<u16>().ok()?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream.write_all(format!("{cmd}\n").as_bytes()).ok()?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply).ok()?;
    Some(reply.trim().to_string())
}

fn send_control(home: &Path, cmd: &str) -> Option<String> {
    send_port_control(&port_file_path(home), cmd)
}

/// Queries the running GUI instance over loopback; ignores stale port files.
pub fn gui_status(home: &Path) -> Option<u32> {
    let reply = send_port_control(&gui_port_file_path(home), "STATUS")?;
    let mut parts = reply.split_whitespace();
    if parts.next()? != "OK" {
        return None;
    }
    parts.next()?.parse::<u32>().ok()
}

/// Requests a clean shutdown of the running GUI/tray process. Returns `Ok(false)` if none is running.
pub fn stop_gui(home: &Path) -> Result<bool, String> {
    let port_file = gui_port_file_path(home);
    if gui_status(home).is_none() {
        remove_stale_port_file(&port_file);
        return Ok(false);
    }
    let _ = send_port_control(&port_file, "STOP");
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if gui_status(home).is_none() {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Timed out waiting for GUI to exit.".to_string())
}

fn remove_stale_port_file(port_file: &Path) {
    let Ok(raw) = fs::read_to_string(port_file) else {
        return;
    };
    let Ok(port) = raw.trim().parse::<u16>() else {
        let _ = fs::remove_file(port_file);
        return;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    // Only delete on definite refusal so a temporary timeout never orphans a live process.
    if let Err(err) = TcpStream::connect_timeout(&addr, Duration::from_millis(250))
        && err.kind() == std::io::ErrorKind::ConnectionRefused
    {
        let _ = fs::remove_file(port_file);
    }
}

/// Queries the running background daemon over loopback; ignores stale port files.
pub fn status(home: &Path) -> Option<DaemonStatus> {
    let reply = send_control(home, "STATUS")?;
    let mut parts = reply.split_whitespace();
    if parts.next()? != "OK" {
        return None;
    }
    let pid = parts.next()?.parse::<u32>().ok()?;
    let paused = parts.next()? == "paused";
    let next_sync_epoch = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0);
    Some(DaemonStatus {
        pid,
        paused,
        next_sync_epoch,
    })
}

/// Persists the pause flag and cancels any in-progress sync on the running daemon.
pub fn pause(home: &Path) -> Result<(), String> {
    set_paused(home, true)?;
    let _ = send_control(home, "PAUSE");
    Ok(())
}

/// Stops any running daemons inside `<real_home>/.ypm-dev-sandbox/*` and returns status lines.
pub fn stop_sandbox_daemons(real_home: &Path) -> Vec<String> {
    let root = real_home.with_file_name(".ypm-dev-sandbox");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        match stop(&dir) {
            Ok(true) => lines.push(format!("Sandbox daemon '{name}' stopped.")),
            Ok(false) => {}
            Err(err) => lines.push(format!("Sandbox daemon '{name}': {err}")),
        }
    }
    lines
}

/// Reports any running or paused daemons inside `<real_home>/.ypm-dev-sandbox/*`.
pub fn sandbox_statuses(real_home: &Path) -> Vec<String> {
    let root = real_home.with_file_name(".ypm-dev-sandbox");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if let Some(st) = status(&dir) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let state = if st.paused { "paused" } else { "running" };
            lines.push(format!("Sandbox daemon '{name}' is {state} (pid {}).", st.pid));
        }
    }
    lines
}

/// Requests a clean shutdown of the background daemon. Returns `Ok(false)` if none is running.
pub fn stop(home: &Path) -> Result<bool, String> {
    let Some(_) = status(home) else {
        remove_stale_port_file(&port_file_path(home));
        return Ok(false);
    };
    let _ = send_control(home, "STOP");
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if status(home).is_none() {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Timed out waiting for daemon to exit.".to_string())
}

/// Wakes a sleeping background daemon so it starts a sync cycle immediately.
pub fn trigger_sync(home: &Path) -> bool {
    trigger_sync_target(home, None)
}

/// Wakes a sleeping background daemon to sync all playlists (`None`) or one named playlist.
pub fn trigger_sync_target(home: &Path, target: Option<&str>) -> bool {
    let cmd = match target {
        Some(name) if !name.trim().is_empty() => format!("SYNC {}", name.trim()),
        _ => "SYNC".to_string(),
    };
    send_control(home, &cmd).is_some_and(|r| r.starts_with("OK"))
}

/// Cancels any active sync on the background daemon and starts syncing `target` immediately.
pub fn force_sync_target(home: &Path, target: Option<&str>) -> bool {
    let cmd = match target {
        Some(name) if !name.trim().is_empty() => format!("FORCE_SYNC {}", name.trim()),
        _ => "FORCE_SYNC".to_string(),
    };
    send_control(home, &cmd).is_some_and(|r| r.starts_with("OK"))
}

fn spawn_detached_ypm(home: &Path, args: &[&str], env_key: &str) -> Result<u32, String> {
    let log_path = log_file_path(home);
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let exe = tools::find_app_binary("ypm")
        .ok_or_else(|| "Could not locate `ypm` binary next to this executable or on PATH.".to_string())?;
    let log_out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("Failed opening {}: {e}", log_path.display()))?;
    let log_err = log_out
        .try_clone()
        .map_err(|e| format!("Failed duplicating log handle: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        const FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
        let child = Command::new(&exe)
            .args(args)
            .env("YPM_HOME", home)
            .env(env_key, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err))
            .creation_flags(FLAGS)
            .spawn()
            .map_err(|e| format!("Failed starting background process: {e}"))?;
        Ok(child.id())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let spawned = Command::new("setsid")
            .arg(&exe)
            .args(args)
            .env("YPM_HOME", home)
            .env(env_key, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_out.try_clone().map_err(|e| e.to_string())?))
            .stderr(Stdio::from(log_err.try_clone().map_err(|e| e.to_string())?))
            .spawn();
        let child = match spawned {
            Ok(c) => c,
            Err(_) => Command::new(&exe)
                .args(args)
                .env("YPM_HOME", home)
                .env(env_key, "1")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_out))
                .stderr(Stdio::from(log_err))
                .spawn()
                .map_err(|e| format!("Failed starting background process: {e}"))?,
        };
        Ok(child.id())
    }
}

/// Spawns `ypm daemon` detached from the current terminal, logging to `cache/logs/daemon.log`.
pub fn spawn_detached(home: &Path) -> Result<String, String> {
    if let Some(st) = status(home) {
        let state = if st.paused { "paused" } else { "running" };
        return Ok(format!(
            "Daemon is already {state} (pid {}). Log: {}",
            st.pid,
            log_file_path(home).display()
        ));
    }

    // Clear any stale pause flag from the previous session so starting the daemon runs immediately.
    let _ = set_paused(home, false);
    let log_path = log_file_path(home);
    spawn_detached_ypm(home, &["daemon"], "YPM_DAEMON_DETACHED")?;

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(st) = status(home) {
            return Ok(format!(
                "Daemon started in background (pid {}). Log: {}",
                st.pid,
                log_path.display()
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(format!(
        "Daemon launched in background. Log: {}",
        log_path.display()
    ))
}

fn append_log(log_path: &Path, line: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "{line}");
        let _ = f.flush();
    }
}

fn log_daemon(log_path: &Path, foreground: bool, line: &str) {
    // When detached, stdout is already redirected to `daemon.log`, so printing once avoids duplicates.
    println!("{line}");
    if foreground {
        append_log(log_path, line);
    }
}

fn start_control_listener(
    home: &Path,
    stop_flag: Arc<AtomicBool>,
    sync_cancel: Arc<AtomicBool>,
    wake_target: Arc<Mutex<Option<Option<String>>>>,
    next_sync_epoch: Arc<AtomicU64>,
) -> Option<(PathBuf, String)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let port_str = port.to_string();
    let port_file = port_file_path(home);
    if let Some(parent) = port_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&port_file, &port_str).ok()?;
    let home_bg = home.to_path_buf();
    let pid = std::process::id();

    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let mut buf = [0u8; 256];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            let raw = String::from_utf8_lossy(&buf[..n]).trim().to_string();
            let upper = raw.to_ascii_uppercase();
            if upper == "STATUS" {
                let state = if is_paused(&home_bg) {
                    "paused"
                } else {
                    "active"
                };
                let next = next_sync_epoch.load(Ordering::Relaxed);
                let _ = stream.write_all(format!("OK {pid} {state} {next}\n").as_bytes());
            } else if upper == "PAUSE" {
                let _ = set_paused(&home_bg, true);
                sync_cancel.store(true, Ordering::Relaxed);
                let _ = stream.write_all(b"OK paused\n");
            } else if upper == "STOP" {
                stop_flag.store(true, Ordering::Relaxed);
                sync_cancel.store(true, Ordering::Relaxed);
                let _ = stream.write_all(b"OK stopping\n");
            } else if upper == "FORCE_SYNC" {
                if let Ok(mut w) = wake_target.lock() {
                    *w = Some(None);
                }
                sync_cancel.store(true, Ordering::Relaxed);
                let _ = stream.write_all(b"OK forcing\n");
            } else if let Some(rest) = raw
                .get(..11)
                .filter(|p| p.eq_ignore_ascii_case("FORCE_SYNC "))
                .and_then(|_| raw.get(11..))
            {
                let name = rest.trim();
                if let Ok(mut w) = wake_target.lock() {
                    *w = Some((!name.is_empty()).then_some(name.to_string()));
                }
                sync_cancel.store(true, Ordering::Relaxed);
                let _ = stream.write_all(b"OK forcing\n");
            } else if upper == "SYNC" {
                if let Ok(mut w) = wake_target.lock() {
                    *w = Some(None);
                }
                let _ = stream.write_all(b"OK waking\n");
            } else if let Some(rest) = raw
                .get(..5)
                .filter(|p| p.eq_ignore_ascii_case("SYNC "))
                .and_then(|_| raw.get(5..))
            {
                let name = rest.trim();
                if let Ok(mut w) = wake_target.lock() {
                    *w = Some((!name.is_empty()).then_some(name.to_string()));
                }
                let _ = stream.write_all(b"OK waking\n");
            } else {
                let _ = stream.write_all(b"ERR unknown\n");
            }
        }
    });
    Some((port_file, port_str))
}

fn sleep_for_interval(
    home: &Path,
    wait: Duration,
    stop_flag: &AtomicBool,
    wake_target: &Mutex<Option<Option<String>>>,
    next_sync_epoch: &AtomicU64,
) -> Option<Duration> {
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    next_sync_epoch.store(now_epoch + wait.as_secs(), Ordering::Relaxed);
    let sleep_until = Instant::now() + wait;
    while Instant::now() < sleep_until {
        if stop_flag.load(Ordering::Relaxed)
            || wake_target.lock().is_ok_and(|w| w.is_some())
        {
            return None;
        }
        if is_paused(home) {
            return Some(sleep_until.saturating_duration_since(Instant::now()));
        }
        let remaining = sleep_until.saturating_duration_since(Instant::now());
        thread::sleep(remaining.min(POLL_INTERVAL));
    }
    None
}

/// Runs the sync loop synchronously (used by detached `ypm daemon` children).
pub fn run(home: &Path, foreground: bool) -> Result<(), String> {
    if let Some(st) = status(home) {
        return Err(format!("Daemon is already running (pid {}).", st.pid));
    }

    let log_path = log_file_path(home);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let sync_cancel = Arc::new(AtomicBool::new(false));
    let wake_target: Arc<Mutex<Option<Option<String>>>> = Arc::new(Mutex::new(None));
    let next_sync_epoch = Arc::new(AtomicU64::new(0));
    let port_file = start_control_listener(
        home,
        Arc::clone(&stop_flag),
        Arc::clone(&sync_cancel),
        Arc::clone(&wake_target),
        Arc::clone(&next_sync_epoch),
    );

    log_daemon(
        &log_path,
        foreground,
        &format!("ypm daemon started (pid {}, home: {})", std::process::id(), home.display()),
    );
    let mut last_update_check: Option<Instant> = None;
    let mut was_paused = false;
    let mut resume_full_sync = false;
    let mut resuming_now = false;
    let mut paused_remaining: Option<Duration> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        if is_paused(home) {
            next_sync_epoch.store(0, Ordering::Relaxed);
            resume_full_sync = false;
            resuming_now = false;
            if !was_paused {
                log_daemon(&log_path, foreground, "Daemon paused; waiting...");
                was_paused = true;
            }
            if let Ok(mut w) = wake_target.lock() {
                *w = None;
            }
            thread::sleep(PAUSE_POLL_INTERVAL);
            continue;
        }
        if was_paused {
            log_daemon(&log_path, foreground, "Daemon resumed.");
            was_paused = false;
            if let Some(rem) = paused_remaining.take()
                && !rem.is_zero()
                && wake_target.lock().is_ok_and(|w| w.is_none())
            {
                paused_remaining =
                    sleep_for_interval(home, rem, &stop_flag, &wake_target, &next_sync_epoch);
                continue;
            }
        }
        let target_opt = wake_target.lock().ok().and_then(|mut w| w.take()).flatten();
        let is_full_sync = target_opt.is_none();
        sync_cancel.store(false, Ordering::Relaxed);
        next_sync_epoch.store(0, Ordering::Relaxed);

        let mut cfg = match config::load_or_create(home) {
            Ok(c) => c,
            Err(err) => {
                log_daemon(&log_path, foreground, &format!("Config error: {err}"));
                thread::sleep(PAUSE_POLL_INTERVAL);
                continue;
            }
        };
        let _ = sync::discover_folder_playlists(home, &mut cfg);
        if last_update_check.is_none_or(|t| t.elapsed() >= tools::YTDLP_UPDATE_INTERVAL) {
            match tools::update_ytdlp(home, &cfg) {
                Ok(msg) => log_daemon(&log_path, foreground, &msg),
                Err(err) => log_daemon(&log_path, foreground, &format!("yt-dlp update check failed: {err}")),
            }
            last_update_check = Some(Instant::now());
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        if cfg.playlists.is_empty() {
            resuming_now = false;
            log_daemon(&log_path, foreground, "No playlists configured; waiting...");
        } else {
            let now_epoch = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let now_str = cache::format_local_time(now_epoch);
            let start_msg = match &target_opt {
                Some(name) => format!("Manual pull started for '{name}' at {now_str}"),
                None if resuming_now => format!("Resuming scheduled pull at {now_str}"),
                None => format!("Scheduled pull started at {now_str}"),
            };
            resuming_now = false;
            log_daemon(&log_path, foreground, &start_msg);
            if foreground {
                let (tx, rx) = mpsc::channel::<SyncEvent>();
                let log_bg = log_path.clone();
                let writer = thread::spawn(move || {
                    for ev in rx {
                        let line = match ev {
                            SyncEvent::Log(l) => l,
                            SyncEvent::TrackDownloading { text, .. } => text,
                            SyncEvent::TrackFailed { text } => text,
                            SyncEvent::NetworkLost => {
                                "Internet connection lost - waiting to reconnect...".to_string()
                            }
                            SyncEvent::MetadataSynced | SyncEvent::TrackDownloaded { .. } => {
                                continue;
                            }
                        };
                        append_log(&log_bg, &line);
                    }
                });
                if let Err(err) = sync::sync_all_with_logs(
                    home,
                    &cfg,
                    target_opt.as_deref(),
                    Some(&tx),
                    Some(&sync_cancel),
                ) {
                    log_daemon(&log_path, foreground, &format!("Sync cycle error: {err}"));
                }
                drop(tx);
                let _ = writer.join();
            } else if let Err(err) = sync::sync_all_with_logs(
                home,
                &cfg,
                target_opt.as_deref(),
                None,
                Some(&sync_cancel),
            ) {
                log_daemon(&log_path, foreground, &format!("Sync cycle error: {err}"));
            }
        }

        let has_wake = wake_target.lock().is_ok_and(|w| w.is_some());
        if has_wake && is_full_sync {
            resume_full_sync = true;
        } else if is_full_sync && !has_wake {
            resume_full_sync = false;
        }
        if stop_flag.load(Ordering::Relaxed) || is_paused(home) {
            continue;
        }
        if has_wake {
            continue;
        }
        if resume_full_sync {
            resume_full_sync = false;
            resuming_now = true;
            continue;
        }

        let minutes = cfg
            .sync_interval_minutes
            .max(crate::config::MIN_SYNC_INTERVAL_MINUTES);
        paused_remaining = sleep_for_interval(
            home,
            Duration::from_secs(minutes * 60),
            &stop_flag,
            &wake_target,
            &next_sync_epoch,
        );
    }

    log_daemon(&log_path, foreground, "ypm daemon stopped.");
    if let Some((pf, my_port)) = port_file {
        // Only remove `daemon.port` if it still points to this daemon instance.
        if fs::read_to_string(&pf)
            .ok()
            .is_some_and(|raw| raw.trim() == my_port)
        {
            let _ = fs::remove_file(pf);
        }
    }
    Ok(())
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

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn loopback_control_reports_status_and_stop() {
        let home = std::env::temp_dir().join(format!("ypm_daemon_ctrl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let sync_cancel = Arc::new(AtomicBool::new(false));
        let wake_target: Arc<Mutex<Option<Option<String>>>> = Arc::new(Mutex::new(None));
        let next_sync_epoch = Arc::new(AtomicU64::new(1_766_804_752));
        let pf = start_control_listener(
            &home,
            Arc::clone(&stop_flag),
            Arc::clone(&sync_cancel),
            Arc::clone(&wake_target),
            Arc::clone(&next_sync_epoch),
        )
        .expect("bind listener");

        let raw_reply = send_control(&home, "STATUS");
        assert!(raw_reply.is_some(), "expected STATUS reply, got {raw_reply:?}");
        let st = status(&home).expect("parsed status");
        assert_eq!(st.pid, std::process::id());
        assert!(!st.paused);
        assert_eq!(st.next_sync_epoch, Some(1_766_804_752));

        assert!(trigger_sync(&home));
        assert_eq!(*wake_target.lock().unwrap(), Some(None));
        assert!(trigger_sync_target(&home, Some("Sample Mix")));
        assert_eq!(
            *wake_target.lock().unwrap(),
            Some(Some("Sample Mix".to_string()))
        );
        assert!(!sync_cancel.load(Ordering::Relaxed));

        assert!(force_sync_target(&home, Some("Priority Mix")));
        assert_eq!(
            *wake_target.lock().unwrap(),
            Some(Some("Priority Mix".to_string()))
        );
        assert!(sync_cancel.load(Ordering::Relaxed));
        sync_cancel.store(false, Ordering::Relaxed);

        let _ = send_control(&home, "STOP");
        assert!(stop_flag.load(Ordering::Relaxed));
        assert!(sync_cancel.load(Ordering::Relaxed));

        let _ = fs::remove_file(pf.0);
        let _ = fs::remove_dir_all(&home);
    }
}
