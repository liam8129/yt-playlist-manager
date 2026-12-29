//! Playlist connect and sync workflows powered by external `yt-dlp`.
//! Pulls playlist items, updates `.md`, downloads missing `.opus` tracks, and writes `.m3u8`s.

use crate::cache::{self, Manifest, TrackCache};
use crate::config::{self, Config, PlaylistConfig, sanitize_name};
use crate::markdown::{self, PlaylistDoc, RemoteTrack};
use crate::tools;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

struct RemotePlaylist {
    id: String,
    title: String,
    owner_name: String,
    owner_url: String,
    avatar_url: String,
    cover_url: String,
    remote_count: Option<usize>,
    tracks: Vec<RemoteTrack>,
    durations: HashMap<String, Option<u64>>,
    channel_ids: HashMap<String, String>,
}

/// Progress event streamed from `sync` to callers like the GUI console.
#[derive(Debug, Clone)]
pub enum SyncEvent {
    Log(String),
    MetadataSynced,
    TrackDownloading { video_id: String, text: String },
    TrackDownloaded { video_id: String },
    TrackFailed { text: String },
    NetworkLost,
}

fn emit(tx: Option<&Sender<SyncEvent>>, msg: impl Into<String>) {
    let line = msg.into();
    println!("{line}");
    if let Some(sender) = tx {
        let _ = sender.send(SyncEvent::Log(line));
    }
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// Fast non-HTTP connectivity check (1.5s TCP connect probe to public DNS over TLS ports).
pub fn has_internet() -> bool {
    let endpoints: [SocketAddr; 2] = [
        ([1, 1, 1, 1], 443).into(),
        ([8, 8, 8, 8], 443).into(),
    ];
    let timeout = Duration::from_millis(1500);
    endpoints
        .iter()
        .any(|addr| TcpStream::connect_timeout(addr, timeout).is_ok())
}

pub fn is_unavailable_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("private video")
        || lower.contains("this video is private")
        || lower.contains("video unavailable")
        || lower.contains("this video is unavailable")
        || lower.contains("this video is not available")
        || lower.contains("this video has been removed")
        || lower.contains("this video has been deleted")
        || lower.contains("no longer available")
        || lower.contains("not available in your country")
        || lower.contains("uploader has not made this video available")
        || lower.contains("members-only")
        || lower.contains("copyright claim")
        || lower.contains("copyright grounds")
        || lower.contains("video has been blocked")
        || lower.contains("account associated with this video has been terminated")
        || lower.contains("sign in if you've been granted access")
}

/// Validates an existing `.md` playlist file and returns `(playlist_name, canonical_url, config_md_file)`.
pub fn validate_existing_md_file(
    home: &Path,
    cfg: &Config,
    path: &Path,
) -> Result<(String, String, String), String> {
    if !path.is_file() {
        return Err(format!("Markdown file not found: {}", path.display()));
    }
    let is_md = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !is_md {
        return Err("Selected file must be a .md Markdown file.".to_string());
    }

    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Playlist")
        .trim();
    let doc = markdown::parse(&raw, stem, "");
    let raw_url = doc.url.trim();
    let has_http = raw_url.starts_with("http://") || raw_url.starts_with("https://");
    let has_playlist_id = markdown::extract_playlist_id(raw_url).is_some();
    if !has_http || (!has_playlist_id && doc.all_tracks().is_empty()) {
        return Err(format!(
            "Invalid playlist .md file: missing playlist URL in '# [Title](url)' header ({}).",
            path.display()
        ));
    }

    let url = normalize_playlist_url(raw_url);
    let name = if doc.title.trim().is_empty() {
        stem.to_string()
    } else {
        doc.title.trim().to_string()
    };

    let playlists_root = config::resolve_path(home, &cfg.playlists_dir);
    let abs_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let abs_root = fs::canonicalize(&playlists_root).unwrap_or(playlists_root);
    let md_file_setting = if abs_path.parent() == Some(abs_root.as_path()) {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| path.display().to_string())
    } else {
        path.display().to_string()
    };

    Ok((name, url, md_file_setting))
}

pub fn looks_like_local_md_input(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return false;
    }
    Path::new(trimmed).exists()
        || lower.ends_with(".md")
        || trimmed.contains('\\')
        || trimmed.contains('/')
        || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
}

/// Strips Windows `\\?\` verbatim prefix from canonicalized paths for cleaner display/config storage.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

/// Validates an existing `.md` file and registers (or updates) it in `config.toml` at its current path.
pub fn register_existing_md(
    home: &Path,
    cfg: &mut Config,
    md_path: &Path,
) -> Result<(PlaylistConfig, String), String> {
    let (name, url, _) = validate_existing_md_file(home, cfg, md_path)?;

    let playlists_root = config::resolve_path(home, &cfg.playlists_dir);
    let abs_src = strip_verbatim_prefix(&fs::canonicalize(md_path).unwrap_or_else(|_| md_path.to_path_buf()));
    let abs_root = strip_verbatim_prefix(&fs::canonicalize(&playlists_root).unwrap_or_else(|_| playlists_root.clone()));

    let md_file_setting = if abs_src.parent() == Some(abs_root.as_path()) {
        md_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}.md", sanitize_name(&name)))
    } else {
        // Keep external `.md` files in place instead of copying them into `.ypm/playlists/`.
        abs_src.to_string_lossy().to_string()
    };

    if let Some(idx) = cfg.playlists.iter().position(|p| p.url == url) {
        cfg.playlists[idx].md_file = md_file_setting;
        config::save(home, cfg)?;
        let msg = format!(
            "Linked '{}' to {}",
            cfg.playlists[idx].name,
            abs_src.display()
        );
        cache::append_history(home, &msg);
        Ok((cfg.playlists[idx].clone(), msg))
    } else {
        let entry = PlaylistConfig {
            name,
            url,
            md_file: md_file_setting,
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Remote,
            number_files: false,
        };
        cfg.playlists.push(entry.clone());
        config::save(home, cfg)?;
        let msg = format!("Added '{}' from {}", entry.name, abs_src.display());
        cache::append_history(home, &msg);
        Ok((entry, msg))
    }
}

/// Registers valid playlist `.md` files already inside `playlists_dir` missing from `config.toml`.
pub fn discover_folder_playlists(home: &Path, cfg: &mut Config) -> Vec<String> {
    let dir = config::resolve_path(home, &cfg.playlists_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };

    let mut md_paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        })
        .collect();
    md_paths.sort();

    let mut known_urls: HashSet<String> = cfg
        .playlists
        .iter()
        .map(|p| normalize_playlist_url(&p.url))
        .collect();
    let mut known_paths: HashSet<PathBuf> = cfg
        .playlists
        .iter()
        .map(|p| {
            let resolved = config::resolve_playlist_md_path(home, cfg, p);
            fs::canonicalize(&resolved).unwrap_or(resolved)
        })
        .collect();

    let mut discovered = Vec::new();
    for path in md_paths {
        let abs = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if known_paths.contains(&abs) {
            continue;
        }
        let Ok((name, url, md_file)) = validate_existing_md_file(home, cfg, &path) else {
            continue;
        };
        if known_urls.contains(&url) {
            continue;
        }
        cfg.playlists.push(PlaylistConfig {
            name: name.clone(),
            url: url.clone(),
            md_file,
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Remote,
            number_files: false,
        });
        known_urls.insert(url);
        known_paths.insert(abs);
        discovered.push(name);
    }

    if !discovered.is_empty() {
        let _ = config::save(home, cfg);
    }
    discovered
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateKind {
    Downloads,
    Playlists,
    PlaylistDownloads(usize),
}

/// Lists `(src, dst)` managed items that follow the global folder (skipping custom/external paths).
pub fn list_migratable_items(
    home: &Path,
    cfg: &Config,
    kind: MigrateKind,
    new_dir: &Path,
) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let MigrateKind::PlaylistDownloads(pl_idx) = kind {
        let Some(pl) = cfg.playlists.get(pl_idx) else {
            return out;
        };
        let src = config::resolve_playlist_downloads_dir(home, cfg, pl);
        let shared = cfg.playlists.iter().enumerate().any(|(i, other)| {
            i != pl_idx && config::resolve_playlist_downloads_dir(home, cfg, other) == src
        });
        let dst = if new_dir.as_os_str().is_empty() {
            config::resolve_path(home, &cfg.downloads_dir).join(sanitize_name(&pl.name))
        } else {
            config::resolve_path(home, new_dir)
        };
        let src_abs = fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
        let dst_abs = fs::canonicalize(&dst).unwrap_or_else(|_| dst.clone());
        if !shared && src_abs != dst_abs && src.is_dir() {
            out.push((src, dst));
        }
        return out;
    }

    let (old_root, new_root) = match kind {
        MigrateKind::Downloads => (
            config::resolve_path(home, &cfg.downloads_dir),
            config::resolve_path(home, new_dir),
        ),
        MigrateKind::Playlists => (
            config::resolve_path(home, &cfg.playlists_dir),
            config::resolve_path(home, new_dir),
        ),
        MigrateKind::PlaylistDownloads(_) => unreachable!("handled above"),
    };
    let old_abs = fs::canonicalize(&old_root).unwrap_or_else(|_| old_root.clone());
    let new_abs = fs::canonicalize(&new_root).unwrap_or_else(|_| new_root.clone());
    if old_abs == new_abs {
        return out;
    }
    for pl in &cfg.playlists {
        match kind {
            MigrateKind::Downloads => {
                if !pl.downloads_dir.trim().is_empty() {
                    continue;
                }
                let folder = sanitize_name(&pl.name);
                let src = old_root.join(&folder);
                if src.is_dir() && seen.insert(src.clone()) {
                    out.push((src, new_root.join(folder)));
                }
            }
            MigrateKind::Playlists => {
                let src = config::resolve_playlist_md_path(home, cfg, pl);
                let src_abs = fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
                if src_abs.parent() != Some(old_abs.as_path()) || !src.is_file() {
                    continue;
                }
                let Some(fname) = src.file_name() else {
                    continue;
                };
                let dst = new_root.join(fname);
                if seen.insert(src.clone()) {
                    out.push((src, dst));
                }
            }
            MigrateKind::PlaylistDownloads(_) => unreachable!("handled above"),
        }
    }
    out
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed creating {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("Failed reading {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed reading entry in {}: {e}", src.display()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| {
                format!("Failed copying {} -> {}: {e}", from.display(), to.display())
            })?;
        }
    }
    Ok(())
}

fn move_path_safely(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        return Err(format!("destination already exists: {}", dst.display()));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    // Cross-drive fallback: copy first, then remove the source only after copying succeeds.
    if src.is_dir() {
        copy_dir_recursive(src, dst)?;
        fs::remove_dir_all(src).map_err(|e| format!("Failed removing {}: {e}", src.display()))?;
    } else {
        fs::copy(src, dst)
            .map_err(|e| format!("Failed copying {} -> {}: {e}", src.display(), dst.display()))?;
        fs::remove_file(src).map_err(|e| format!("Failed removing {}: {e}", src.display()))?;
    }
    Ok(())
}

/// Returns an error message if any migration destination already exists.
pub fn migration_conflict_error(items: &[(PathBuf, PathBuf)]) -> Option<String> {
    let conflicts: Vec<String> = items
        .iter()
        .filter(|(_, dst)| dst.exists())
        .map(|(_, dst)| dst.display().to_string())
        .collect();
    if conflicts.is_empty() {
        None
    } else {
        Some(format!(
            "destination already exists: {} (operation cancelled, nothing moved)",
            conflicts.join(", ")
        ))
    }
}

