//! JSON cache persistence (`<home>/cache/manifest.json` and per-playlist metadata).

use crate::config::sanitize_name;
use crate::markdown::RemoteTrack;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Tracks which video IDs have downloaded files on disk and which failed.
#[derive(Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct Manifest {
    #[serde(default)]
    pub tracks: HashMap<String, String>,
    #[serde(default)]
    pub failed: HashMap<String, String>,
}

/// Internal per-playlist metadata store (never mixes raw AI context into user `.md` files).
#[derive(Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct TrackCache {
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub owner_url: String,
    #[serde(default)]
    pub avatar_file: String,
    #[serde(default)]
    pub cover_file: String,
    #[serde(default)]
    pub remote_count: Option<usize>,
    #[serde(default)]
    pub remote_ids: Vec<String>,
    #[serde(default)]
    pub push_remote_snapshot: Vec<CachedPushItem>,
    #[serde(default)]
    pub push_checked_at_epoch: u64,
    #[serde(default)]
    pub tracks: HashMap<String, CachedTrack>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
pub struct CachedPushItem {
    pub id: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
pub struct CachedTrack {
    pub id: String,
    #[serde(default)]
    pub raw_title: String,
    #[serde(default)]
    pub uploader: String,
    #[serde(default)]
    pub duration: Option<u64>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub unavailable: bool,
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
    write_pretty_json(&path, cache)
}

/// Inserts or refreshes raw title/uploader/archived state from remote tracks while preserving AI tags.
pub fn upsert_remote_tracks(cache: &mut TrackCache, remote: &[RemoteTrack]) {
    let active_ids: std::collections::HashSet<&str> =
        remote.iter().map(|t| t.id.as_str()).collect();

    for (id, item) in &mut cache.tracks {
        item.archived = !active_ids.contains(id.as_str());
    }

    for t in remote {
        let entry = cache
            .tracks
            .entry(t.id.clone())
            .or_insert_with(|| CachedTrack {
                id: t.id.clone(),
                ..Default::default()
            });
        if crate::sync::is_unavailable_title(&t.title) {
            entry.unavailable = true;
            if entry.raw_title.trim().is_empty() {
                entry.raw_title = t.title.clone();
            }
            if entry.uploader.trim().is_empty() && !t.uploader.is_empty() {
                entry.uploader = t.uploader.clone();
            }
            entry.archived = false;
        } else {
            entry.raw_title = t.title.clone();
            if !t.uploader.is_empty() {
                entry.uploader = t.uploader.clone();
            }
            entry.archived = false;
            entry.unavailable = false;
        }
    }
}

pub fn track_cache_path(home: &Path, playlist_name: &str) -> PathBuf {
    home.join("cache")
        .join(format!("{}.json", sanitize_name(playlist_name)))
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
    fn saves_and_loads_manifest_and_track_cache() {
        let home = temp_home("roundtrip");

        let mut manifest = Manifest::default();
        manifest
            .tracks
            .insert("test_vid_001".to_string(), "sample_001.opus".to_string());
        save_manifest(&home, &manifest).expect("save manifest");
        assert_eq!(load_manifest(&home), manifest);

        let mut cache = TrackCache {
            playlist_id: "PL_TEST_01".to_string(),
            title: "Sample Mix".to_string(),
            ..Default::default()
        };
        cache.tracks.insert(
            "test_vid_001".to_string(),
            CachedTrack {
                id: "test_vid_001".to_string(),
                raw_title: "Sample Track (Official Audio)".to_string(),
                uploader: "Sample Uploader".to_string(),
                duration: Some(180),
                archived: false,
                unavailable: false,
            },
        );
        save_track_cache(&home, "Sample: Mix", &cache).expect("save cache");
        assert_eq!(load_track_cache(&home, "Sample: Mix"), cache);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn upsert_preserves_duration_and_marks_archived() {
        let mut cache = TrackCache::default();
        cache.tracks.insert(
            "test_vid_001".to_string(),
            CachedTrack {
                id: "test_vid_001".to_string(),
                duration: Some(215),
                ..Default::default()
            },
        );
        cache.tracks.insert(
            "test_vid_002".to_string(),
            CachedTrack {
                id: "test_vid_002".to_string(),
                raw_title: "Old Track".to_string(),
                ..Default::default()
            },
        );

        let remote = vec![RemoteTrack {
            id: "test_vid_001".to_string(),
            title: "Updated Raw Title".to_string(),
            uploader: "Uploader A".to_string(),
        }];
        upsert_remote_tracks(&mut cache, &remote);

        let first = &cache.tracks["test_vid_001"];
        assert_eq!(first.raw_title, "Updated Raw Title");
        assert_eq!(first.duration, Some(215));
        assert!(!first.archived);
        assert!(cache.tracks["test_vid_002"].archived);
    }

    #[test]
    fn upsert_preserves_recorded_title_when_remote_becomes_private() {
        let mut cache = TrackCache::default();
        cache.tracks.insert(
            "test_vid_001".to_string(),
            CachedTrack {
                id: "test_vid_001".to_string(),
                raw_title: "Saved Track Name".to_string(),
                uploader: "Saved Artist".to_string(),
                ..Default::default()
            },
        );
        let remote = vec![RemoteTrack {
            id: "test_vid_001".to_string(),
            title: "[Private video]".to_string(),
            uploader: String::new(),
        }];
        upsert_remote_tracks(&mut cache, &remote);

        let entry = &cache.tracks["test_vid_001"];
        assert_eq!(entry.raw_title, "Saved Track Name");
        assert_eq!(entry.uploader, "Saved Artist");
        assert!(entry.unavailable);
        assert!(!entry.archived);
    }
}
