//! Background loaders, thumbnail decoding, sync/update task launchers, and font lookup.

use super::actions::clean_failure_reason;
use super::console::push_log;
use super::state::{AppState, LoadedPlaylist, Message, NavPage};
use crate::cache;
use crate::config::{self, Config, sanitize_name};
use crate::daemon;
use crate::markdown;
use crate::push;
use crate::sync;
use iced::widget::image;
use iced::{Font, Task};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn trigger_daemon_sync(
    state: &mut AppState,
    target: Option<String>,
    force: bool,
) -> Task<Message> {
    if !state.daemon_alive {
        return push_log(
            state,
            "Daemon is not running. Start it to pull.",
        );
    }
    if !state.daemon_running {
        return push_log(
            state,
            "Daemon is paused. Resume it to pull.",
        );
    }
    let is_syncing = state.daemon_next_sync_epoch.is_none();
    if is_syncing && !force {
        return push_log(
            state,
            "Wait for the current sync to finish (or use `sync --force`).",
        );
    }
    let ok = if force {
        daemon::force_sync_target(&state.home, target.as_deref())
    } else {
        daemon::trigger_sync_target(&state.home, target.as_deref())
    };
    if !ok {
        return push_log(
            state,
            "Could not reach daemon. Try restarting it.",
        );
    }
    let label = target.unwrap_or_else(|| "all playlists".to_string());
    let msg = if force && is_syncing {
        format!("Force pulling {label} (cancelling current pull)...")
    } else {
        format!("Pulling {label}...")
    };
    push_log(state, msg)
}

pub(super) fn doc_from_cache(name: &str, url: &str, tc: &cache::TrackCache) -> markdown::PlaylistDoc {
    let root_tracks = tc
        .tracks
        .iter()
        .map(|t| markdown::Track {
            id: t.id.clone(),
            title: if t.title.trim().is_empty() {
                t.id.clone()
            } else {
                t.title.clone()
            },
            uploader: t.uploader.clone(),
        })
        .collect();
    markdown::PlaylistDoc {
        title: if tc.title.trim().is_empty() {
            name.to_string()
        } else {
            tc.title.clone()
        },
        url: url.to_string(),
        root_tracks,
        sections: Vec::new(),
    }
}

pub(super) fn snapshot_preview_for_active(state: &AppState) -> Option<push::PushPreview> {
    let pl = state.playlists.get(state.active_pl)?;
    if pl.cached_tracks.iter().all(|t| t.archived) {
        return None;
    }
    Some(push::preview_from_snapshot(
        &pl.name,
        &pl.cached_tracks,
        &pl.doc,
    ))
}

pub(super) fn start_push_preview(state: &mut AppState) -> Task<Message> {
    if state.updating_ytdlp || state.push_executing {
        return Task::none();
    }
    if state.dev_break_innertube {
        return Task::done(Message::PushPreviewFinished(Err(
            "InnerTube edit_playlist status=STATUS_FAILED (simulated by /dev innertube)"
                .to_string(),
        )));
    }
    let Some(target) = state.playlists.get(state.active_pl).map(|p| p.name.clone()) else {
        return Task::none();
    };
    let scroll = push_log(state, format!("Checking remote diff for '{target}'..."));
    let home = state.home.clone();
    let cfg = state.cfg.clone();
    let work = bg_task(
        move || push::preview(&home, &cfg, &target),
        Message::PushPreviewFinished,
    );
    Task::batch([scroll, work])
}

