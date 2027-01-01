//! JSON cache persistence (`manifest.json`, `metadata/*.json`) and `logs/history.log`.

use crate::config::{ArchiveMode, sanitize_name};
use crate::markdown::RemoteTrack;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn is_false(b: &bool) -> bool {
    !*b
}

/// Tracks which video IDs have downloaded files on disk and which failed.
#[derive(Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct Manifest {
    #[serde(default)]
    pub tracks: HashMap<String, String>,
    #[serde(default)]
    pub failed: HashMap<String, String>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
pub struct PlaylistEditor {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub avatar_file: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_owner: bool,
}

/// Compact per-playlist metadata store (one entry per track in remote order; each video ID stored once).
#[derive(Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct TrackCache {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub playlist_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub avatar_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cover_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cover_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_count: Option<usize>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub push_checked_at_epoch: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub last_synced_at_epoch: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editors: Vec<PlaylistEditor>,
    #[serde(default)]
    pub tracks: Vec<CachedTrack>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
pub struct CachedTrack {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uploader: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unavailable: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_remote: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued_for_push: bool,
}

impl TrackCache {
    pub fn find(&self, id: &str) -> Option<&CachedTrack> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut CachedTrack> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    pub fn ensure_mut(&mut self, id: &str) -> &mut CachedTrack {
        if let Some(idx) = self.tracks.iter().position(|t| t.id == id) {
            return &mut self.tracks[idx];
        }
        self.tracks.push(CachedTrack {
            id: id.to_string(),
            ..Default::default()
        });
        self.tracks.last_mut().expect("just pushed track")
    }

    /// Returns non-archived video IDs seen on the remote playlist, in remote order.
    pub fn active_remote_ids(&self) -> Vec<String> {
        self.tracks
            .iter()
            .filter(|t| t.on_remote && !t.archived)
            .map(|t| t.id.clone())
            .collect()
    }
}