/// Updates global `downloads_dir`/`playlists_dir`, or a single playlist's `downloads_dir`, optionally moving managed files.
pub fn migrate_global_dir(
    home: &Path,
    cfg: &mut Config,
    kind: MigrateKind,
    new_dir: PathBuf,
    move_files: bool,
) -> Result<String, String> {
    let target_abs = match kind {
        MigrateKind::PlaylistDownloads(pl_idx) => {
            let Some(pl) = cfg.playlists.get(pl_idx) else {
                return Err("Playlist no longer exists.".to_string());
            };
            if new_dir.as_os_str().is_empty() {
                config::resolve_path(home, &cfg.downloads_dir).join(sanitize_name(&pl.name))
            } else {
                config::resolve_path(home, &new_dir)
            }
        }
        _ => config::resolve_path(home, &new_dir),
    };
    if target_abs.exists() && !target_abs.is_dir() {
        return Err(format!(
            "destination is not a folder: {}",
            target_abs.display()
        ));
    }

    let old_abs = match kind {
        MigrateKind::Downloads => config::resolve_path(home, &cfg.downloads_dir),
        MigrateKind::Playlists => config::resolve_path(home, &cfg.playlists_dir),
        MigrateKind::PlaylistDownloads(pl_idx) => {
            let Some(pl) = cfg.playlists.get(pl_idx) else {
                return Err("Playlist no longer exists.".to_string());
            };
            config::resolve_playlist_downloads_dir(home, cfg, pl)
        }
    };
    let old_canon = fs::canonicalize(&old_abs).unwrap_or_else(|_| old_abs.clone());
    let new_canon = fs::canonicalize(&target_abs).unwrap_or_else(|_| target_abs.clone());
    if old_canon == new_canon {
        let already = match kind {
            MigrateKind::Downloads => {
                format!("Global downloads folder is already {}", target_abs.display())
            }
            MigrateKind::Playlists => {
                format!("Global playlists .md folder is already {}", target_abs.display())
            }
            MigrateKind::PlaylistDownloads(pl_idx) => {
                let pl_name = cfg
                    .playlists
                    .get(pl_idx)
                    .map(|p| p.name.as_str())
                    .unwrap_or("playlist");
                if new_dir.as_os_str().is_empty() {
                    format!(
                        "Downloads folder for '{pl_name}' is already using the default ({}).",
                        target_abs.display()
                    )
                } else {
                    format!(
                        "Downloads folder for '{pl_name}' is already {}",
                        target_abs.display()
                    )
                }
            }
        };
        return Ok(already);
    }

    let items = if move_files {
        list_migratable_items(home, cfg, kind, &new_dir)
    } else {
        Vec::new()
    };

    // Abort before moving anything or updating config if any destination already exists.
    if let Some(err) = migration_conflict_error(&items) {
        return Err(err);
    }

    let mut moved = 0usize;
    let mut skipped = Vec::new();
    if let MigrateKind::PlaylistDownloads(_) = kind {
        for (src, dst) in items {
            let src_abs = fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
            let dst_abs = fs::canonicalize(&dst).unwrap_or_else(|_| dst.clone());
            if dst_abs.starts_with(&src_abs) && dst_abs != src_abs {
                return Err("cannot move a downloads folder into itself".to_string());
            }
            match move_path_safely(&src, &dst) {
                Ok(()) => moved += 1,
                Err(err) => skipped.push(format!("{} ({err})", src.display())),
            }
        }
        fs::create_dir_all(&target_abs)
            .map_err(|e| format!("Failed creating {}: {e}", target_abs.display()))?;
    } else {
        fs::create_dir_all(&target_abs)
            .map_err(|e| format!("Failed creating {}: {e}", target_abs.display()))?;
        for (src, dst) in items {
            match move_path_safely(&src, &dst) {
                Ok(()) => moved += 1,
                Err(err) => skipped.push(format!("{} ({err})", src.display())),
            }
        }
    }

    let subject = match kind {
        MigrateKind::Downloads => {
            cfg.downloads_dir = new_dir;
            "Updated global downloads folder".to_string()
        }
        MigrateKind::Playlists => {
            cfg.playlists_dir = new_dir;
            "Updated global playlists .md folder".to_string()
        }
        MigrateKind::PlaylistDownloads(pl_idx) => {
            let Some(pl) = cfg.playlists.get_mut(pl_idx) else {
                return Err("Playlist no longer exists.".to_string());
            };
            let is_reset = new_dir.as_os_str().is_empty();
            pl.downloads_dir = if is_reset {
                String::new()
            } else {
                new_dir.to_string_lossy().to_string()
            };
            let verb = if is_reset { "Reset" } else { "Updated" };
            format!("{verb} downloads folder for '{}'", pl.name)
        }
    };
    config::save(home, cfg)?;

    let msg = if !move_files {
        format!(
            "{subject} to {} (kept existing files in place).",
            target_abs.display()
        )
    } else if skipped.is_empty() {
        format!(
            "{subject} to {} (moved {moved} item(s)).",
            target_abs.display()
        )
    } else {
        format!(
            "{subject} to {} (moved {moved}, skipped {}: {}).",
            target_abs.display(),
            skipped.len(),
            skipped.join("; ")
        )
    };
    cache::append_history(home, &msg);
    Ok(msg)
}

/// Returns true when `md_path` lives outside the configured global `playlists_dir`.
pub fn is_external_md(home: &Path, cfg: &Config, md_path: &Path) -> bool {
    let playlists_root = config::resolve_path(home, &cfg.playlists_dir);
    let abs_md = strip_verbatim_prefix(&fs::canonicalize(md_path).unwrap_or_else(|_| md_path.to_path_buf()));
    let abs_root = strip_verbatim_prefix(&fs::canonicalize(&playlists_root).unwrap_or_else(|_| playlists_root));
    abs_md.parent() != Some(abs_root.as_path())
}

/// Removes a playlist from `config.toml` and deletes its downloads, cached metadata, artwork, unshared thumbnails, and optional `.md` file.
pub fn delete_playlist_data(
    home: &Path,
    cfg: &mut Config,
    playlist_idx: usize,
    delete_md: bool,
) -> Result<String, String> {
    if playlist_idx >= cfg.playlists.len() {
        return Err("Playlist no longer exists.".to_string());
    }
    let pl = cfg.playlists.remove(playlist_idx);
    let md_path = config::resolve_playlist_md_path(home, cfg, &pl);
    let tc = cache::load_track_cache(home, &pl.name);

    // Collect track IDs and cached image paths still referenced by remaining playlists.
    let mut still_used_ids = HashSet::new();
    let mut still_used_avatars = HashSet::new();
    let mut still_used_covers = HashSet::new();
    for other in &cfg.playlists {
        let other_tc = cache::load_track_cache(home, &other.name);
        if !other_tc.avatar_file.trim().is_empty() {
            still_used_avatars.insert(other_tc.avatar_file.clone());
        }
        if !other_tc.cover_file.trim().is_empty() {
            still_used_covers.insert(other_tc.cover_file.clone());
        }
        for t in &other_tc.tracks {
            still_used_ids.insert(t.id.clone());
        }
        let other_md = config::resolve_playlist_md_path(home, cfg, other);
        if let Ok(raw) = fs::read_to_string(&other_md) {
            let doc = markdown::parse(&raw, &other.name, &other.url);
            for t in doc.all_tracks() {
                still_used_ids.insert(t.id.clone());
            }
        }
    }

    let mut doomed_ids: HashSet<String> = tc.tracks.iter().map(|t| t.id.clone()).collect();
    if let Ok(raw) = fs::read_to_string(&md_path) {
        let doc = markdown::parse(&raw, &pl.name, &pl.url);
        for t in doc.all_tracks() {
            doomed_ids.insert(t.id.clone());
        }
    }

    let pl_dl_dir = config::resolve_playlist_downloads_dir(home, cfg, &pl);
    let pl_dl_prefix = format!("{}/", sanitize_name(&pl.name));
    let dir_shared = cfg
        .playlists
        .iter()
        .any(|other| config::resolve_playlist_downloads_dir(home, cfg, other) == pl_dl_dir);
    if !dir_shared && pl_dl_dir.is_dir() {
        let _ = fs::remove_dir_all(&pl_dl_dir);
    }

    let cache_dir = home.join("cache");
    let _ = fs::remove_file(cache::track_cache_path(home, &pl.name));
    if !tc.cover_file.trim().is_empty() && !still_used_covers.contains(&tc.cover_file) {
        let _ = fs::remove_file(cache_dir.join(&tc.cover_file));
    }
    if !tc.avatar_file.trim().is_empty() && !still_used_avatars.contains(&tc.avatar_file) {
        let _ = fs::remove_file(cache_dir.join(&tc.avatar_file));
    }
    let thumbs_dir = cache_dir.join("thumbs");
    for id in &doomed_ids {
        if !still_used_ids.contains(id) {
            let _ = fs::remove_file(thumbs_dir.join(format!("{}.jpg", sanitize_name(id))));
        }
    }

    let mut manifest = cache::load_manifest(home);
    manifest.tracks.retain(|id, rel| {
        if still_used_ids.contains(id) {
            return true;
        }
        !doomed_ids.contains(id) && !rel.starts_with(&pl_dl_prefix)
    });
    manifest.failed.retain(|id, _| {
        still_used_ids.contains(id) || !doomed_ids.contains(id)
    });
    let _ = cache::save_manifest(home, &manifest);

    let external = is_external_md(home, cfg, &md_path);
    let md_existed = md_path.is_file();
    if delete_md && md_existed {
        let _ = fs::remove_file(&md_path);
    }
    config::save(home, cfg)?;

    let msg = if !md_existed {
        format!(
            "Deleted '{}', downloads, cache, and thumbnails (.md file already missing).",
            pl.name
        )
    } else if delete_md {
        format!(
            "Deleted '{}', downloads, cache, thumbnails, and .md file.",
            pl.name
        )
    } else if external {
        format!(
            "Deleted '{}', downloads, cache, and thumbnails (kept external .md file).",
            pl.name
        )
    } else {
        format!(
            "Deleted '{}', downloads, cache, and thumbnails (kept .md file).",
            pl.name
        )
    };
    cache::append_history(home, &msg);
    Ok(msg)
}

fn fetch_remote_or_net_err(
    ytdlp: &Path,
    cookies_from_browser: &str,
    url: &str,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
    cancelled_msg: &str,
) -> Result<RemotePlaylist, String> {
    match fetch_remote_playlist(ytdlp, cookies_from_browser, url, cancel) {
        Ok(r) => Ok(r),
        Err(_) if is_cancelled(cancel) => {
            emit(log_tx, cancelled_msg);
            Err(cancelled_msg.to_string())
        }
        Err(e) => {
            if !has_internet() {
                if let Some(sender) = log_tx {
                    let _ = sender.send(SyncEvent::NetworkLost);
                }
                return Err("No internet connection.".to_string());
            }
            Err(e)
        }
    }
}