pub(super) fn load_workspace_data(
    home: &Path,
    cfg: &Config,
) -> (Vec<LoadedPlaylist>, HashSet<String>) {
    let mut manifest = cache::load_manifest(home);
    let downloads_root = config::resolve_path(home, &cfg.downloads_dir);
    let mut downloaded_ids = HashSet::new();
    let mut known_rels = HashSet::new();
    for (id, rel) in &manifest.tracks {
        if downloads_root.join(rel).is_file() {
            downloaded_ids.insert(id.clone());
            known_rels.insert(rel.replace('\\', "/"));
        }
    }
    // Only probe untracked audio files on disk so already-manifested tracks aren't re-read every boot.
    let mut scanned = sync::scan_downloaded_files(&downloads_root, &known_rels);
    for pl in &cfg.playlists {
        if !pl.downloads_dir.trim().is_empty() {
            let custom_dir = config::resolve_playlist_downloads_dir(home, cfg, pl);
            if custom_dir.is_dir() && custom_dir != downloads_root {
                for (id, rel) in sync::scan_downloaded_files(&custom_dir, &known_rels) {
                    let abs = custom_dir.join(&rel).to_string_lossy().replace('\\', "/");
                    scanned.entry(id).or_insert(abs);
                }
            }
        }
    }
    let mut manifest_dirty = false;
    for (id, rel) in scanned {
        downloaded_ids.insert(id.clone());
        if !manifest.tracks.contains_key(&id) {
            manifest.tracks.insert(id.clone(), rel);
            manifest.failed.remove(&id);
            manifest_dirty = true;
        }
    }
    if manifest_dirty {
        let _ = cache::save_manifest(home, &manifest);
    }

    let mut playlists = Vec::new();
    for pl in &cfg.playlists {
        let md_path = config::resolve_playlist_md_path(home, cfg, pl);
        let file_missing = !md_path.is_file();
        let tc = cache::load_track_cache(home, &pl.name);
        let (raw_md, doc) = if file_missing {
            (String::new(), doc_from_cache(&pl.name, &pl.url, &tc))
        } else {
            let raw = fs::read_to_string(&md_path).unwrap_or_default();
            let parsed = markdown::parse(&raw, &pl.name, &pl.url);
            (raw, parsed)
        };
        let durations: HashMap<String, Option<u64>> = tc
            .tracks
            .iter()
            .map(|v| (v.id.clone(), v.duration))
            .collect();
        let uploaders: HashMap<String, String> = tc
            .tracks
            .iter()
            .filter(|v| !v.uploader.trim().is_empty())
            .map(|v| (v.id.clone(), v.uploader.clone()))
            .collect();
        let archived_ids: HashSet<String> = tc
            .tracks
            .iter()
            .filter(|v| v.archived)
            .map(|v| v.id.clone())
            .collect();
        let mut unavailable_ids: HashSet<String> = tc
            .tracks
            .iter()
            .filter(|v| v.unavailable)
            .map(|v| v.id.clone())
            .collect();
        let mut failed_reasons = HashMap::new();
        for (id, err) in &manifest.failed {
            if !downloaded_ids.contains(id) {
                if sync::is_unavailable_error(err) {
                    unavailable_ids.insert(id.clone());
                }
                let cleaned = clean_failure_reason(err);
                if !cleaned.is_empty() {
                    failed_reasons.insert(id.clone(), cleaned);
                }
            }
        }
        let cached_titles: HashMap<String, String> = tc
            .tracks
            .iter()
            .filter(|v| {
                !v.title.trim().is_empty() && !sync::is_unavailable_title(&v.title)
            })
            .map(|v| (v.id.clone(), v.title.clone()))
            .collect();

        let (cover_handle, cover_size) = read_cached_image(home, &tc.cover_file, (320, 180));
        playlists.push(LoadedPlaylist {
            name: pl.name.clone(),
            url: pl.url.clone(),
            md_path,
            file_missing,
            owner_name: tc.owner_name,
            owner_url: tc.owner_url,
            avatar_handle: read_cached_avatar(home, &tc.avatar_file, 64),
            cover_handle,
            cover_size,
            remote_count: tc.remote_count,
            doc,
            raw_md,
            durations,
            uploaders,
            archived_ids,
            unavailable_ids,
            cached_titles,
            failed_reasons,
            cached_tracks: tc.tracks,
        });
    }

    (playlists, downloaded_ids)
}

