//! JSON cache persistence (`<home>/cache/manifest.json` and per-playlist metadata).

use crate::config::sanitize_name;
use crate::markdown::RemoteTrack;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_count: Option<usize>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub push_checked_at_epoch: u64,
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

    /// Returns non-archived video IDs in exact remote playlist order.
    pub fn active_remote_ids(&self) -> Vec<String> {
        self.tracks
            .iter()
            .filter(|t| !t.archived)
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
    if let Some(cnt) = cache.remote_count {
        push_field("remote_count", cnt.to_string());
    }
    if cache.push_checked_at_epoch != 0 {
        push_field("push_checked_at_epoch", cache.push_checked_at_epoch.to_string());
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
pub fn upsert_remote_tracks(cache: &mut TrackCache, remote: &[RemoteTrack]) {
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
        next.push(entry);
    }

    for (id, mut old) in by_id {
        if !seen.contains(&id) {
            old.archived = true;
            next.push(old);
        }
    }
    cache.tracks = next;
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

        let cache = TrackCache {
            playlist_id: "PL_TEST_01".to_string(),
            title: "Sample Mix".to_string(),
            tracks: vec![CachedTrack {
                id: "test_vid_001".to_string(),
                title: "Sample Track (Official Audio)".to_string(),
                uploader: "Sample Uploader".to_string(),
                channel_id: String::new(),
                duration: Some(180),
                archived: false,
                unavailable: false,
            }],
            ..Default::default()
        };
        save_track_cache(&home, "Sample: Mix", &cache).expect("save cache");
        let raw = fs::read_to_string(track_cache_path(&home, "Sample: Mix")).unwrap();
        assert_eq!(raw.matches("test_vid_001").count(), 1);
        assert!(!raw.contains("\"archived\":false"));
        assert!(!raw.contains("\"unavailable\":false"));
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
                    ..Default::default()
                },
                CachedTrack {
                    id: "test_vid_002".to_string(),
                    title: "Old Track".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let remote = vec![RemoteTrack {
            id: "test_vid_001".to_string(),
            title: "Updated Raw Title".to_string(),
            uploader: "Uploader A".to_string(),
        }];
        upsert_remote_tracks(&mut cache, &remote);

        let first = cache.find("test_vid_001").unwrap();
        assert_eq!(first.title, "Updated Raw Title");
        assert_eq!(first.duration, Some(215));
        assert!(!first.archived);
        assert!(cache.find("test_vid_002").unwrap().archived);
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
        upsert_remote_tracks(&mut cache, &remote);

        let entry = cache.find("test_vid_001").unwrap();
        assert_eq!(entry.title, "Saved Track Name");
        assert_eq!(entry.uploader, "Saved Artist");
        assert!(entry.unavailable);
        assert!(!entry.archived);
    }
}