/// Validates a local `.md`, fetches remote metadata first, and registers it only on success.
pub fn connect_local_md(
    home: &Path,
    cfg: &mut Config,
    md_path: &Path,
    source_of_truth: config::SourceOfTruth,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<(PlaylistConfig, String), String> {
    if is_cancelled(cancel) {
        return Err("Paused before connecting playlist.".to_string());
    }
    let (name, url, _) = validate_existing_md_file(home, cfg, md_path)?;
    let ytdlp = require_ytdlp(home, cfg)?;
    emit(log_tx, format!("[{name}] Fetching playlist metadata..."));
    let remote = fetch_remote_or_net_err(
        &ytdlp,
        &cfg.cookies_from_browser,
        &url,
        log_tx,
        cancel,
        "Connect paused.",
    )?;
    let (mut pl, added_msg) = register_existing_md(home, cfg, md_path)?;
    if source_of_truth != config::SourceOfTruth::Remote {
        let target_url = normalize_playlist_url(&pl.url);
        if let Some(cfg_pl) = cfg
            .playlists
            .iter_mut()
            .find(|p| normalize_playlist_url(&p.url) == target_url)
        {
            cfg_pl.source_of_truth = source_of_truth;
            pl.source_of_truth = source_of_truth;
        }
        config::save(home, cfg)?;
    }
    emit(log_tx, &added_msg);
    let _ = prepare_remote_sync(home, cfg, &pl, remote, log_tx)?;
    Ok((pl, added_msg))
}

/// Connects a remote playlist URL, creates its `.md` + metadata cache, and returns right before downloading.
pub fn connect_url_only(
    home: &Path,
    cfg: &mut Config,
    raw_input: &str,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<(PlaylistConfig, String), String> {
    if is_cancelled(cancel) {
        return Err("Paused before connecting playlist.".to_string());
    }
    let cleaned = raw_input.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if cleaned.is_empty() {
        return Err("Enter a playlist URL or choose a valid .md file.".to_string());
    }
    let url = normalize_playlist_url(cleaned);
    let ytdlp = require_ytdlp(home, cfg)?;

    emit(log_tx, "Fetching playlist metadata...");
    let remote = fetch_remote_or_net_err(
        &ytdlp,
        &cfg.cookies_from_browser,
        &url,
        log_tx,
        cancel,
        "Connect paused.",
    )?;
    let name = choose_playlist_name(&remote.title, &remote.id);

    let (entry, added_msg) = if let Some(existing) = cfg.playlists.iter().find(|p| p.url == url) {
        let pl = existing.clone();
        let msg = format!("Playlist '{}' is already connected.", pl.name);
        (pl, msg)
    } else {
        let entry = PlaylistConfig {
            name,
            url,
            md_file: String::new(),
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Remote,
            number_files: false,
        };
        cfg.playlists.push(entry.clone());
        config::save(home, cfg)?;
        let msg = format!("Added '{}' to config.toml.", entry.name);
        cache::append_history(home, &msg);
        (entry, msg)
    };
    emit(log_tx, &added_msg);
    let _ = prepare_remote_sync(home, cfg, &entry, remote, log_tx)?;
    Ok((entry, added_msg))
}

/// Syncs either one named playlist or every playlist in `config.toml`.
pub fn sync_all(home: &Path, cfg: &Config, target: Option<&str>) -> Result<Vec<String>, String> {
    sync_all_with_logs(home, cfg, target, None, None)
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        let filter = format!("PID eq {pid}");
        tools::hidden_command("tasklist.exe")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|o| {
                let txt = String::from_utf8_lossy(&o.stdout);
                let needle = format!(",\"{pid}\",");
                txt.contains(&needle)
            })
    }
    #[cfg(not(target_os = "windows"))]
    {
        tools::hidden_command("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    }
}

struct SyncLockGuard(PathBuf);

impl Drop for SyncLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Returns the PID holding `<home>/cache/sync.lock` if that process is still alive.
pub fn active_sync_pid(home: &Path) -> Option<u32> {
    let lock_path = home.join("cache").join("sync.lock");
    let pid = fs::read_to_string(&lock_path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())?;
    is_pid_alive(pid).then_some(pid)
}

/// Acquires `<home>/cache/sync.lock` atomically across CLI, daemon, and GUI processes.
fn acquire_sync_lock(home: &Path) -> Result<SyncLockGuard, String> {
    let lock_path = home.join("cache").join("sync.lock");
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let me = std::process::id().to_string();
    for _ in 0..2 {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut f) => {
                use std::io::Write;
                let _ = f.write_all(me.as_bytes());
                return Ok(SyncLockGuard(lock_path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(pid) = active_sync_pid(home) {
                    return Err(format!(
                        "Another sync is already running (pid {pid}). Wait for it to finish."
                    ));
                }
                // Stale lock left behind by a crashed process; clear and retry once.
                let _ = fs::remove_file(&lock_path);
            }
            Err(e) => return Err(format!("Failed creating {}: {e}", lock_path.display())),
        }
    }
    Err("Another sync is already running. Wait for it to finish.".to_string())
}

/// Same as `sync_all`, optionally streaming live progress events and checking `cancel`.
pub fn sync_all_with_logs(
    home: &Path,
    cfg: &Config,
    target: Option<&str>,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<String>, String> {
    if cfg.playlists.is_empty() {
        return Err("No playlists configured yet. Run `ypm connect <url>` first.".to_string());
    }
    let _lock = acquire_sync_lock(home)?;

    let selected: Vec<&PlaylistConfig> = match target {
        Some(name) => {
            let found = config::find_playlist(cfg, name)
                .ok_or_else(|| format!("No playlist matching '{name}' found in config.toml."))?;
            vec![found]
        }
        None => cfg.playlists.iter().collect(),
    };

    let ytdlp = require_ytdlp(home, cfg)?;
    let ffmpeg_dir = find_ffmpeg_dir(home, cfg);

    if !has_internet() {
        if let Some(sender) = log_tx {
            let _ = sender.send(SyncEvent::NetworkLost);
        }
        return Ok(vec!["Offline: waiting for internet connection.".to_string()]);
    }

    let single_pass = selected.len() == 1;
    let first_pass = if single_pass {
        DownloadPass::All
    } else {
        DownloadPass::FreshOnly
    };
    let mut deferred_retries: Vec<(&PlaylistConfig, PlaylistDoc, TrackCache)> = Vec::new();
    let mut logs = Vec::new();
    for pl in selected {
        if is_cancelled(cancel) {
            emit(log_tx, "Sync paused.");
            break;
        }
        let md_path = config::resolve_playlist_md_path(home, cfg, pl);
        if !single_pass
            && !md_path.is_file()
            && (!pl.md_file.trim().is_empty()
                || !cache::load_track_cache(home, &pl.name).tracks.is_empty())
        {
            let msg = format!(
                "Playlist file not found for '{}' at {}. Skipping until located.",
                pl.name,
                md_path.display()
            );
            emit(log_tx, &msg);
            cache::append_history(home, &msg);
            logs.push(msg);
            continue;
        }
        if pl.source_of_truth == config::SourceOfTruth::Local {
            let (msg, deferred) = match sync_local_only(
                home,
                cfg,
                pl,
                &ytdlp,
                ffmpeg_dir.as_deref(),
                first_pass,
                log_tx,
                cancel,
            ) {
                Ok(res) => res,
                Err(err) if !single_pass && err.starts_with("Playlist file not found") => {
                    emit(log_tx, &err);
                    cache::append_history(home, &err);
                    logs.push(err);
                    continue;
                }
                Err(err) => return Err(err),
            };
            logs.push(msg);
            if let Some(item) = deferred {
                deferred_retries.push((pl, item.0, item.1));
            }
            if is_cancelled(cancel) || !has_internet() {
                break;
            }
            continue;
        }
        emit(log_tx, format!("[{}] Fetching remote playlist...", pl.name));
        let remote = match fetch_remote_playlist(&ytdlp, &cfg.cookies_from_browser, &pl.url, cancel) {
            Ok(r) => r,
            Err(_) if is_cancelled(cancel) => {
                emit(log_tx, format!("[{}] Sync paused.", pl.name));
                break;
            }
            Err(e) => {
                if !has_internet() {
                    if let Some(sender) = log_tx {
                        let _ = sender.send(SyncEvent::NetworkLost);
                    }
                    break;
                }
                return Err(e);
            }
        };
        let (msg, deferred) = match sync_with_remote(
            home,
            cfg,
            pl,
            &ytdlp,
            ffmpeg_dir.as_deref(),
            remote,
            first_pass,
            log_tx,
            cancel,
        ) {
            Ok(res) => res,
            Err(err) if !single_pass && err.starts_with("Playlist file not found") => {
                emit(log_tx, &err);
                cache::append_history(home, &err);
                logs.push(err);
                continue;
            }
            Err(err) => return Err(err),
        };
        logs.push(msg);
        if let Some(item) = deferred {
            deferred_retries.push((pl, item.0, item.1));
        }
        if is_cancelled(cancel) || !has_internet() {
            break;
        }
    }

    if !single_pass && !is_cancelled(cancel) && has_internet() {
        for (pl, doc, mut track_cache) in deferred_retries {
            if is_cancelled(cancel) || !has_internet() {
                break;
            }
            let (newly_downloaded, failed_now, m3u8_count, halted) = finalize_downloads_and_m3u8(
                home,
                cfg,
                pl,
                &doc,
                &mut track_cache,
                &ytdlp,
                ffmpeg_dir.as_deref(),
                DownloadPass::FailedOnly,
                log_tx,
                cancel,
            )?;
            if newly_downloaded > 0 || failed_now > 0 || halted.is_some() {
                let msg = if let Some(reason) = halted {
                    format!(
                        "[{}] Retry sync {reason} ({newly_downloaded} downloaded).",
                        pl.name
                    )
                } else {
                    format!(
                        "[{}] Retried failed tracks | audio: {newly_downloaded} downloaded, {failed_now} failed | {m3u8_count} .m3u8 file(s)",
                        pl.name
                    )
                };
                emit(log_tx, &msg);
                cache::append_history(home, &msg);
                logs.push(msg);
            }
        }
    }
    Ok(logs)
}

#[allow(clippy::too_many_arguments)]
fn prepare_remote_sync(
    home: &Path,
    cfg: &Config,
    pl: &PlaylistConfig,
    remote: RemotePlaylist,
    log_tx: Option<&Sender<SyncEvent>>,
) -> Result<(PlaylistDoc, TrackCache, markdown::SyncDiff), String> {
    let md_path = config::resolve_playlist_md_path(home, cfg, pl);
    let mut track_cache: TrackCache = cache::load_track_cache(home, &pl.name);
    // Do not overwrite/wipe a renamed or moved `.md` if the playlist already has linked history.
    if !md_path.is_file() && (!pl.md_file.trim().is_empty() || !track_cache.tracks.is_empty()) {
        return Err(format!(
            "Playlist file not found for '{}' at {}. Use File Location to locate it.",
            pl.name,
            md_path.display()
        ));
    }
    if let Some(parent) = md_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }

    let mut doc = if md_path.is_file() {
        let raw = fs::read_to_string(&md_path)
            .map_err(|e| format!("Failed reading {}: {e}", md_path.display()))?;
        let mut parsed = markdown::parse(&raw, &pl.name, &pl.url);
        if parsed.title.trim().is_empty() && !remote.title.trim().is_empty() {
            parsed.title = remote.title.trim().to_string();
        }
        parsed
    } else {
        PlaylistDoc {
            title: pl.name.clone(),
            url: pl.url.clone(),
            root_tracks: Vec::new(),
            sections: Vec::new(),
        }
    };
    // Preserve any real titles/uploaders already recorded in `.md` before syncing remote placeholders.
    for t in doc.all_tracks() {
        if !markdown::needs_metadata(&t.title, &t.id) && !is_unavailable_title(&t.title) {
            let entry = track_cache.ensure_mut(&t.id);
            if entry.title.trim().is_empty() || is_unavailable_title(&entry.title) {
                entry.title = t.title.clone();
            }
            if entry.uploader.trim().is_empty() && !t.uploader.trim().is_empty() {
                entry.uploader = t.uploader.clone();
            }
        }
    }

    let prev_archived: HashSet<String> = track_cache
        .tracks
        .iter()
        .filter(|t| t.archived)
        .map(|t| t.id.clone())
        .collect();
    let prev_remote_ids = track_cache.active_remote_ids();
    let prev_remote_set: HashSet<&str> = prev_remote_ids
        .iter()
        .map(String::as_str)
        .collect();
    let prev_base = (!prev_remote_set.is_empty()).then_some(&prev_remote_set);
    let mut diff = markdown::apply_remote_sync(&mut doc, &remote.tracks, prev_base, cfg.archive_missing);

    track_cache.playlist_id = remote.id;
    track_cache.title = remote.title;
    track_cache.owner_name = remote.owner_name;
    track_cache.owner_url = remote.owner_url;
    if remote.remote_count.is_some() {
        track_cache.remote_count = remote.remote_count;
    }
    cache::upsert_remote_tracks(&mut track_cache, &remote.tracks);
    if cfg.archive_missing {
        diff.archived = doc
            .all_tracks()
            .into_iter()
            .filter(|t| {
                !prev_archived.contains(&t.id)
                    && track_cache.find(&t.id).is_some_and(|c| c.archived)
            })
            .count();
    }
    for (id, dur) in remote.durations {
        if let Some(entry) = track_cache.find_mut(&id) {
            entry.duration = dur;
        }
    }
    for (id, cid) in remote.channel_ids {
        if let Some(entry) = track_cache.find_mut(&id) {
            entry.channel_id = cid;
        }
    }
    restore_cached_titles(&mut doc, &track_cache);
    hydrate_missing_track_metadata(home, cfg, &pl.name, &mut doc, &mut track_cache, log_tx, None);

    let serialized = markdown::serialize(&doc);
    let needs_write = !md_path.is_file() || fs::read_to_string(&md_path).ok().as_deref() != Some(&serialized);
    if needs_write {
        fs::write(&md_path, serialized)
            .map_err(|e| format!("Failed writing {}: {e}", md_path.display()))?;
    }

    cache_playlist_images(
        home,
        &pl.name,
        &pl.url,
        &remote.avatar_url,
        &remote.cover_url,
        &mut track_cache,
    );
    cache::save_track_cache(home, &pl.name, &track_cache)?;
    if let Some(sender) = log_tx {
        let _ = sender.send(SyncEvent::MetadataSynced);
    }

    Ok((doc, track_cache, diff))
}

/// Rebuilds a missing playlist `.md` file from its remote URL and resets `md_file` to `playlists/<name>.md`.
/// Custom sections and unpushed local additions cannot be recovered; existing downloads stay matched by ID.
pub fn rebuild_playlist_md(
    home: &Path,
    cfg: &mut Config,
    playlist_idx: usize,
) -> Result<(PlaylistConfig, String), String> {
    let pl = cfg
        .playlists
        .get(playlist_idx)
        .ok_or_else(|| "Playlist no longer exists in config.toml.".to_string())?
        .clone();
    if pl.url.trim().is_empty() {
        return Err(format!(
            "Playlist '{}' has no remote URL to rebuild from.",
            pl.name
        ));
    }
    let ytdlp = require_ytdlp(home, cfg)?;
    let remote = fetch_remote_playlist(&ytdlp, &cfg.cookies_from_browser, &pl.url, None)?;

    let mut track_cache = cache::load_track_cache(home, &pl.name);
    let mut doc = PlaylistDoc {
        title: if pl.name.trim().is_empty() {
            remote.title.clone()
        } else {
            pl.name.clone()
        },
        url: pl.url.clone(),
        root_tracks: remote
            .tracks
            .iter()
            .map(|t| markdown::Track {
                id: t.id.clone(),
                title: t.title.clone(),
                uploader: t.uploader.clone(),
            })
            .collect(),
        sections: Vec::new(),
    };

    track_cache.playlist_id = remote.id;
    track_cache.title = remote.title;
    track_cache.owner_name = remote.owner_name;
    track_cache.owner_url = remote.owner_url;
    if remote.remote_count.is_some() {
        track_cache.remote_count = remote.remote_count;
    }
    cache::upsert_remote_tracks(&mut track_cache, &remote.tracks);
    for (id, dur) in remote.durations {
        if let Some(entry) = track_cache.find_mut(&id) {
            entry.duration = dur;
        }
    }
    for (id, cid) in remote.channel_ids {
        if let Some(entry) = track_cache.find_mut(&id) {
            entry.channel_id = cid;
        }
    }
    restore_cached_titles(&mut doc, &track_cache);

    let playlists_dir = config::resolve_path(home, &cfg.playlists_dir);
    fs::create_dir_all(&playlists_dir)
        .map_err(|e| format!("Failed creating {}: {e}", playlists_dir.display()))?;
    let md_path = playlists_dir.join(format!("{}.md", sanitize_name(&pl.name)));
    let serialized = markdown::serialize(&doc);
    fs::write(&md_path, serialized)
        .map_err(|e| format!("Failed writing {}: {e}", md_path.display()))?;

    cache_playlist_images(
        home,
        &pl.name,
        &pl.url,
        &remote.avatar_url,
        &remote.cover_url,
        &mut track_cache,
    );
    cache::save_track_cache(home, &pl.name, &track_cache)?;

    cfg.playlists[playlist_idx].md_file.clear();
    config::save(home, cfg)?;
    let updated = cfg.playlists[playlist_idx].clone();
    let msg = format!(
        "Rebuilt '{}' from YouTube ({} track(s)) -> {}",
        updated.name,
        doc.root_tracks.len(),
        md_path.display()
    );
    Ok((updated, msg))
}

#[allow(clippy::too_many_arguments)]
fn sync_local_only(
    home: &Path,
    cfg: &Config,
    pl: &PlaylistConfig,
    ytdlp: &Path,
    ffmpeg_dir: Option<&Path>,
    pass: DownloadPass,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<(String, Option<(PlaylistDoc, TrackCache)>), String> {
    let md_path = config::resolve_playlist_md_path(home, cfg, pl);
    if !md_path.is_file() {
        return Err(format!(
            "Playlist file not found for '{}': {}",
            pl.name,
            md_path.display()
        ));
    }
    emit(
        log_tx,
        format!("[{}] Local source of truth: skipping remote pull...", pl.name),
    );
    let raw = fs::read_to_string(&md_path)
        .map_err(|e| format!("Failed reading {}: {e}", md_path.display()))?;
    let mut doc = markdown::parse(&raw, &pl.name, &pl.url);
    let mut track_cache = cache::load_track_cache(home, &pl.name);
    restore_cached_titles(&mut doc, &track_cache);
    let hydrated = hydrate_missing_track_metadata(
        home,
        cfg,
        &pl.name,
        &mut doc,
        &mut track_cache,
        log_tx,
        cancel,
    );
    if hydrated {
        let _ = cache::save_track_cache(home, &pl.name, &track_cache);
    }
    let serialized = markdown::serialize(&doc);
    if serialized != raw {
        fs::write(&md_path, serialized)
            .map_err(|e| format!("Failed writing {}: {e}", md_path.display()))?;
    }
    let (newly_downloaded, failed_now, m3u8_count, halted) = finalize_downloads_and_m3u8(
        home,
        cfg,
        pl,
        &doc,
        &mut track_cache,
        ytdlp,
        ffmpeg_dir,
        pass,
        log_tx,
        cancel,
    )?;
    let msg = if let Some(reason) = halted {
        format!("[{}] Sync {reason} ({newly_downloaded} downloaded).", pl.name)
    } else {
        format!(
            "[{}] local only (skipped remote pull) | audio: {newly_downloaded} downloaded, {failed_now} failed | {m3u8_count} .m3u8 file(s)",
            pl.name
        )
    };
    emit(log_tx, &msg);
    cache::append_history(home, &msg);
    let deferred = matches!(pass, DownloadPass::FreshOnly).then_some((doc, track_cache));
    Ok((msg, deferred))
}

#[allow(clippy::too_many_arguments)]
fn finalize_downloads_and_m3u8(
    home: &Path,
    cfg: &Config,
    pl: &PlaylistConfig,
    doc: &PlaylistDoc,
    track_cache: &mut TrackCache,
    ytdlp: &Path,
    ffmpeg_dir: Option<&Path>,
    pass: DownloadPass,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<(usize, usize, usize, Option<&'static str>), String> {
    let downloads_root = config::resolve_path(home, &cfg.downloads_dir);
    let playlist_dl_dir = config::resolve_playlist_downloads_dir(home, cfg, pl);
    fs::create_dir_all(&playlist_dl_dir)
        .map_err(|e| format!("Failed creating {}: {e}", playlist_dl_dir.display()))?;

    let mut manifest = cache::load_manifest(home);
    let (newly_downloaded, failed_now, network_lost) = download_missing_tracks(
        home,
        &pl.name,
        doc,
        &downloads_root,
        &playlist_dl_dir,
        pl.number_files,
        ytdlp,
        ffmpeg_dir,
        &cfg.cookies_from_browser,
        &cfg.js_runtime_path,
        cfg.download_concurrency,
        &mut manifest,
        track_cache,
        pass,
        log_tx,
        cancel,
    );
    cache::save_manifest(home, &manifest)?;
    let _ = cache::save_track_cache(home, &pl.name, track_cache);

    let m3u8_count = if matches!(pass, DownloadPass::FailedOnly) && newly_downloaded == 0 {
        0
    } else {
        let downloaded_map = collect_downloaded_paths(doc, &downloads_root, &manifest);
        emit(
            log_tx,
            format!("[{}] Organizing .m3u8 playlists...", pl.name),
        );
        markdown::write_m3u8_files(doc, &playlist_dl_dir, &downloaded_map)?.len()
    };
    let halted = if network_lost {
        Some("offline")
    } else if is_cancelled(cancel) {
        Some("paused")
    } else {
        None
    };
    Ok((newly_downloaded, failed_now, m3u8_count, halted))
}

#[allow(clippy::too_many_arguments)]
fn sync_with_remote(
    home: &Path,
    cfg: &Config,
    pl: &PlaylistConfig,
    ytdlp: &Path,
    ffmpeg_dir: Option<&Path>,
    remote: RemotePlaylist,
    pass: DownloadPass,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<(String, Option<(PlaylistDoc, TrackCache)>), String> {
    let (doc, mut track_cache, diff) = prepare_remote_sync(home, cfg, pl, remote, log_tx)?;
    let (newly_downloaded, failed_now, m3u8_count, halted) = finalize_downloads_and_m3u8(
        home,
        cfg,
        pl,
        &doc,
        &mut track_cache,
        ytdlp,
        ffmpeg_dir,
        pass,
        log_tx,
        cancel,
    )?;

    if let Some(reason) = halted {
        let msg = format!("[{}] Sync {reason} ({newly_downloaded} downloaded).", pl.name);
        emit(log_tx, &msg);
        cache::append_history(home, &msg);
        return Ok((msg, None));
    }

    let summary = format!(
        "[{}] .md: +{} added, {} archived, {} removed | audio: {} downloaded, {} failed | {} .m3u8 file(s)",
        pl.name,
        diff.added,
        diff.archived,
        diff.removed,
        newly_downloaded,
        failed_now,
        m3u8_count
    );
    emit(log_tx, &summary);
    cache::append_history(home, &summary);
    let deferred = matches!(pass, DownloadPass::FreshOnly).then_some((doc, track_cache));
    Ok((summary, deferred))
}

fn restore_cached_titles(doc: &mut PlaylistDoc, track_cache: &TrackCache) {
    let restore = |tracks: &mut Vec<markdown::Track>| {
        for t in tracks.iter_mut() {
            if let Some(cached) = track_cache.find(&t.id) {
                if (markdown::needs_metadata(&t.title, &t.id) || is_unavailable_title(&t.title))
                    && !cached.title.trim().is_empty()
                    && !is_unavailable_title(&cached.title)
                {
                    t.title = cached.title.clone();
                }
                if t.uploader.trim().is_empty() && !cached.uploader.trim().is_empty() {
                    t.uploader = cached.uploader.clone();
                }
            }
        }
    };
    restore(&mut doc.root_tracks);
    for sec in &mut doc.sections {
        restore(&mut sec.tracks);
    }
}

/// Fetches metadata for tracks still missing a real title (e.g. raw pasted video URLs).
fn hydrate_missing_track_metadata(
    home: &Path,
    cfg: &Config,
    playlist_name: &str,
    doc: &mut PlaylistDoc,
    track_cache: &mut TrackCache,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> bool {
    let mut seen = HashSet::new();
    let missing_ids: Vec<String> = doc
        .all_tracks()
        .into_iter()
        .filter(|t| markdown::needs_metadata(&t.title, &t.id) && seen.insert(t.id.clone()))
        .map(|t| t.id.clone())
        .collect();
    if missing_ids.is_empty() {
        return false;
    }

    let mut updated = false;
    for id in missing_ids {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        emit(
            log_tx,
            format!("[{playlist_name}] Fetching metadata for {id}..."),
        );
        match fetch_single_track_info(home, cfg, &id) {
            Ok((info, dur)) => {
                let entry = track_cache.ensure_mut(&id);
                entry.title = info.title.clone();
                if !info.uploader.is_empty() {
                    entry.uploader = info.uploader.clone();
                }
                if dur.is_some() {
                    entry.duration = dur;
                }
                let _ = ensure_track_thumb(home, &id);
                let apply = |tracks: &mut Vec<markdown::Track>| {
                    for t in tracks.iter_mut().filter(|t| t.id == id) {
                        t.title = info.title.clone();
                        if t.uploader.trim().is_empty() && !info.uploader.is_empty() {
                            t.uploader = info.uploader.clone();
                        }
                    }
                };
                apply(&mut doc.root_tracks);
                for sec in &mut doc.sections {
                    apply(&mut sec.tracks);
                }
                updated = true;
            }
            Err(err) => {
                emit(
                    log_tx,
                    format!("[{playlist_name}] Metadata lookup failed for {id}: {err}"),
                );
            }
        }
    }
    updated
}

struct PendingDownload {
    id: String,
    title: String,
    uploader: String,
    template: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadPass {
    All,
    FreshOnly,
    FailedOnly,
}

fn build_download_queue(
    doc: &PlaylistDoc,
    playlist_dl_dir: &Path,
    number_files: bool,
    manifest: &Manifest,
    track_cache: &TrackCache,
    skip_ids: &HashSet<String>,
    pass: DownloadPass,
) -> VecDeque<PendingDownload> {
    let mut fresh = Vec::new();
    let mut failed_retries = Vec::new();
    let mut seen = HashSet::new();
    let mut used_stems: HashSet<String> = existing_playlist_stems(playlist_dl_dir);

    for (idx, track) in doc.all_tracks().into_iter().enumerate() {
        let is_archived = track_cache.find(&track.id).is_some_and(|c| c.archived);
        if is_archived || skip_ids.contains(&track.id) || !seen.insert(track.id.clone()) {
            continue;
        }
        if is_unavailable_title(&track.title)
            || track_cache.find(&track.id).is_some_and(|c| c.unavailable)
        {
            continue;
        }
        let is_failed = manifest.failed.contains_key(&track.id);
        if (pass == DownloadPass::FreshOnly && is_failed)
            || (pass == DownloadPass::FailedOnly && !is_failed)
        {
            continue;
        }
        let template = build_clean_output_template(
            playlist_dl_dir,
            &track.title,
            idx + 1,
            number_files,
            &mut used_stems,
        );
        let item = PendingDownload {
            id: track.id.clone(),
            title: track.title.clone(),
            uploader: track.uploader.clone(),
            template,
        };
        if is_failed {
            failed_retries.push(item);
        } else {
            fresh.push(item);
        }
    }

    let mut combined = VecDeque::with_capacity(fresh.len() + failed_retries.len());
    combined.extend(fresh);
    combined.extend(failed_retries);
    combined
}

#[allow(clippy::too_many_arguments)]
fn download_missing_tracks(
    home: &Path,
    playlist_name: &str,
    doc: &PlaylistDoc,
    downloads_root: &Path,
    playlist_dl_dir: &Path,
    number_files: bool,
    ytdlp: &Path,
    ffmpeg_dir: Option<&Path>,
    browser: &str,
    js_runtime_path: &str,
    concurrency: usize,
    manifest: &mut Manifest,
    track_cache: &mut TrackCache,
    pass: DownloadPass,
    log_tx: Option<&Sender<SyncEvent>>,
    cancel: Option<&AtomicBool>,
) -> (usize, usize, bool) {
    let mut adopted_any = false;
    let mut skip_ids = HashSet::new();

    for track in doc.all_tracks() {
        if track_cache.find(&track.id).is_some_and(|c| c.archived) {
            continue;
        }
        if let Some(rel) = manifest.tracks.get(&track.id) {
            if downloads_root.join(rel).is_file() {
                skip_ids.insert(track.id.clone());
                continue;
            }
        }
        // Adopt audio files already saved on disk matching this track ID (from interrupted runs)
        if let Some(existing) = find_downloaded_by_id(playlist_dl_dir, &track.id) {
            let rel = existing
                .strip_prefix(downloads_root)
                .unwrap_or(&existing)
                .to_string_lossy()
                .replace('\\', "/");
            manifest.tracks.insert(track.id.clone(), rel);
            manifest.failed.remove(&track.id);
            adopted_any = true;
            skip_ids.insert(track.id.clone());
            if let Some(sender) = log_tx {
                let _ = sender.send(SyncEvent::TrackDownloaded {
                    video_id: track.id.clone(),
                });
            }
        }
    }

    let queue = build_download_queue(
        doc,
        playlist_dl_dir,
        number_files,
        manifest,
        track_cache,
        &skip_ids,
        pass,
    );
    if queue.is_empty() {
        if adopted_any {
            let _ = cache::save_manifest(home, manifest);
        }
        return (0, 0, false);
    }

    struct SharedState<'a> {
        queue: VecDeque<PendingDownload>,
        manifest: &'a mut Manifest,
        track_cache: &'a mut TrackCache,
        downloaded: usize,
        failed: usize,
        network_lost: bool,
    }

    let worker_count = concurrency.max(1).min(queue.len());
    let shared = Mutex::new(SharedState {
        queue,
        manifest,
        track_cache,
        downloaded: 0,
        failed: 0,
        network_lost: false,
    });

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                loop {
                    if is_cancelled(cancel) {
                        break;
                    }
                    let task = {
                        let Ok(mut guard) = shared.lock() else {
                            break;
                        };
                        if guard.network_lost {
                            break;
                        }
                        guard.queue.pop_front()
                    };
                    let Some(item) = task else {
                        break;
                    };

                    let downloading_msg =
                        format!("[{playlist_name}] Downloading: {} ({})", item.title, item.id);
                    println!("{downloading_msg}");
                    if let Some(sender) = log_tx {
                        let _ = sender.send(SyncEvent::TrackDownloading {
                            video_id: item.id.clone(),
                            text: downloading_msg,
                        });
                    }

                    let outcome = download_single_track(
                        home,
                        ytdlp,
                        ffmpeg_dir,
                        browser,
                        js_runtime_path,
                        &item.id,
                        &item.template,
                        cancel,
                    );

                    match outcome {
                        Ok(abs_path) => {
                            let rel = abs_path
                                .strip_prefix(downloads_root)
                                .unwrap_or(&abs_path)
                                .to_string_lossy()
                                .replace('\\', "/");
                            if let Ok(mut guard) = shared.lock() {
                                guard.manifest.tracks.insert(item.id.clone(), rel);
                                guard.manifest.failed.remove(&item.id);
                                guard.downloaded += 1;
                                // Save incrementally so closing mid-sync preserves finished downloads and .m3u8 files.
                                let _ = cache::save_manifest(home, guard.manifest);
                                let dl_map = collect_downloaded_paths(doc, downloads_root, guard.manifest);
                                let _ = markdown::write_m3u8_files(doc, playlist_dl_dir, &dl_map);
                            }
                            println!("[{playlist_name}] Downloaded: {} ({})", item.title, item.id);
                            if let Some(sender) = log_tx {
                                let _ = sender.send(SyncEvent::TrackDownloaded {
                                    video_id: item.id.clone(),
                                });
                            }
                        }
                        Err(_) if is_cancelled(cancel) => break,
                        Err(err) => {
                            if !has_internet() {
                                let notify = if let Ok(mut guard) = shared.lock() {
                                    let first = !guard.network_lost;
                                    guard.network_lost = true;
                                    first
                                } else {
                                    false
                                };
                                if notify {
                                    if let Some(sender) = log_tx {
                                        let _ = sender.send(SyncEvent::NetworkLost);
                                    }
                                }
                                break;
                            }
                            let msg = format!(
                                "[{playlist_name}] [failed] {} ({}): {err}",
                                item.title, item.id
                            );
                            eprintln!("  {msg}");
                            if let Some(sender) = log_tx {
                                let _ = sender.send(SyncEvent::TrackFailed { text: msg });
                            }
                            if let Ok(mut guard) = shared.lock() {
                                if is_unavailable_error(&err) {
                                    let entry = guard.track_cache.ensure_mut(&item.id);
                                    if entry.title.trim().is_empty() {
                                        entry.title = item.title.clone();
                                    }
                                    if entry.uploader.trim().is_empty() {
                                        entry.uploader = item.uploader.clone();
                                    }
                                    entry.unavailable = true;
                                    let _ = cache::save_track_cache(
                                        home,
                                        playlist_name,
                                        guard.track_cache,
                                    );
                                    guard.manifest.failed.remove(&item.id);
                                } else {
                                    guard.manifest.failed.insert(item.id.clone(), err);
                                }
                                guard.failed += 1;
                            }
                        }
                    }
                }
            });
        }
    });

    let guard = shared.into_inner().expect("sync worker mutex poisoned");
    if adopted_any && guard.downloaded == 0 {
        let _ = cache::save_manifest(home, guard.manifest);
    }
    (guard.downloaded, guard.failed, guard.network_lost)
}

pub fn is_unavailable_title(title: &str) -> bool {
    let t = title.trim();
    t.eq_ignore_ascii_case("Private video")
        || t.eq_ignore_ascii_case("[Private video]")
        || t.eq_ignore_ascii_case("[Deleted video]")
}

/// Downloads or retries a single pending track and updates `<home>/cache/manifest.json`.
#[allow(clippy::too_many_arguments)]
pub fn download_one_track(
    home: &Path,
    cfg: &Config,
    playlist_name: &str,
    track_id: &str,
    track_title: &str,
    track_pos_1based: usize,
    number_files: bool,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    if is_unavailable_title(track_title) {
        return Err(format!("'{track_title}' is unavailable on YouTube."));
    }
    let ytdlp = require_ytdlp(home, cfg)?;
    let ffmpeg_dir = find_ffmpeg_dir(home, cfg);
    let downloads_root = config::resolve_path(home, &cfg.downloads_dir);
    let playlist_dl_dir = config::find_playlist(cfg, playlist_name)
        .map(|pl| config::resolve_playlist_downloads_dir(home, cfg, pl))
        .unwrap_or_else(|| downloads_root.join(sanitize_name(playlist_name)));
    fs::create_dir_all(&playlist_dl_dir)
        .map_err(|e| format!("Failed creating {}: {e}", playlist_dl_dir.display()))?;

    let mut used_stems = existing_playlist_stems(&playlist_dl_dir);
    let template = build_clean_output_template(
        &playlist_dl_dir,
        track_title,
        track_pos_1based,
        number_files,
        &mut used_stems,
    );

    let mut manifest = cache::load_manifest(home);
    match download_single_track(
        home,
        &ytdlp,
        ffmpeg_dir.as_deref(),
        &cfg.cookies_from_browser,
        &cfg.js_runtime_path,
        track_id,
        &template,
        cancel,
    ) {
        Ok(abs_path) => {
            let rel = abs_path
                .strip_prefix(&downloads_root)
                .unwrap_or(&abs_path)
                .to_string_lossy()
                .replace('\\', "/");
            manifest.tracks.insert(track_id.to_string(), rel);
            manifest.failed.remove(track_id);
            cache::save_manifest(home, &manifest)?;
            let mut tc = cache::load_track_cache(home, playlist_name);
            if let Some(entry) = tc.find_mut(track_id)
                && entry.unavailable
            {
                entry.unavailable = false;
                let _ = cache::save_track_cache(home, playlist_name, &tc);
            }
            if let Some(pl_cfg) = cfg.playlists.iter().find(|p| p.name == playlist_name) {
                let md_path = config::resolve_playlist_md_path(home, cfg, pl_cfg);
                if let Ok(raw) = fs::read_to_string(&md_path) {
                    let doc = markdown::parse(&raw, &pl_cfg.name, &pl_cfg.url);
                    let dl_map = collect_downloaded_paths(&doc, &downloads_root, &manifest);
                    let _ = markdown::write_m3u8_files(&doc, &playlist_dl_dir, &dl_map);
                }
            }
            println!("[{playlist_name}] Downloaded: {track_title} ({track_id})");
            Ok(track_id.to_string())
        }
        Err(_) if is_cancelled(cancel) => Err("Download paused.".to_string()),
        Err(err) => {
            if is_unavailable_error(&err) {
                let mut tc = cache::load_track_cache(home, playlist_name);
                let entry = tc.ensure_mut(track_id);
                if entry.title.trim().is_empty() {
                    entry.title = track_title.to_string();
                }
                entry.unavailable = true;
                let _ = cache::save_track_cache(home, playlist_name, &tc);
                manifest.failed.remove(track_id);
            } else {
                manifest.failed.insert(track_id.to_string(), err.clone());
            }
            let _ = cache::save_manifest(home, &manifest);
            Err(format!("[{playlist_name}] [failed] {track_title} ({track_id}): {err}"))
        }
    }
}

/// Scans `downloads_root` and playlist subfolders for untracked audio files with embedded video IDs.
pub fn scan_downloaded_files(
    downloads_root: &Path,
    known_rels: &HashSet<String>,
) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let Ok(entries) = fs::read_dir(downloads_root) else {
        return found;
    };
    let mut dirs = vec![downloads_root.to_path_buf()];
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() && p.file_name().and_then(|n| n.to_str()) != Some("sections") {
            dirs.push(p);
        }
    }
    for dir in dirs {
        let Ok(files) = fs::read_dir(dir) else {
            continue;
        };
        for file in files.flatten() {
            let p = file.path();
            if !p.is_file() || is_non_audio_file(&p) {
                continue;
            }
            let rel = p
                .strip_prefix(downloads_root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if known_rels.contains(&rel) {
                continue;
            }
            if let Some(id) = extract_embedded_video_id(&p) {
                found.entry(id).or_insert(rel);
            }
        }
    }
    found
}