pub(super) fn spawn_cached_thumbs_decode(state: &mut AppState) -> Task<Message> {
    if state.thumbs_decoding {
        return Task::none();
    }
    const BATCH_LIMIT: usize = 24;

    let mut ordered_ids: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut push_candidate = |id: &str| {
        if !state.track_thumbs.contains_key(id)
            && !state.attempted_disk_thumbs.contains(id)
            && seen.insert(id.to_string())
        {
            ordered_ids.push(id.to_string());
        }
    };

    if state.page == NavPage::PlaylistsHome {
        // Home only needs 1 thumbnail per section card rather than full playlist backlogs.
        for pl in &state.playlists {
            for sec in &pl.doc.sections {
                if let Some(first) = sec.tracks.first() {
                    if !pl.unavailable_ids.contains(&first.id) {
                        push_candidate(&first.id);
                    }
                }
            }
        }
    } else if let Some(pl) = state.playlists.get(state.active_pl) {
        if let Some(sec_idx) = state.active_section {
            if let Some(sec) = pl.doc.sections.get(sec_idx) {
                for t in &sec.tracks {
                    if !pl.unavailable_ids.contains(&t.id) {
                        push_candidate(&t.id);
                    }
                }
            }
        }
        let all = pl.doc.all_tracks();
        // Prioritize tracks around the current scroll offset so visible cards paint first.
        let approx_start = ((state.tracks_scroll_y / 62.0) as usize).min(all.len());
        for t in all.iter().skip(approx_start).chain(all.iter().take(approx_start)) {
            if !pl.unavailable_ids.contains(&t.id) {
                push_candidate(&t.id);
            }
        }
    }

    if ordered_ids.is_empty() {
        return Task::none();
    }
    let more = ordered_ids.len() > BATCH_LIMIT;
    let batch_ids: Vec<String> = ordered_ids.into_iter().take(BATCH_LIMIT).collect();
    for id in &batch_ids {
        state.attempted_disk_thumbs.insert(id.clone());
    }
    state.thumbs_decoding = true;

    let pl_idx = state.active_pl;
    let home = state.home.clone();
    bg_task(
        move || {
            let mut decoded = Vec::new();
            for id in batch_ids {
                let path = home
                    .join("cache")
                    .join("thumbs")
                    .join(format!("{}.jpg", sanitize_name(&id)));
                if let Ok(bytes) = fs::read(&path) {
                    if let Some((w, h, rgba, needs_shrink)) = decode_track_rgba_ext(&bytes) {
                        if needs_shrink {
                            save_normalized_thumb_jpg(&path, w, h, &rgba);
                        }
                        decoded.push((id, w, h, rgba));
                    }
                }
            }
            (pl_idx, decoded, more)
        },
        |(pl_idx, items, more)| Message::CachedThumbsReady {
            pl_idx,
            items,
            more,
        },
    )
}

/// Detects YouTube 4:3 letterbox bars (`y < 12.5%` and `y > 87.5%`) using mean luma
/// inside the top/bottom bands (skipping the 6px JPEG seam) so pillarboxed 4:3 covers stay uncropped.
fn has_letterbox_bars(img: &::image::DynamicImage) -> bool {
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    let bar = (h / 8).saturating_sub(6);
    if w < 16 || bar < 4 {
        return false;
    }
    let strip_mean = |y_start: u32, y_end: u32| -> f32 {
        let mut sum = 0u64;
        let mut count = 0u64;
        for y in (y_start..y_end).step_by(2) {
            for x in (0..w).step_by(4) {
                let px = rgb.get_pixel(x, y);
                sum += px[0] as u64 + px[1] as u64 + px[2] as u64;
                count += 3;
            }
        }
        if count == 0 {
            255.0
        } else {
            sum as f32 / count as f32
        }
    };
    let top = strip_mean(0, bar);
    let bot = strip_mean(h - bar, h);
    let mid = strip_mean(h / 4, (h * 3) / 4);
    top < 8.0 && bot < 8.0 && mid > 12.0
}

fn save_normalized_thumb_jpg(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let Some(img) = ::image::RgbaImage::from_raw(w, h, rgba.to_vec()) else {
        return;
    };
    let rgb = ::image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut buf = Vec::with_capacity(8 * 1024);
    let mut enc = ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 88);
    if enc
        .encode(rgb.as_raw(), w, h, ::image::ExtendedColorType::Rgb8)
        .is_ok()
        && buf.len() > 100
    {
        let _ = fs::write(path, buf);
    }
}

/// Decodes track thumbnails to exact 16:9 (`240x135`):
/// crops 4:3 letterbox bars when present, or pads uncropped 4:3 covers with black bars
/// so `ContentFit::Cover` never chops off heads/text or leaves rounding slivers on 16:9 cards.
pub(super) fn decode_track_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    decode_track_rgba_ext(bytes).map(|(w, h, rgba, _)| (w, h, rgba))
}