pub fn load_manifest(home: &Path) -> Manifest {
    let path = home.join("cache").join("manifest.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_manifest(home: &Path, manifest: &Manifest) -> Result<(), String> {
    let path = home.join("cache").join("manifest.json");
    write_pretty_json(&path, manifest)
}

pub fn load_track_cache(home: &Path, playlist_name: &str) -> TrackCache {
    let path = track_cache_path(home, playlist_name);
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_track_cache(home: &Path, playlist_name: &str, cache: &TrackCache) -> Result<(), String> {
    let path = track_cache_path(home, playlist_name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let json = format_track_cache_json(cache)
        .map_err(|e| format!("Failed encoding {}: {e}", path.display()))?;
    fs::write(&path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

/// Writes readable top-level keys with one compact JSON object per track line (compact & AI-friendly).
fn format_track_cache_json(cache: &TrackCache) -> Result<String, serde_json::Error> {
    let mut out = String::from("{\n");
    let mut push_field = |key: &str, val_json: String| {
        out.push_str("  \"");
        out.push_str(key);
        out.push_str("\": ");
        out.push_str(&val_json);
        out.push_str(",\n");
    };
    if !cache.playlist_id.is_empty() {
        push_field("playlist_id", serde_json::to_string(&cache.playlist_id)?);
    }
    if !cache.title.is_empty() {
        push_field("title", serde_json::to_string(&cache.title)?);
    }
    if !cache.owner_name.is_empty() {
        push_field("owner_name", serde_json::to_string(&cache.owner_name)?);
    }
    if !cache.owner_url.is_empty() {
        push_field("owner_url", serde_json::to_string(&cache.owner_url)?);
    }
    if !cache.avatar_file.is_empty() {
        push_field("avatar_file", serde_json::to_string(&cache.avatar_file)?);
    }
    if !cache.cover_file.is_empty() {
        push_field("cover_file", serde_json::to_string(&cache.cover_file)?);
    }
    if !cache.cover_url.is_empty() {
        push_field("cover_url", serde_json::to_string(&cache.cover_url)?);
    }
    if let Some(cnt) = cache.remote_count {
        push_field("remote_count", cnt.to_string());
    }
    if cache.push_checked_at_epoch != 0 {
        push_field("push_checked_at_epoch", cache.push_checked_at_epoch.to_string());
    }
    if cache.last_synced_at_epoch != 0 {
        push_field("last_synced_at_epoch", cache.last_synced_at_epoch.to_string());
    }
    if !cache.editors.is_empty() {
        push_field("editors", serde_json::to_string(&cache.editors)?);
    }
    out.push_str("  \"tracks\": [");
    if !cache.tracks.is_empty() {
        out.push('\n');
        for (i, t) in cache.tracks.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&serde_json::to_string(t)?);
            if i + 1 < cache.tracks.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    Ok(out)
}

/// Rebuilds `tracks` in exact remote playlist order while preserving cached durations/titles/uploaders.
/// Only `ArchiveMode::Safe` marks disappeared entries archived (`is_remote_only` also archives unseen queued entries).
pub fn upsert_remote_tracks(
    cache: &mut TrackCache,
    remote: &[RemoteTrack],
    archive_mode: ArchiveMode,
    is_remote_only: bool,
) {
    let mut by_id: HashMap<String, CachedTrack> = HashMap::new();
    for item in cache.tracks.drain(..) {
        by_id.entry(item.id.clone()).or_insert(item);
    }

    let mut next: Vec<CachedTrack> = Vec::with_capacity(remote.len());
    let mut seen: HashSet<String> = HashSet::new();
    for t in remote {
        seen.insert(t.id.clone());
        let mut entry = by_id.get(&t.id).cloned().unwrap_or_else(|| CachedTrack {
            id: t.id.clone(),
            ..Default::default()
        });
        if crate::sync::is_unavailable_title(&t.title) {
            entry.unavailable = true;
            if entry.title.trim().is_empty() {
                entry.title = t.title.clone();
            }
            if entry.uploader.trim().is_empty() && !t.uploader.is_empty() {
                entry.uploader = t.uploader.clone();
            }
        } else {
            entry.title = t.title.clone();
            if !t.uploader.is_empty() {
                entry.uploader = t.uploader.clone();
            }
            entry.unavailable = false;
        }
        entry.archived = false;
        entry.on_remote = true;
        entry.queued_for_push = false;
        next.push(entry);
    }

    for (id, mut old) in by_id {
        if !seen.contains(&id) {
            if archive_mode == ArchiveMode::Safe && (old.on_remote || is_remote_only) {
                old.archived = true;
            }
            if is_remote_only {
                old.queued_for_push = false;
            }
            next.push(old);
        }
    }
    cache.tracks = next;
}

pub fn track_cache_path(home: &Path, playlist_name: &str) -> PathBuf {
    home.join("cache")
        .join("metadata")
        .join(format!("{}.json", sanitize_name(playlist_name)))
}

pub fn logs_dir(home: &Path) -> PathBuf {
    home.join("cache").join("logs")
}

pub fn history_log_path(home: &Path) -> PathBuf {
    logs_dir(home).join("history.log")
}

/// Appends a UTC-timestamped operation summary to `<home>/cache/logs/history.log`.
pub fn append_history(home: &Path, line: impl AsRef<str>) {
    let text = line.as_ref().trim();
    if text.is_empty() {
        return;
    }
    let path = history_log_path(home);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stamp = format_utc_timestamp(epoch);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{stamp}  {text}");
    }
}

/// Returns the current Unix timestamp in seconds.
pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Formats a past Unix epoch as a compact relative age (e.g. `12s ago`, `5m ago`, `2h ago`, `3d ago`, `2w ago`, `4mo ago`).
pub fn format_relative_age(epoch: u64, now_epoch: u64) -> String {
    if epoch == 0 {
        return "Never".to_string();
    }
    let delta = now_epoch.saturating_sub(epoch);
    if delta < 60 {
        format!("{delta}s ago")
    } else if delta < 3_600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else if delta < 604_800 {
        format!("{}d ago", delta / 86_400)
    } else if delta < 2_592_000 {
        format!("{}w ago", delta / 604_800)
    } else {
        format!("{}mo ago", delta / 2_592_000)
    }
}

/// Formats a future Unix epoch using the OS 12h/24h clock format (UTC 24h fallback off Windows).
pub fn format_local_time(target_epoch: u64) -> String {
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let delta = target_epoch.saturating_sub(now_epoch);
    let now_tod = local_seconds_of_day(now_epoch);
    format_tod_clock((now_tod + delta) % 86_400, uses_24h_clock())
}

#[cfg(target_os = "windows")]
fn uses_24h_clock() -> bool {
    const LOCALE_SSHORTTIME: u32 = 0x0000_0079;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocaleInfoEx(
            locale_name: *const u16,
            lctype: u32,
            data: *mut u16,
            cch_data: i32,
        ) -> i32;
    }
    let mut buf = [0u16; 80];
    // Safe: null `locale_name` selects `LOCALE_NAME_USER_DEFAULT`; `buf` holds `buf.len()` UTF-16 units.
    let len = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_SSHORTTIME,
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    if len <= 1 {
        return true;
    }
    let pattern = String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]);
    pattern_uses_24h(&pattern)
}

#[cfg(not(target_os = "windows"))]
fn uses_24h_clock() -> bool {
    true
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn pattern_uses_24h(pattern: &str) -> bool {
    let mut in_quote = false;
    for ch in pattern.chars() {
        if ch == '\'' {
            in_quote = !in_quote;
            continue;
        }
        if !in_quote && ch == 'H' {
            return true;
        }
        if !in_quote && ch == 'h' {
            return false;
        }
    }
    true
}

fn format_tod_clock(tod_secs: u64, use_24h: bool) -> String {
    let h24 = (tod_secs / 3_600) % 24;
    let min = (tod_secs % 3_600) / 60;
    if use_24h {
        format!("{h24:02}:{min:02}")
    } else {
        let suffix = if h24 < 12 { "AM" } else { "PM" };
        let h12 = match h24 % 12 {
            0 => 12,
            n => n,
        };
        format!("{h12}:{min:02} {suffix}")
    }
}

#[cfg(target_os = "windows")]
fn local_seconds_of_day(_now_epoch: u64) -> u64 {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(lp: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    // Safe: `st` is valid writable stack storage outliving the call.
    unsafe { GetLocalTime(&mut st) };
    (st.hour as u64) * 3_600 + (st.minute as u64) * 60 + (st.second as u64)
}

#[cfg(not(target_os = "windows"))]
fn local_seconds_of_day(now_epoch: u64) -> u64 {
    now_epoch % 86_400
}

/// Formats Unix epoch seconds as `YYYY-MM-DD HH:MM:SSZ` using Howard Hinnant's civil date math.
pub fn format_utc_timestamp(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let rem = epoch_secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}Z")
}

pub const COMMAND_HISTORY_CAP: usize = 500;

pub fn command_history_path(home: &Path) -> PathBuf {
    home.join("cache").join("console_history.txt")
}

/// Loads saved console command history (oldest first, capped at `COMMAND_HISTORY_CAP`).
pub fn load_command_history(home: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(command_history_path(home)) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if lines.len() > COMMAND_HISTORY_CAP {
        let excess = lines.len() - COMMAND_HISTORY_CAP;
        lines.drain(0..excess);
    }
    lines
}

/// Appends a command to `history` and persists it to `cache/console_history.txt`.
pub fn push_command_history(home: &Path, history: &mut Vec<String>, cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || history.last().map(String::as_str) == Some(trimmed) {
        return;
    }
    history.push(trimmed.to_string());
    let path = command_history_path(home);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if history.len() > COMMAND_HISTORY_CAP {
        let excess = history.len() - COMMAND_HISTORY_CAP;
        history.drain(0..excess);
        let mut body: String = history.join("\n");
        body.push('\n');
        let _ = fs::write(&path, body);
    } else if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{trimmed}");
    }
}

fn write_pretty_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| format!("Failed encoding {}: {e}", path.display()))?;
    fs::write(path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("ypm_cache_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn persists_and_caps_command_history() {
        let home = temp_home("cmd_history");
        let mut hist = load_command_history(&home);
        assert!(hist.is_empty());

        push_command_history(&home, &mut hist, "  list  ");
        push_command_history(&home, &mut hist, "list");
        push_command_history(&home, &mut hist, "   ");
        push_command_history(&home, &mut hist, "status");
        assert_eq!(hist, vec!["list", "status"]);
        assert_eq!(load_command_history(&home), vec!["list", "status"]);

        for i in 0..(COMMAND_HISTORY_CAP + 10) {
            push_command_history(&home, &mut hist, &format!("cmd-{i}"));
        }
        let reloaded = load_command_history(&home);
        assert_eq!(reloaded.len(), COMMAND_HISTORY_CAP);
        assert_eq!(reloaded.last().map(String::as_str), Some("cmd-509"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn saves_and_loads_manifest_and_track_cache() {
        let home = temp_home("roundtrip");

        let mut manifest = Manifest::default();
        manifest
            .tracks
            .insert("test_vid_001".to_string(), "sample_001.opus".to_string());
        save_manifest(&home, &manifest).expect("save manifest");
        assert_eq!(load_manifest(&home), manifest);

        let cache = TrackCache {
            playlist_id: "PL_TEST_01".to_string(),
            title: "Sample Mix".to_string(),
            cover_file: "covers/Sample Mix.jpg".to_string(),
            cover_url: "https://example.com/thumb.jpg".to_string(),
            tracks: vec![CachedTrack {
                id: "test_vid_001".to_string(),
                title: "Sample Track (Official Audio)".to_string(),
                uploader: "Sample Uploader".to_string(),
                channel_id: String::new(),
                duration: Some(180),
                archived: false,
                unavailable: false,
                on_remote: true,
                queued_for_push: false,
            }],
            ..Default::default()
        };
        save_track_cache(&home, "Sample: Mix", &cache).expect("save cache");
        let raw = fs::read_to_string(track_cache_path(&home, "Sample: Mix")).unwrap();
        assert_eq!(raw.matches("test_vid_001").count(), 1);
        assert!(!raw.contains("\"archived\":false"));
        assert!(!raw.contains("\"unavailable\":false"));
        assert!(!raw.contains("\"queued_for_push\":false"));
        assert_eq!(load_track_cache(&home, "Sample: Mix"), cache);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn upsert_preserves_duration_and_marks_archived() {
        let mut cache = TrackCache {
            tracks: vec![
                CachedTrack {
                    id: "test_vid_001".to_string(),
                    duration: Some(215),
                    on_remote: true,
                    queued_for_push: true,
                    ..Default::default()
                },
                CachedTrack {
                    id: "test_vid_002".to_string(),
                    title: "Old Track".to_string(),
                    on_remote: true,
                    queued_for_push: true,
                    ..Default::default()
                },
                CachedTrack {
                    id: "test_vid_local".to_string(),
                    title: "Local Addition".to_string(),
                    on_remote: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            cache.active_remote_ids(),
            vec!["test_vid_001", "test_vid_002"]
        );

        let remote = vec![RemoteTrack {
            id: "test_vid_001".to_string(),
            title: "Updated Raw Title".to_string(),
            uploader: "Uploader A".to_string(),
        }];
        upsert_remote_tracks(&mut cache, &remote, ArchiveMode::Safe, false);

        let first = cache.find("test_vid_001").unwrap();
        assert_eq!(first.title, "Updated Raw Title");
        assert_eq!(first.duration, Some(215));
        assert!(!first.archived);
        assert!(first.on_remote);
        assert!(!first.queued_for_push);
        assert!(cache.find("test_vid_002").unwrap().archived);
        // Queued flag survives non-read-only pulls while track is still missing remotely.
        assert!(cache.find("test_vid_002").unwrap().queued_for_push);
        // Local-only additions stay unarchived so Push Review can see them in Both/Local mode.
        assert!(!cache.find("test_vid_local").unwrap().archived);
        assert!(!cache.find("test_vid_local").unwrap().on_remote);

        // In read-only + Safe mode, pulling archives any track absent from remote and clears queued state.
        upsert_remote_tracks(&mut cache, &remote, ArchiveMode::Safe, true);
        assert!(cache.find("test_vid_local").unwrap().archived);
        assert!(!cache.find("test_vid_002").unwrap().queued_for_push);

        // In Enabled mode, newly disappeared tracks are not marked archived.
        let mut cache_en = TrackCache {
            tracks: vec![CachedTrack {
                id: "test_vid_gone".to_string(),
                on_remote: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        upsert_remote_tracks(&mut cache_en, &remote, ArchiveMode::Enabled, true);
        assert!(!cache_en.find("test_vid_gone").unwrap().archived);
    }

    #[test]
    fn upsert_preserves_recorded_title_when_remote_becomes_private() {
        let mut cache = TrackCache {
            tracks: vec![CachedTrack {
                id: "test_vid_001".to_string(),
                title: "Saved Track Name".to_string(),
                uploader: "Saved Artist".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let remote = vec![RemoteTrack {
            id: "test_vid_001".to_string(),
            title: "[Private video]".to_string(),
            uploader: String::new(),
        }];
        upsert_remote_tracks(&mut cache, &remote, ArchiveMode::Safe, false);

        let entry = cache.find("test_vid_001").unwrap();
        assert_eq!(entry.title, "Saved Track Name");
        assert_eq!(entry.uploader, "Saved Artist");
        assert!(entry.unavailable);
        assert!(!entry.archived);
    }

    #[test]
    fn stores_track_cache_in_metadata_dir_and_appends_history() {
        let home = temp_home("history");
        assert_eq!(
            track_cache_path(&home, "Sample Mix"),
            home.join("cache").join("metadata").join("Sample Mix.json")
        );
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(format_utc_timestamp(1_766_804_752), "2025-12-27 03:05:52Z");
        assert_eq!(format_tod_clock(0, true), "00:00");
        assert_eq!(format_tod_clock(0, false), "12:00 AM");
        assert_eq!(format_tod_clock(12 * 3_600 + 30 * 60, false), "12:30 PM");
        assert_eq!(format_tod_clock(17 * 3_600 + 4 * 60, true), "17:04");
        assert_eq!(format_tod_clock(17 * 3_600 + 4 * 60, false), "5:04 PM");
        assert!(pattern_uses_24h("HH:mm"));
        assert!(!pattern_uses_24h("h:mm tt"));
        assert!(!pattern_uses_24h("'H' h:mm"));

        append_history(&home, "First operation");
        append_history(&home, "Second operation");
        let raw = fs::read_to_string(history_log_path(&home)).expect("read history");
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("  First operation"));
        assert!(lines[1].ends_with("  Second operation"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn formats_relative_age_buckets() {
        let base = 10_000_000u64;
        assert_eq!(format_relative_age(0, base), "Never");
        assert_eq!(format_relative_age(base - 42, base), "42s ago");
        assert_eq!(format_relative_age(base - 125, base), "2m ago");
        assert_eq!(format_relative_age(base - 7_200, base), "2h ago");
        assert_eq!(format_relative_age(base - 3 * 86_400, base), "3d ago");
        assert_eq!(format_relative_age(base - 14 * 86_400, base), "2w ago");
        assert_eq!(format_relative_age(base - 65 * 86_400, base), "2mo ago");
    }
}