fn is_non_audio_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    [
        ".part", ".m3u8", ".json", ".webp", ".jpg", ".jpeg", ".png", ".ytdl", ".temp",
    ]
    .iter()
    .any(|ext| name.ends_with(ext))
}

/// Removes leftover artwork and temp files (`.webp`, `.jpg`, `.part`, etc.) created by a failed download.
fn cleanup_failed_download_artifacts(out_template: &Path) {
    let (Some(parent), Some(tmpl_name)) = (
        out_template.parent(),
        out_template.file_name().and_then(|n| n.to_str()),
    ) else {
        return;
    };
    let stem = tmpl_name.strip_suffix(".%(ext)s").unwrap_or(tmpl_name);
    if stem.is_empty() {
        return;
    }
    let prefix = format!("{stem}.");
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        let is_artifact = [
            ".part", ".webp", ".jpg", ".jpeg", ".png", ".ytdl", ".temp",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext));
        if name.starts_with(&prefix) && is_artifact {
            let _ = fs::remove_file(&p);
        }
    }
}

fn existing_playlist_stems(dir: &Path) -> HashSet<String> {
    let mut stems = HashSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return stems;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && !is_non_audio_file(&p) {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                stems.insert(stem.to_lowercase());
            }
        }
    }
    stems
}