fn decode_track_rgba_ext(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>, bool)> {
    const TARGET_W: u32 = 240;
    const TARGET_H: u32 = 135;

    let mut img = ::image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    // Fast path: already normalized on disk, skip resize and bar detection completely.
    if w == TARGET_W && h == TARGET_H {
        let rgba = img.to_rgba8();
        return Some((TARGET_W, TARGET_H, rgba.into_raw(), false));
    }
    let needs_shrink = w > TARGET_W || h > TARGET_H || (w >= 4 && h >= 4 && w * 3 == h * 4);
    if w >= 4 && h >= 4 && w * 3 == h * 4 {
        if has_letterbox_bars(&img) {
            let crop_h = (h * 3) / 4;
            let y = (h - crop_h) / 2;
            img = img.crop_imm(0, y, w, crop_h);
        } else {
            let scaled = img
                .resize(TARGET_W, TARGET_H, ::image::imageops::FilterType::Triangle)
                .to_rgba8();
            let (sw, sh) = (scaled.width(), scaled.height());
            let mut canvas = ::image::RgbaImage::from_pixel(
                TARGET_W,
                TARGET_H,
                ::image::Rgba([0, 0, 0, 255]),
            );
            let x_off = i64::from(TARGET_W.saturating_sub(sw) / 2);
            let y_off = i64::from(TARGET_H.saturating_sub(sh) / 2);
            ::image::imageops::overlay(&mut canvas, &scaled, x_off, y_off);
            return Some((TARGET_W, TARGET_H, canvas.into_raw(), true));
        }
    }
    if img.width() > TARGET_W || img.height() > TARGET_H {
        img = img.resize(TARGET_W, TARGET_H, ::image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw(), needs_shrink))
}

/// Decodes a cached avatar into a center-cropped square with an anti-aliased circle alpha mask
/// so avatars stay perfectly round on every renderer and row height.
pub(super) fn read_cached_avatar(home: &Path, rel: &str, size: u32) -> Option<image::Handle> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = fs::read(home.join("cache").join(trimmed)).ok()?;
    let img = ::image::load_from_memory(&bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let x0 = (w - side) / 2;
    let y0 = (h - side) / 2;
    let cropped = img.crop_imm(x0, y0, side, side);
    let resized = cropped
        .resize_exact(size, size, ::image::imageops::FilterType::CatmullRom)
        .to_rgba8();
    let (rw, rh) = (resized.width(), resized.height());
    let mut raw = resized.into_raw();
    let center = (size as f32 - 1.0) * 0.5;
    let radius = size as f32 * 0.5 - 0.5;
    for y in 0..rh {
        for x in 0..rw {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let coverage = (radius + 0.5 - dist).clamp(0.0, 1.0);
            let idx = ((y * rw + x) * 4 + 3) as usize;
            raw[idx] = (raw[idx] as f32 * coverage).round() as u8;
        }
    }
    Some(image::Handle::from_rgba(rw, rh, raw))
}

pub(super) fn read_cached_image(
    home: &Path,
    rel: &str,
    max_size: (u32, u32),
) -> (Option<image::Handle>, Option<(u32, u32)>) {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    let Ok(bytes) = fs::read(home.join("cache").join(trimmed)) else {
        return (None, None);
    };
    if let Ok(mut img) = ::image::load_from_memory(&bytes) {
        let dims = (img.width(), img.height());
        if img.width() > max_size.0 || img.height() > max_size.1 {
            img = img.resize(max_size.0, max_size.1, ::image::imageops::FilterType::CatmullRom);
        }
        let rgba = img.to_rgba8();
        return (
            Some(image::Handle::from_rgba(
                rgba.width(),
                rgba.height(),
                rgba.into_raw(),
            )),
            Some(dims),
        );
    }
    (Some(image::Handle::from_bytes(bytes)), None)
}

pub(super) fn bg_task<T, M>(
    work: impl FnOnce() -> T + Send + 'static,
    map: impl FnOnce(T) -> M + Send + 'static,
) -> Task<M>
where
    T: Send + 'static,
    M: Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    Task::perform(async move { rx.await }, move |res| {
        map(res.expect("worker thread dropped without sending"))
    })
}

pub(super) fn spawn_media_backfill(state: &mut AppState) -> Task<Message> {
    let cover_task = spawn_missing_covers(state);
    let thumb_task = spawn_missing_thumbs(state);
    Task::batch([cover_task, thumb_task])
}