fn build_clean_output_template(
    playlist_dl_dir: &Path,
    title: &str,
    pos_1based: usize,
    number_files: bool,
    used_stems: &mut HashSet<String>,
) -> PathBuf {
    let base_stem = if number_files {
        format!("{:04} - {}", pos_1based, sanitize_name(title))
    } else {
        sanitize_name(title)
    };
    let lower_base = base_stem.to_lowercase();
    let suffix = if used_stems.insert(lower_base) {
        String::new()
    } else {
        let mut n = 2usize;
        while !used_stems.insert(format!("{base_stem} ({n})").to_lowercase()) {
            n += 1;
        }
        format!(" ({n})")
    };

    let tmpl = if number_files {
        format!("{:04} - %(title).110B{suffix}.%(ext)s", pos_1based)
    } else {
        format!("%(title).110B{suffix}.%(ext)s")
    };
    playlist_dl_dir.join(tmpl)
}

/// Reads the first 64 KB of an audio file header to extract the embedded `watch?v=<id>` tag.
fn extract_embedded_video_id(path: &Path) -> Option<String> {
    use std::io::Read;

    let mut file = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 65_536];
    let n = file.read(&mut buf).ok()?;
    extract_watch_id_from_bytes(&buf[..n])
}

fn extract_watch_id_from_bytes(bytes: &[u8]) -> Option<String> {
    // Prefer exact Vorbis `PURL=` tags first so we never read the next comment's
    // length byte (e.g. `0x37` == `'7'`) or a decoy link inside `DESCRIPTION=`.
    if let Some(id) = find_purl_watch_id(bytes) {
        return Some(id);
    }
    extract_id_after_marker(bytes)
}

fn find_purl_watch_id(bytes: &[u8]) -> Option<String> {
    let key = b"purl=";
    let mut offset = 0;
    while let Some(rel) = bytes[offset..]
        .windows(key.len())
        .position(|w| w.eq_ignore_ascii_case(key))
    {
        let pos = offset + rel;
        let field = if pos >= 4 {
            let len = u32::from_le_bytes([
                bytes[pos - 4],
                bytes[pos - 3],
                bytes[pos - 2],
                bytes[pos - 1],
            ]) as usize;
            if (10..=512).contains(&len) && pos + len <= bytes.len() {
                &bytes[pos..pos + len]
            } else {
                &bytes[pos..bytes.len().min(pos + 512)]
            }
        } else {
            &bytes[pos..bytes.len().min(pos + 512)]
        };
        if let Some(id) = extract_id_after_marker(field) {
            return Some(id);
        }
        offset = pos + key.len();
    }
    None
}

fn extract_id_after_marker(bytes: &[u8]) -> Option<String> {
    let marker = b"watch?v=";
    let pos = bytes.windows(marker.len()).position(|w| w == marker)?;
    let rest = &bytes[pos + marker.len()..];
    let mut end = rest
        .iter()
        .position(|&b| !b.is_ascii_alphanumeric() && b != b'_' && b != b'-')
        .unwrap_or(rest.len());
    // Guard against unframed Vorbis comment strings abutting a 32-bit LE length prefix.
    if end > 1 && rest[end..].starts_with(&[0, 0, 0]) {
        end -= 1;
    }
    if !(6..=32).contains(&end) {
        return None;
    }
    std::str::from_utf8(&rest[..end]).ok().map(str::to_string)
}

/// Snapshot of files in the output directory before a download attempt so failed attempts
/// can clean up any newly written partial/corrupt audio files without touching older downloads.
fn snapshot_dir_files(out_template: &Path) -> HashSet<PathBuf> {
    let Some(parent) = out_template.parent() else {
        return HashSet::new();
    };
    fs::read_dir(parent)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default()
}

fn cleanup_new_failed_files(
    out_template: &Path,
    before: &HashSet<PathBuf>,
    video_id: &str,
    known_file: Option<&Path>,
) {
    cleanup_failed_download_artifacts(out_template);
    let Some(parent) = out_template.parent() else {
        return;
    };
    let known_stem = known_file
        .and_then(|f| f.file_stem())
        .and_then(|s| s.to_str());
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || before.contains(&p) {
            continue;
        }
        let stem_match = known_stem.is_some_and(|ks| {
            p.file_stem().and_then(|s| s.to_str()) == Some(ks)
        });
        let id_match = !is_non_audio_file(&p)
            && extract_embedded_video_id(&p).as_deref() == Some(video_id);
        if stem_match || id_match {
            let _ = fs::remove_file(&p);
        }
    }
}

fn is_postprocess_error(err: &str) -> bool {
    let lower = err.to_lowercase();
    lower.contains("postprocessing")
        || lower.contains("ffprobe")
        || lower.contains("conversion failed")
        || lower.contains("audio codec")
}

fn download_single_track(
    home: &Path,
    ytdlp: &Path,
    ffmpeg_dir: Option<&Path>,
    browser: &str,
    js_runtime_path: &str,
    video_id: &str,
    out_template: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf, String> {
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    let out_tmpl = out_template.to_string_lossy().to_string();
    let cache_dir = home.join("cache");
    let _ = fs::create_dir_all(&cache_dir);
    // Write the final filepath to a UTF-8 file so Windows console code pages cannot corrupt Unicode names.
    let path_log = cache_dir.join(format!("dl_path_{}.txt", sanitize_name(video_id)));
    let _ = fs::remove_file(&path_log);
    let path_log_str = path_log.to_string_lossy().to_string();
    let before = snapshot_dir_files(out_template);

    let ffmpeg_loc_str = ffmpeg_dir.map(|d| d.to_string_lossy().to_string());
    let js_runtime_spec = tools::find_js_runtime(Some(home), js_runtime_path)
        .map(|(runtime, runtime_path)| format!("{runtime}:{}", runtime_path.to_string_lossy()));

    let build_args = |embed_thumbnail: bool| -> Vec<&str> {
        // Prefer native Opus without forcing lossy re-encodes of AAC/M4A-only tracks (prevents ffprobe/conversion corruption).
        let mut args = vec![
            "--no-playlist",
            "-f",
            "bestaudio[acodec=opus]/bestaudio",
            "-x",
            "--audio-quality",
            "0",
            "--embed-metadata",
        ];
        if embed_thumbnail {
            args.push("--embed-thumbnail");
        }
        args.extend([
            "--print-to-file",
            "after_move:filepath",
            &path_log_str,
            "-o",
            &out_tmpl,
        ]);
        if let Some(loc) = &ffmpeg_loc_str {
            args.push("--ffmpeg-location");
            args.push(loc);
        }
        if let Some(spec) = &js_runtime_spec {
            args.push("--js-runtimes");
            args.push(spec);
            args.push("--remote-components");
            args.push("ejs:github");
        }
        args.push(&url);
        args
    };

    let args = build_args(true);
    let out = match run_ytdlp_with_cookie_fallback(ytdlp, browser, &args, cancel) {
        Ok(out) => out,
        Err(err) if is_postprocess_error(&err) && !is_cancelled(cancel) => {
            let _ = fs::remove_file(&path_log);
            cleanup_new_failed_files(out_template, &before, video_id, None);
            let retry_args = build_args(false);
            match run_ytdlp_with_cookie_fallback(ytdlp, browser, &retry_args, cancel) {
                Ok(out) => out,
                Err(retry_err) => {
                    let _ = fs::remove_file(&path_log);
                    cleanup_new_failed_files(out_template, &before, video_id, None);
                    return Err(retry_err);
                }
            }
        }
        Err(err) => {
            let _ = fs::remove_file(&path_log);
            cleanup_new_failed_files(out_template, &before, video_id, None);
            return Err(err);
        }
    };
    let logged_path = fs::read_to_string(&path_log).unwrap_or_default();
    let _ = fs::remove_file(&path_log);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let source = if !logged_path.trim().is_empty() {
        logged_path.as_str()
    } else {
        stdout.as_ref()
    };
    let Some(file_line) = source
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| PathBuf::from(l.trim()))
    else {
        cleanup_new_failed_files(out_template, &before, video_id, None);
        return Err("yt-dlp finished without printing output filepath".to_string());
    };

    if file_line.is_file() {
        return Ok(file_line);
    }
    if let Some(parent) = out_template.parent() {
        if let Some(found) = find_downloaded_by_id(parent, video_id) {
            return Ok(found);
        }
    }
    cleanup_new_failed_files(out_template, &before, video_id, Some(&file_line));
    Err(format!("Expected downloaded file missing: {}", file_line.display()))
}