pub(super) fn spawn_missing_covers(state: &mut AppState) -> Task<Message> {
    let missing: Vec<_> = state
        .cfg
        .playlists
        .iter()
        .enumerate()
        .filter(|(i, cfg_pl)| {
            !state.attempted_meta.contains(&cfg_pl.name)
                && state.playlists.get(*i).is_some_and(|p| {
                    p.cover_handle.is_none()
                        || p.avatar_handle.is_none()
                        || p.remote_count.is_none()
                        || p.owner_url.is_empty()
                })
        })
        .map(|(_, cfg_pl)| cfg_pl.clone())
        .collect();

    if missing.is_empty() {
        return Task::none();
    }
    for pl in &missing {
        state.attempted_meta.insert(pl.name.clone());
    }

    let home = state.home.clone();
    let cfg = state.cfg.clone();
    bg_task(
        move || {
            let mut any_ok = false;
            for pl in &missing {
                if sync::refresh_playlist_images(&home, &cfg, pl).is_ok() {
                    any_ok = true;
                }
            }
            any_ok
        },
        Message::CoversRefreshed,
    )
}

pub(super) fn spawn_missing_thumbs(state: &mut AppState) -> Task<Message> {
    if state.playlists.is_empty() {
        return Task::none();
    }
    let mut seen = HashSet::new();
    let mut missing_ids = Vec::with_capacity(6);
    let order = state
        .playlists
        .get(state.active_pl)
        .into_iter()
        .chain(
            state
                .playlists
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != state.active_pl)
                .map(|(_, pl)| pl),
        );
    'outer: for pl in order {
        for t in pl.doc.all_tracks() {
            let id = &t.id;
            if state.track_thumbs.contains_key(id)
                || state.attempted_thumbs.contains(id)
                || pl.unavailable_ids.contains(id)
                || !seen.insert(id.clone())
            {
                continue;
            }
            missing_ids.push(id.clone());
            if missing_ids.len() >= 6 {
                break 'outer;
            }
        }
    }

    if missing_ids.is_empty() {
        return Task::none();
    }
    for id in &missing_ids {
        state.attempted_thumbs.insert(id.clone());
    }

    let home = state.home.clone();
    bg_task(
        move || {
            let home_ref = &home;
            std::thread::scope(|s| {
                let handles: Vec<_> = missing_ids
                    .into_iter()
                    .map(|id| {
                        s.spawn(move || {
                            let bytes = sync::ensure_track_thumb(home_ref, &id)?;
                            if let Some((w, h, rgba, true)) = decode_track_rgba_ext(&bytes) {
                                let path = home_ref
                                    .join("cache")
                                    .join("thumbs")
                                    .join(format!("{}.jpg", sanitize_name(&id)));
                                save_normalized_thumb_jpg(&path, w, h, &rgba);
                            }
                            Some((id, bytes))
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok().flatten())
                    .collect()
            })
        },
        Message::ThumbsLoaded,
    )
}

pub(super) fn detect_consolas_font() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let Some(w) = std::env::var_os("WINDIR") else {
        return out;
    };
    let fonts_dir = PathBuf::from(w).join("Fonts");
    for name in ["consola.ttf", "consolab.ttf"] {
        if let Ok(bytes) = fs::read(fonts_dir.join(name)) {
            out.push(bytes);
        }
    }
    out
}

pub(super) fn detect_san_francisco_font() -> (Option<Vec<u8>>, Font) {
    if cfg!(target_os = "macos") {
        // macOS system font is already San Francisco
        return (None, Font::DEFAULT);
    }

    let mut dirs = Vec::new();
    if let Some(w) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(w).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft").join("Windows").join("Fonts"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        dirs.push(h.join(".local/share/fonts"));
        dirs.push(PathBuf::from("/usr/share/fonts"));
    }

    for dir in dirs {
        for name in [
            "SF-Pro-Text-Regular.otf",
            "SF-Pro-Display-Regular.otf",
            "SFProText-Regular.ttf",
            "SFProDisplay-Regular.ttf",
        ] {
            let p = dir.join(name);
            if let Ok(bytes) = fs::read(p) {
                return (Some(bytes), Font::with_name("SF Pro Text"));
            }
        }
    }

    (None, Font::DEFAULT)
}