fn find_downloaded_by_id(dir: &Path, video_id: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && !is_non_audio_file(&p) {
            if extract_embedded_video_id(&p).as_deref() == Some(video_id) {
                return Some(p);
            }
        }
    }
    None
}

fn collect_downloaded_paths(
    doc: &PlaylistDoc,
    downloads_root: &Path,
    manifest: &Manifest,
) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for t in doc.all_tracks() {
        if let Some(rel) = manifest.tracks.get(&t.id) {
            let full = downloads_root.join(rel);
            if full.is_file() {
                map.insert(t.id.clone(), full);
            }
        }
    }
    map
}

fn fetch_remote_playlist(
    ytdlp: &Path,
    browser: &str,
    url: &str,
    cancel: Option<&AtomicBool>,
) -> Result<RemotePlaylist, String> {
    let args = ["--flat-playlist", "-J", url];
    let out = run_ytdlp_with_cookie_fallback(ytdlp, browser, &args, cancel)?;
    let json_text = String::from_utf8_lossy(&out.stdout);
    parse_ytdlp_playlist_json(&json_text, url)
}

/// Fetches raw `yt-dlp --flat-playlist -J` output and writes it to `cache/logs/dump_ytdlp_<label>.json`.
pub fn dump_ytdlp_playlist_json(
    home: &Path,
    cfg: &Config,
    label: &str,
    url: &str,
) -> Result<PathBuf, String> {
    let ytdlp = require_ytdlp(home, cfg)?;
    let out = run_ytdlp_with_cookie_fallback(
        &ytdlp,
        &cfg.cookies_from_browser,
        &["--flat-playlist", "-J", url],
        None,
    )?;
    let raw = String::from_utf8_lossy(&out.stdout);
    let body = match serde_json::from_str::<Value>(&raw) {
        Ok(val) => serde_json::to_string_pretty(&val).unwrap_or_else(|_| raw.into_owned()),
        Err(_) => raw.into_owned(),
    };
    let dir = home.join("cache").join("logs");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating {}: {e}", dir.display()))?;
    let path = dir.join(format!("dump_ytdlp_{}.json", sanitize_name(label)));
    fs::write(&path, body).map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(path)
}

enum CmdOutcome {
    Done(Output),
    Cancelled,
}

fn kill_process_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let _ = tools::hidden_command("taskkill")
            .args(["/F", "/T", "/PID", &pid])
            .output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_command_cancellable(
    mut cmd: Command,
    cancel: Option<&AtomicBool>,
) -> Result<CmdOutcome, String> {
    if is_cancelled(cancel) {
        return Ok(CmdOutcome::Cancelled);
    }
    let Some(flag) = cancel else {
        let out = cmd.output().map_err(|e| format!("Failed spawning yt-dlp: {e}"))?;
        return Ok(CmdOutcome::Done(out));
    };

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed spawning yt-dlp: {e}"))?;

    // Drain pipes concurrently so large yt-dlp output never blocks `try_wait`.
    let out_reader = child.stdout.take().map(|mut s| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });
    let err_reader = child.stderr.take().map(|mut s| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if flag.load(Ordering::Relaxed) {
                    kill_process_tree(&mut child);
                    if let Some(h) = out_reader {
                        let _ = h.join();
                    }
                    if let Some(h) = err_reader {
                        let _ = h.join();
                    }
                    return Ok(CmdOutcome::Cancelled);
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                kill_process_tree(&mut child);
                return Err(format!("Failed waiting on yt-dlp: {e}"));
            }
        }
    };

    let stdout = out_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(CmdOutcome::Done(Output {
        status,
        stdout,
        stderr,
    }))
}

/// Runs yt-dlp without browser cookies first; if that fails and Firefox is installed, retries
/// with `--cookies-from-browser` so public playlists work without requiring Firefox.
fn run_ytdlp_with_cookie_fallback(
    ytdlp: &Path,
    browser: &str,
    base_args: &[&str],
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    let program = ytdlp.to_string_lossy();
    let mut plain_cmd = tools::hidden_command(&program);
    plain_cmd
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .args(base_args);
    let plain = match run_command_cancellable(plain_cmd, cancel)? {
        CmdOutcome::Done(out) => out,
        CmdOutcome::Cancelled => return Err("Paused by user".to_string()),
    };

    if plain.status.success() {
        return Ok(plain);
    }
    if is_cancelled(cancel) {
        return Err("Paused by user".to_string());
    }

    let plain_err = String::from_utf8_lossy(&plain.stderr).trim().to_string();
    let trimmed_browser = browser.trim();
    let cookie_browser = if trimmed_browser.is_empty() || trimmed_browser.eq_ignore_ascii_case("auto") {
        "firefox"
    } else {
        trimmed_browser
    };

    if cookie_browser.eq_ignore_ascii_case("firefox") && tools::find_firefox().is_none() {
        return Err(format!(
            "yt-dlp failed ({plain_err}). If this playlist requires authentication or hits bot checks, install Firefox and sign in to YouTube."
        ));
    }

    let mut cookie_args = vec!["--cookies-from-browser", cookie_browser];
    cookie_args.extend_from_slice(base_args);

    let mut cookie_cmd = tools::hidden_command(&program);
    cookie_cmd
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .args(&cookie_args);
    let with_cookies = match run_command_cancellable(cookie_cmd, cancel)
        .map_err(|e| format!("Failed spawning yt-dlp with cookies: {e}"))?
    {
        CmdOutcome::Done(out) => out,
        CmdOutcome::Cancelled => return Err("Paused by user".to_string()),
    };

    if with_cookies.status.success() {
        Ok(with_cookies)
    } else {
        let cookie_err = String::from_utf8_lossy(&with_cookies.stderr)
            .trim()
            .to_string();
        Err(format!("yt-dlp failed: {cookie_err}"))
    }
}

fn parse_ytdlp_playlist_json(raw: &str, fallback_url: &str) -> Result<RemotePlaylist, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid JSON from yt-dlp: {e}"))?;

    let id = val
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| markdown::extract_playlist_id(fallback_url))
        .unwrap_or_default();

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Playlist")
        .trim()
        .to_string();

    let owner_name = val
        .get("channel")
        .or_else(|| val.get("uploader"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let owner_url = val
        .get("channel_url")
        .or_else(|| val.get("uploader_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let avatar_url = val
        .get("thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|t| t.get("id").and_then(|s| s.as_str()) == Some("avatar_uncropped"))
                .and_then(|t| t.get("url").and_then(|u| u.as_str()))
        })
        .unwrap_or("")
        .to_string();

    let mut cover_url = pick_playlist_thumb_url(val.get("thumbnails"));
    let entry_count = val
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let remote_count = val
        .get("playlist_count")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n > 0)
        .or((entry_count > 1).then_some(entry_count));

    let mut tracks = Vec::new();
    let mut durations = HashMap::new();
    let mut channel_ids = HashMap::new();
    if let Some(entries) = val.get("entries").and_then(|v| v.as_array()) {
        for item in entries {
            let Some(vid) = item.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let raw_title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let track_title = if raw_title.is_empty() {
                "Private video"
            } else {
                raw_title
            };
            if cover_url.is_empty() && !is_unavailable_title(track_title) {
                cover_url = format!("https://i.ytimg.com/vi/{vid}/mqdefault.jpg");
            }
            let uploader = item
                .get("channel")
                .or_else(|| item.get("uploader"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let dur = item
                .get("duration")
                .and_then(|v| v.as_f64())
                .map(|d| d.max(0.0).round() as u64);
            if let Some(cid) = item
                .get("channel_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                channel_ids.insert(vid.to_string(), cid.to_string());
            }

            durations.insert(vid.to_string(), dur);
            tracks.push(RemoteTrack {
                id: vid.to_string(),
                title: track_title.to_string(),
                uploader,
            });
        }
    }

    Ok(RemotePlaylist {
        id,
        title,
        owner_name,
        owner_url,
        avatar_url,
        cover_url,
        remote_count,
        tracks,
        durations,
        channel_ids,
    })
}

/// Fetches a playlist's sidebar cover thumbnail and owner avatar on demand (used by sync and GUI backfill).
pub fn refresh_playlist_images(home: &Path, cfg: &Config, pl: &PlaylistConfig) -> Result<(), String> {
    let mut track_cache = cache::load_track_cache(home, &pl.name);
    let ytdlp = require_ytdlp(home, cfg)?;
    let url = normalize_playlist_url(&pl.url);
    let out = run_ytdlp_with_cookie_fallback(
        &ytdlp,
        &cfg.cookies_from_browser,
        &["--flat-playlist", "--playlist-items", "1", "-J", &url],
        None,
    )?;
    let remote = parse_ytdlp_playlist_json(&String::from_utf8_lossy(&out.stdout), &url)?;
    if track_cache.owner_name.is_empty() {
        track_cache.owner_name = remote.owner_name;
    }
    if track_cache.owner_url.is_empty() {
        track_cache.owner_url = remote.owner_url;
    }
    if remote.remote_count.is_some() {
        track_cache.remote_count = remote.remote_count;
    }
    cache_playlist_images(
        home,
        &pl.name,
        &url,
        &remote.avatar_url,
        &remote.cover_url,
        &mut track_cache,
    );
    cache::save_track_cache(home, &pl.name, &track_cache)
}

/// Fetches title, uploader, and duration for a single video ID via `yt-dlp`.
pub fn fetch_single_track_info(
    home: &Path,
    cfg: &Config,
    video_id: &str,
) -> Result<(RemoteTrack, Option<u64>), String> {
    let ytdlp = require_ytdlp(home, cfg)?;
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    let out = run_ytdlp_with_cookie_fallback(
        &ytdlp,
        &cfg.cookies_from_browser,
        &["--no-playlist", "--dump-single-json", &url],
        None,
    )?;
    let val: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Invalid track JSON from yt-dlp: {e}"))?;
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(video_id)
        .to_string();
    let uploader = val
        .get("channel")
        .or_else(|| val.get("uploader"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let duration = val
        .get("duration")
        .and_then(Value::as_f64)
        .map(|d| d.max(0.0).round() as u64);

    Ok((
        RemoteTrack {
            id: video_id.to_string(),
            title,
            uploader,
        },
        duration,
    ))
}

/// Downloads a 16:9 thumbnail (`maxresdefault` -> `hqdefault` -> `mqdefault` -> `default`) into `<home>/cache/thumbs/<id>.jpg`.
pub fn ensure_track_thumb(home: &Path, video_id: &str) -> Option<Vec<u8>> {
    let thumbs_dir = home.join("cache").join("thumbs");
    let path = thumbs_dir.join(format!("{}.jpg", sanitize_name(video_id)));
    if path.is_file() {
        return fs::read(&path).ok();
    }
    let _ = fs::create_dir_all(&thumbs_dir);
    for variant in ["maxresdefault.jpg", "hqdefault.jpg", "mqdefault.jpg", "default.jpg"] {
        let url = format!("https://i.ytimg.com/vi/{video_id}/{variant}");
        if download_image_to(&url, &path) {
            return fs::read(&path).ok();
        }
    }
    None
}

fn cache_playlist_images(
    home: &Path,
    playlist_name: &str,
    playlist_url: &str,
    avatar_hint: &str,
    cover_hint: &str,
    track_cache: &mut TrackCache,
) {
    let safe = sanitize_name(playlist_name);
    let mut avatar_url = avatar_hint.to_string();

    if (avatar_url.is_empty() || track_cache.owner_url.is_empty())
        && (playlist_url.contains("youtube.com") || playlist_url.contains("youtu.be"))
    {
        let normalized = normalize_playlist_url(playlist_url);
        if let Ok(out) = tools::hidden_command(tools::curl_bin())
            .args([
                "-sSL",
                "--max-time",
                "12",
                "-H",
                "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0",
                &normalized,
            ])
            .output()
        {
            if out.status.success() {
                let html = String::from_utf8_lossy(&out.stdout);
                if let Some(init) = extract_var_json_object(&html, "var ytInitialData = ") {
                    if let Some(meta) = init
                        .get("header")
                        .and_then(|h| h.get("pageHeaderRenderer"))
                        .and_then(|p| p.get("content"))
                        .and_then(|c| c.get("pageHeaderViewModel"))
                        .and_then(|m| m.get("metadata"))
                    {
                        let meta_str = meta.to_string();
                        if avatar_url.is_empty() {
                            if let Some(u) = extract_first_yt3_url(&meta_str) {
                                avatar_url = u.replace("=s48-", "=s96-");
                            }
                        }
                        if track_cache.owner_url.is_empty() {
                            if let Some(rel) = extract_first_channel_rel_url(&meta_str) {
                                track_cache.owner_url = format!("https://www.youtube.com{rel}");
                            }
                        }
                    }
                }
            }
        }
    }

    let avatar_key = avatar_cache_key(&track_cache.owner_url, &track_cache.owner_name, playlist_name);
    let avatar_rel = format!("avatars/{avatar_key}.jpg");
    let avatar_abs = home.join("cache").join(&avatar_rel);
    if avatar_abs.is_file() || (!avatar_url.is_empty() && download_image_to(&avatar_url, &avatar_abs)) {
        track_cache.avatar_file = avatar_rel;
    }

    if !cover_hint.is_empty() {
        let rel = format!("covers/{safe}.jpg");
        let abs = home.join("cache").join(&rel);
        if abs.is_file() || download_image_to(cover_hint, &abs) {
            track_cache.cover_file = rel;
        }
    }
}

fn avatar_cache_key(owner_url: &str, owner_name: &str, playlist_name: &str) -> String {
    let name_trimmed = owner_name.trim();
    if !name_trimmed.is_empty() {
        return sanitize_name(name_trimmed);
    }

    let without_scheme = owner_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(owner_url);
    let url_path = without_scheme
        .find('/')
        .map(|i| &without_scheme[i..])
        .unwrap_or("");
    let raw = url_path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(playlist_name);
    sanitize_name(raw)
}

fn download_image_to(url: &str, dest: &Path) -> bool {
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ok = tools::hidden_command(tools::curl_bin())
        .args(["-sSLf", "--max-time", "12", "-o", &dest.to_string_lossy(), url])
        .output()
        .is_ok_and(|o| {
            o.status.success()
                && dest.is_file()
                && fs::metadata(dest).map(|m| m.len() > 100).unwrap_or(false)
        });
    if !ok {
        let _ = fs::remove_file(dest);
    }
    ok
}

fn pick_playlist_thumb_url(thumbs: Option<&Value>) -> String {
    let Some(arr) = thumbs.and_then(Value::as_array) else {
        return String::new();
    };
    let candidate = arr
        .iter()
        .filter(|t| t.get("id").and_then(Value::as_str) != Some("avatar_uncropped"))
        .find(|t| t.get("width").and_then(Value::as_u64).unwrap_or(0) >= 180)
        .or_else(|| {
            arr.iter()
                .find(|t| t.get("id").and_then(Value::as_str) != Some("avatar_uncropped"))
        });
    candidate
        .and_then(|t| t.get("url").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

fn extract_var_json_object(html: &str, marker: &str) -> Option<Value> {
    let start = html.find(marker)? + marker.len();
    let slice = &html[start..];
    if !slice.starts_with('{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (idx, ch) in slice.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && in_str {
            esc = true;
            continue;
        }
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&slice[..=idx]).ok();
                }
            }
        }
    }
    None
}

fn extract_first_yt3_url(s: &str) -> Option<String> {
    for prefix in ["https://yt3.ggpht.com/", "https://yt3.googleusercontent.com/"] {
        if let Some(pos) = s.find(prefix) {
            let rest = &s[pos..];
            let end = rest.find('"').unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
    }
    None
}

fn extract_first_channel_rel_url(s: &str) -> Option<String> {
    for marker in ["\"/@", "\"/channel/"] {
        if let Some(pos) = s.find(marker) {
            let rest = &s[pos + 1..];
            let end = rest.find('"').unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
    }
    None
}

fn require_ytdlp(home: &Path, cfg: &Config) -> Result<PathBuf, String> {
    tools::find_binary(home, &cfg.ytdlp_path).ok_or_else(|| {
        format!(
            "yt-dlp not found. Run `ypm check` or place yt-dlp in {}.",
            home.join("tools").display()
        )
    })
}

fn find_ffmpeg_dir(home: &Path, cfg: &Config) -> Option<PathBuf> {
    tools::find_binary(home, &cfg.ffmpeg_path).and_then(|p| p.parent().map(Path::to_path_buf))
}

pub fn normalize_playlist_url(input: &str) -> String {
    let trimmed = input.trim();
    if let Some(id) = markdown::extract_playlist_id(trimmed) {
        return format!("https://www.youtube.com/playlist?list={id}");
    }
    trimmed.to_string()
}

fn choose_playlist_name(title: &str, id: &str) -> String {
    let trimmed = title.trim();
    if !trimmed.is_empty() {
        trimmed.to_string()
    } else if !id.is_empty() {
        id.to_string()
    } else {
        "Playlist".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_playlist_links_to_canonical_playlist_url() {
        assert_eq!(
            normalize_playlist_url("https://example.com/watch?v=test_vid_001&list=PL_TEST_01"),
            "https://www.youtube.com/playlist?list=PL_TEST_01"
        );
        assert_eq!(
            normalize_playlist_url("https://example.com/custom"),
            "https://example.com/custom"
        );
    }

    #[test]
    fn parses_ytdlp_json_and_keeps_private_entries() {
        let raw = r#"{
            "id": "PL_TEST_01",
            "title": "Sample Mix",
            "channel": "Sample Creator",
            "channel_url": "https://example.com/@sample",
            "entries": [
                {"id": "test_vid_001", "title": "First Track", "uploader": "Artist A", "channel_id": "UC_TEST_01", "duration": 185.4},
                {"id": "test_vid_002", "title": "[Private video]", "uploader": null},
                {"id": "test_vid_003", "title": null, "uploader": null},
                {"id": "test_vid_004", "title": "Second Track", "channel": "Artist B", "duration": 92.0}
            ]
        }"#;

        let parsed = parse_ytdlp_playlist_json(raw, "https://example.com/playlist?list=PL_TEST_01")
            .expect("should parse synthetic playlist JSON");
        assert_eq!(parsed.title, "Sample Mix");
        assert_eq!(parsed.owner_name, "Sample Creator");
        assert_eq!(parsed.tracks.len(), 4);
        assert_eq!(parsed.tracks[0].id, "test_vid_001");
        assert_eq!(parsed.tracks[1].title, "[Private video]");
        assert_eq!(parsed.tracks[2].title, "Private video");
        assert_eq!(parsed.tracks[3].uploader, "Artist B");
        assert_eq!(parsed.durations["test_vid_001"], Some(185));
        assert_eq!(parsed.channel_ids.get("test_vid_001").map(String::as_str), Some("UC_TEST_01"));
    }

    #[test]
    fn stops_cancellable_command_when_flag_is_set() {
        let cancel = AtomicBool::new(true);
        assert!(is_cancelled(Some(&cancel)));
        let cmd = tools::hidden_command("should-not-spawn-when-cancelled");
        let outcome = run_command_cancellable(cmd, Some(&cancel)).expect("cancelled before spawn");
        assert!(matches!(outcome, CmdOutcome::Cancelled));
    }

    #[test]
    fn validates_existing_md_file_for_connect() {
        let dir = std::env::temp_dir().join(format!("ypm_validate_md_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = config::load_or_create(&dir).expect("create temp cfg");

        let valid_md = dir.join("playlists").join("Sample Mix.md");
        fs::write(
            &valid_md,
            "# [Sample Mix](https://example.com/playlist?list=PL_TEST_01)\n\n## Alpha\n* [Song](https://youtu.be/test_vid_001)\n",
        )
        .unwrap();
        let (name, url, rel) =
            validate_existing_md_file(&dir, &cfg, &valid_md).expect("valid .md should pass");
        assert_eq!(name, "Sample Mix");
        assert_eq!(url, "https://www.youtube.com/playlist?list=PL_TEST_01");
        assert_eq!(rel, "Sample Mix.md");

        let bad_md = dir.join("playlists").join("NoHeaderUrl.md");
        fs::write(&bad_md, "# Just a heading without url\n").unwrap();
        assert!(validate_existing_md_file(&dir, &cfg, &bad_md).is_err());

        let wrong_ext = dir.join("playlists").join("notes.txt");
        fs::write(&wrong_ext, "# [X](https://example.com/playlist?list=PL_TEST_01)\n").unwrap();
        assert!(validate_existing_md_file(&dir, &cfg, &wrong_ext).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_when_linked_md_file_was_moved_or_renamed() {
        let dir = std::env::temp_dir().join(format!("ypm_missing_md_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = config::load_or_create(&dir).expect("create temp cfg");
        let pl = PlaylistConfig {
            name: "Sample Mix".to_string(),
            url: "https://example.com/playlist?list=PL_TEST_01".to_string(),
            md_file: "RenamedAway.md".to_string(),
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Both,
            number_files: true,
        };
        let remote = RemotePlaylist {
            id: "PL_TEST_01".to_string(),
            title: "Sample Mix".to_string(),
            owner_name: "Sample Creator".to_string(),
            owner_url: String::new(),
            avatar_url: String::new(),
            cover_url: String::new(),
            remote_count: Some(1),
            tracks: vec![RemoteTrack {
                id: "test_vid_001".to_string(),
                title: "First Track".to_string(),
                uploader: "Artist A".to_string(),
            }],
            durations: HashMap::new(),
            channel_ids: HashMap::new(),
        };

        let err = sync_with_remote(
            &dir,
            &cfg,
            &pl,
            Path::new("yt-dlp"),
            None,
            remote,
            DownloadPass::All,
            None,
            None,
        )
        .expect_err("missing linked .md should error instead of overwriting with Root-only doc");
        assert!(err.contains("Playlist file not found"));
        assert!(!config::resolve_playlist_md_path(&dir, &cfg, &pl).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prioritizes_unattempted_tracks_before_failed_tracks() {
        let md = "# [Mix](https://example.com/playlist?list=PL_TEST_01)\n\
                  * [Failed One](https://youtu.be/test_vid_fail)\n\
                  * [Fresh One](https://youtu.be/test_vid_new1)\n\
                  * [Unavailable](https://youtu.be/test_vid_priv)\n\
                  * [Fresh Two](https://youtu.be/test_vid_new2)\n";
        let doc = markdown::parse(md, "Mix", "https://example.com/playlist?list=PL_TEST_01");
        let mut manifest = Manifest::default();
        manifest
            .failed
            .insert("test_vid_fail".to_string(), "transient error".to_string());
        let tc = TrackCache {
            tracks: vec![cache::CachedTrack {
                id: "test_vid_priv".to_string(),
                unavailable: true,
                ..Default::default()
            }],
            ..Default::default()
        };

        let queue = build_download_queue(
            &doc,
            Path::new("downloads"),
            false,
            &manifest,
            &tc,
            &HashSet::new(),
            DownloadPass::All,
        );
        let ids: Vec<String> = queue.into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec!["test_vid_new1", "test_vid_new2", "test_vid_fail"]);

        let fresh_only: Vec<String> = build_download_queue(
            &doc,
            Path::new("downloads"),
            false,
            &manifest,
            &tc,
            &HashSet::new(),
            DownloadPass::FreshOnly,
        )
        .into_iter()
        .map(|t| t.id)
        .collect();
        assert_eq!(fresh_only, vec!["test_vid_new1", "test_vid_new2"]);

        let failed_only: Vec<String> = build_download_queue(
            &doc,
            Path::new("downloads"),
            false,
            &manifest,
            &tc,
            &HashSet::new(),
            DownloadPass::FailedOnly,
        )
        .into_iter()
        .map(|t| t.id)
        .collect();
        assert_eq!(failed_only, vec!["test_vid_fail"]);
    }

    #[test]
    fn discovers_unlisted_md_files_in_playlists_dir() {
        let dir = std::env::temp_dir().join(format!("ypm_discover_md_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = config::load_or_create(&dir).expect("create temp cfg");

        fs::write(
            dir.join("playlists").join("First Mix.md"),
            "# [First Mix](https://example.com/playlist?list=PL_TEST_A)\n\n* [Song A](https://youtu.be/test_vid_001)\n",
        )
        .unwrap();
        fs::write(
            dir.join("playlists").join("Second Mix.md"),
            "# [Second Mix](https://example.com/playlist?list=PL_TEST_B)\n\n* [Song B](https://youtu.be/test_vid_002)\n",
        )
        .unwrap();
        fs::write(
            dir.join("playlists").join("unrelated.md"),
            "# Notes without url\n",
        )
        .unwrap();
        drop(cfg);

        // Simulate deleted config.toml while .md files remain in playlists/.
        let _ = fs::remove_file(dir.join("config.toml"));
        let mut fresh = config::load_or_create(&dir).expect("recreate cfg");
        let found = discover_folder_playlists(&dir, &mut fresh);
        assert_eq!(found, vec!["First Mix", "Second Mix"]);
        assert_eq!(fresh.playlists.len(), 2);

        // Second pass should not duplicate already-discovered playlists.
        let again = discover_folder_playlists(&dir, &mut fresh);
        assert!(again.is_empty());

        let reloaded = config::load_or_create(&dir).expect("reload saved cfg");
        assert_eq!(reloaded.playlists.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn avatar_cache_key_prefers_owner_then_channel_url_then_playlist() {
        assert_eq!(
            avatar_cache_key("https://example.com/channel/UC_TEST_01", "Sample Creator", "Mix A"),
            "Sample Creator"
        );
        assert_eq!(
            avatar_cache_key("https://example.com/@sample_creator", "", "Mix A"),
            "@sample_creator"
        );
        assert_eq!(
            avatar_cache_key("https://example.com/channel/UC_TEST_01?si=x", "", "Mix A"),
            "UC_TEST_01"
        );
        assert_eq!(avatar_cache_key("", "", "Mix: One"), "Mix_ One");
    }

    #[test]
    fn clean_output_template_disambiguates_duplicate_titles_and_reads_embedded_id() {
        let dir = std::env::temp_dir().join(format!("ypm_clean_dl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut used = existing_playlist_stems(&dir);
        let first = build_clean_output_template(&dir, "Intro", 1, false, &mut used);
        let second = build_clean_output_template(&dir, "Intro", 2, false, &mut used);
        assert_eq!(first.file_name().unwrap().to_string_lossy(), "%(title).110B.%(ext)s");
        assert_eq!(second.file_name().unwrap().to_string_lossy(), "%(title).110B (2).%(ext)s");

        let fake_opus = dir.join("Sample Track.opus");
        fs::write(&fake_opus, b"OggS\0OpusTags\0PURL=https://www.youtube.com/watch?v=test_vid_01\0").unwrap();
        let scanned = scan_downloaded_files(&dir, &HashSet::new());
        assert_eq!(scanned.get("test_vid_01").map(String::as_str), Some("Sample Track.opus"));
        let mut known = HashSet::new();
        known.insert("Sample Track.opus".to_string());
        assert!(scan_downloaded_files(&dir, &known).is_empty());
        assert_eq!(find_downloaded_by_id(&dir, "test_vid_01").as_deref(), Some(fake_opus.as_path()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_playlist_data_clears_only_unshared_files_and_cache() {
        let dir = std::env::temp_dir().join(format!("ypm_del_pl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cfg = config::load_or_create(&dir).expect("create temp cfg");

        let pl_a = PlaylistConfig {
            name: "Mix A".to_string(),
            url: "https://example.com/playlist?list=PL_A".to_string(),
            md_file: String::new(),
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Both,
            number_files: false,
        };
        let pl_b = PlaylistConfig {
            name: "Mix B".to_string(),
            url: "https://example.com/playlist?list=PL_B".to_string(),
            md_file: String::new(),
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Both,
            number_files: false,
        };
        cfg.playlists = vec![pl_a, pl_b];
        config::save(&dir, &cfg).unwrap();

        let md_a = dir.join("playlists").join("Mix A.md");
        let md_b = dir.join("playlists").join("Mix B.md");
        fs::write(&md_a, "# [Mix A](https://example.com/playlist?list=PL_A)\n* [S1](https://youtu.be/vid_only_a)\n* [S2](https://youtu.be/vid_shared)\n").unwrap();
        fs::write(&md_b, "# [Mix B](https://example.com/playlist?list=PL_B)\n* [S2](https://youtu.be/vid_shared)\n").unwrap();

        fs::create_dir_all(dir.join("downloads").join("Mix A")).unwrap();
        fs::write(dir.join("downloads").join("Mix A").join("S1.opus"), b"audio").unwrap();
        fs::create_dir_all(dir.join("cache").join("avatars")).unwrap();
        fs::create_dir_all(dir.join("cache").join("covers")).unwrap();
        fs::create_dir_all(dir.join("cache").join("thumbs")).unwrap();
        fs::write(dir.join("cache").join("avatars").join("SharedCreator.jpg"), b"av").unwrap();
        fs::write(dir.join("cache").join("covers").join("Mix A.jpg"), b"cov").unwrap();
        fs::write(dir.join("cache").join("thumbs").join("vid_only_a.jpg"), b"t1").unwrap();
        fs::write(dir.join("cache").join("thumbs").join("vid_shared.jpg"), b"t2").unwrap();

        let tc_a = TrackCache {
            avatar_file: "avatars/SharedCreator.jpg".to_string(),
            cover_file: "covers/Mix A.jpg".to_string(),
            tracks: vec![
                cache::CachedTrack { id: "vid_only_a".to_string(), ..Default::default() },
                cache::CachedTrack { id: "vid_shared".to_string(), ..Default::default() },
            ],
            ..Default::default()
        };
        cache::save_track_cache(&dir, "Mix A", &tc_a).unwrap();

        let tc_b = TrackCache {
            avatar_file: "avatars/SharedCreator.jpg".to_string(),
            tracks: vec![
                cache::CachedTrack { id: "vid_shared".to_string(), ..Default::default() },
            ],
            ..Default::default()
        };
        cache::save_track_cache(&dir, "Mix B", &tc_b).unwrap();

        let mut manifest = Manifest::default();
        manifest.tracks.insert("vid_only_a".to_string(), "Mix A/S1.opus".to_string());
        manifest.tracks.insert("vid_shared".to_string(), "Mix B/S2.opus".to_string());
        manifest.failed.insert("vid_only_a".to_string(), "err".to_string());
        cache::save_manifest(&dir, &manifest).unwrap();

        delete_playlist_data(&dir, &mut cfg, 0, true).expect("delete Mix A");
        assert_eq!(cfg.playlists.len(), 1);
        assert_eq!(cfg.playlists[0].name, "Mix B");
        assert!(!md_a.exists());
        assert!(md_b.exists());
        assert!(!dir.join("downloads").join("Mix A").exists());
        assert!(!cache::track_cache_path(&dir, "Mix A").exists());
        assert!(!dir.join("cache").join("covers").join("Mix A.jpg").exists());
        assert!(dir.join("cache").join("avatars").join("SharedCreator.jpg").exists());
        assert!(!dir.join("cache").join("thumbs").join("vid_only_a.jpg").exists());
        assert!(dir.join("cache").join("thumbs").join("vid_shared.jpg").exists());

        let m_after = cache::load_manifest(&dir);
        assert!(!m_after.tracks.contains_key("vid_only_a"));
        assert!(!m_after.failed.contains_key("vid_only_a"));
        assert!(m_after.tracks.contains_key("vid_shared"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_global_dir_moves_only_managed_items() {
        let dir = std::env::temp_dir().join(format!("ypm_migrate_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cfg = config::load_or_create(&dir).expect("create temp cfg");

        let ext_md = dir.join("external_mix.md");
        fs::write(&ext_md, "# [Ext](https://example.com/playlist?list=PL_EXT)\n").unwrap();
        let managed_md = dir.join("playlists").join("Managed Mix.md");
        fs::write(&managed_md, "# [Managed Mix](https://example.com/playlist?list=PL_MAN)\n").unwrap();

        let custom_dl = dir.join("custom_downloads");
        fs::create_dir_all(&custom_dl).unwrap();
        fs::write(custom_dl.join("keep.opus"), b"audio").unwrap();
        let managed_dl = dir.join("downloads").join("Managed Mix");
        fs::create_dir_all(&managed_dl).unwrap();
        fs::write(managed_dl.join("song.opus"), b"audio").unwrap();

        cfg.playlists = vec![
            PlaylistConfig {
                name: "Managed Mix".to_string(),
                url: "https://example.com/playlist?list=PL_MAN".to_string(),
                md_file: String::new(),
                downloads_dir: String::new(),
                source_of_truth: config::SourceOfTruth::Both,
                number_files: false,
            },
            PlaylistConfig {
                name: "Ext Mix".to_string(),
                url: "https://example.com/playlist?list=PL_EXT".to_string(),
                md_file: ext_md.to_string_lossy().to_string(),
                downloads_dir: custom_dl.to_string_lossy().to_string(),
                source_of_truth: config::SourceOfTruth::Both,
                number_files: false,
            },
        ];
        config::save(&dir, &cfg).unwrap();

        let new_pl_dir = PathBuf::from("playlists_v2");
        migrate_global_dir(&dir, &mut cfg, MigrateKind::Playlists, new_pl_dir, true).unwrap();
        assert!(!managed_md.exists());
        assert!(dir.join("playlists_v2").join("Managed Mix.md").is_file());
        assert!(ext_md.is_file());

        let new_dl_dir = PathBuf::from("downloads_v2");
        migrate_global_dir(&dir, &mut cfg, MigrateKind::Downloads, new_dl_dir, true).unwrap();
        assert!(!managed_dl.exists());
        assert!(dir.join("downloads_v2").join("Managed Mix").join("song.opus").is_file());
        assert!(custom_dl.join("keep.opus").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_playlist_downloads_moves_whole_folder_and_resets_cleanly() {
        let dir = std::env::temp_dir().join(format!("ypm_migrate_pl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cfg = config::load_or_create(&dir).expect("create temp cfg");
        let default_dl = dir.join("downloads").join("Sample Mix");
        fs::create_dir_all(default_dl.join("sections")).unwrap();
        fs::write(default_dl.join("track_a.opus"), b"a").unwrap();
        fs::write(default_dl.join("sections").join("All.m3u8"), b"m3u8").unwrap();

        let parent_dir = dir.join("picked_parent");
        fs::create_dir_all(&parent_dir).unwrap();
        fs::write(parent_dir.join("notes.md"), b"keep").unwrap();
        let nested_target = parent_dir.join("Sample Mix");

        cfg.playlists = vec![PlaylistConfig {
            name: "Sample Mix".to_string(),
            url: "https://example.com/playlist?list=PL_SAMPLE".to_string(),
            md_file: String::new(),
            downloads_dir: String::new(),
            source_of_truth: config::SourceOfTruth::Both,
            number_files: false,
        }];
        config::save(&dir, &cfg).unwrap();

        // Moving into `<picked_parent>/Sample Mix` relocates the whole folder cleanly without touching sibling files.
        let msg = migrate_global_dir(
            &dir,
            &mut cfg,
            MigrateKind::PlaylistDownloads(0),
            nested_target.clone(),
            true,
        )
        .unwrap();
        assert!(msg.starts_with("Updated downloads folder for 'Sample Mix'"));
        assert!(!msg.contains("global"));
        assert!(!default_dl.exists());
        assert!(nested_target.join("track_a.opus").is_file());
        assert!(nested_target.join("sections").join("All.m3u8").is_file());
        assert!(parent_dir.join("notes.md").is_file());

        // Resetting moves the whole playlist folder back into the global downloads directory.
        let reset_msg = migrate_global_dir(
            &dir,
            &mut cfg,
            MigrateKind::PlaylistDownloads(0),
            PathBuf::new(),
            true,
        )
        .unwrap();
        assert!(reset_msg.starts_with("Reset downloads folder for 'Sample Mix'"));
        assert!(!reset_msg.contains("global"));
        assert!(!nested_target.exists());
        assert!(default_dl.join("track_a.opus").is_file());
        assert!(default_dl.join("sections").join("All.m3u8").is_file());
        assert!(parent_dir.join("notes.md").is_file());

        // Existing folder with the same playlist name cancels the move and leaves config untouched.
        fs::create_dir_all(&nested_target).unwrap();
        let err = migrate_global_dir(
            &dir,
            &mut cfg,
            MigrateKind::PlaylistDownloads(0),
            nested_target.clone(),
            true,
        )
        .unwrap_err();
        assert!(err.contains("already exists"));
        assert!(err.contains("cancelled"));
        assert!(cfg.playlists[0].downloads_dir.is_empty());
        assert!(default_dl.join("track_a.opus").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_lock_blocks_duplicate_and_releases_on_drop() {
        let dir = std::env::temp_dir().join(format!("ypm_sync_lock_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let guard = acquire_sync_lock(&dir).expect("first lock succeeds");
        let err = acquire_sync_lock(&dir)
            .err()
            .expect("second lock must fail while held");
        assert!(err.contains("already running"));
        drop(guard);

        let guard2 = acquire_sync_lock(&dir).expect("lock succeeds after drop");
        drop(guard2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_removes_failed_download_artifacts_but_keeps_audio() {
        let dir = std::env::temp_dir().join(format!("ypm_cleanup_art_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let tmpl = dir.join("Sample Track.%(ext)s");
        fs::write(dir.join("Sample Track.webp"), b"img").unwrap();
        fs::write(dir.join("Sample Track.jpg"), b"img").unwrap();
        fs::write(dir.join("Sample Track.webm.part"), b"part").unwrap();
        fs::write(dir.join("Sample Track.ytdl"), b"meta").unwrap();
        fs::write(dir.join("Sample Track.opus"), b"audio").unwrap();
        fs::write(dir.join("Other Track.webp"), b"other").unwrap();

        assert!(is_non_audio_file(&dir.join("Sample Track.webp")));
        assert!(is_non_audio_file(&dir.join("Sample Track.JPG")));
        assert!(is_non_audio_file(&dir.join("Sample Track.webm.part")));
        assert!(!is_non_audio_file(&dir.join("Sample Track.opus")));

        cleanup_failed_download_artifacts(&tmpl);
        assert!(!dir.join("Sample Track.webp").exists());
        assert!(!dir.join("Sample Track.jpg").exists());
        assert!(!dir.join("Sample Track.webm.part").exists());
        assert!(!dir.join("Sample Track.ytdl").exists());
        assert!(dir.join("Sample Track.opus").exists());
        assert!(dir.join("Other Track.webp").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_watch_id_handles_vorbis_length_and_decoy_description_links() {
        let mut buf = Vec::new();
        let desc = b"DESCRIPTION=see https://www.youtube.com/watch?v=decoy_vid01";
        buf.extend_from_slice(&(desc.len() as u32).to_le_bytes());
        buf.extend_from_slice(desc);
        let purl = b"PURL=https://www.youtube.com/watch?v=test_vid_01";
        buf.extend_from_slice(&(purl.len() as u32).to_le_bytes());
        buf.extend_from_slice(purl);
        // Next Vorbis comment has length 55 (0x37 == ASCII '7'), followed by NUL bytes.
        let next = b"DESCRIPTION=https://www.youtube.com/watch?v=test_vid_01";
        buf.extend_from_slice(&(next.len() as u32).to_le_bytes());
        buf.extend_from_slice(next);
        assert_eq!(extract_watch_id_from_bytes(&buf).as_deref(), Some("test_vid_01"));

        let raw = b"PURL=https://example.com/watch?v=test_vid_02&t=12s";
        assert_eq!(extract_watch_id_from_bytes(raw).as_deref(), Some("test_vid_02"));

        let unframed = b"https://example.com/watch?v=test_vid_037\0\0\0DESCRIPTION=";
        assert_eq!(extract_watch_id_from_bytes(unframed).as_deref(), Some("test_vid_03"));
    }
}
