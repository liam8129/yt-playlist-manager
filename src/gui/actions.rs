//! Track, playlist, editor, navigation, scroll, and settings mutation helpers.

use super::console::{push_err, push_highlight, push_log};
use super::highlight;
use super::persist::{self, SavedGuiState, StatusFilter};
use super::state::{
    AppState, ColorTarget, Message, NavPage, NavSnapshot, SettingsForm, TrackLayout, ViewMode,
};
use super::style;
use super::views_tracks;
use super::workers::{
    bg_task, load_workspace_data, read_cached_avatar, read_cached_image,
    spawn_cached_thumbs_decode, spawn_missing_thumbs,
};
use crate::cache;
use crate::config;
use crate::markdown;
use crate::sync;
use crate::tools;
use iced::widget::{Id, operation, text_editor};
use iced::Task;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) fn select_playlist_preserving_tab(state: &mut AppState, idx: usize) -> Task<Message> {
    if state.active_pl == idx {
        if state.page == NavPage::PlaylistDetail {
            return select_playlist_view(state, idx, None);
        }
        let kept_sec = state.active_section;
        let kept_status = state.active_status;
        let task = select_playlist_view(state, idx, kept_sec);
        state.active_status = if state.active_section.is_some() {
            None
        } else {
            kept_status
        };
        return task;
    }
    let (kept_sec, kept_status) = state
        .playlists
        .get(idx)
        .and_then(|p| state.pl_tabs.get(&p.name).copied())
        .unwrap_or((None, None));
    let task = select_playlist_view(state, idx, kept_sec);
    state.active_status = if state.active_section.is_some() {
        None
    } else {
        kept_status
    };
    task
}

pub(super) fn select_playlist_view(state: &mut AppState, idx: usize, sec: Option<usize>) -> Task<Message> {
    if state.active_pl != idx
        && let Some(prev_name) = state.playlists.get(state.active_pl).map(|p| p.name.clone())
    {
        state
            .pl_tabs
            .insert(prev_name, (state.active_section, state.active_status));
    }
    let valid_sec = sec.filter(|&s| {
        state
            .playlists
            .get(idx)
            .is_some_and(|p| s < p.doc.sections.len())
    });
    if state.page != NavPage::PlaylistDetail
        || state.active_pl != idx
        || state.active_section != valid_sec
    {
        push_nav_history(state);
    }
    state.page = NavPage::PlaylistDetail;
    state.active_pl = idx;
    state.active_section = valid_sec;
    state.active_status = None;
    state.tracks_scroll_y = 0.0;
    state.raw_scroll_y = 0.0;
    state.sections_scroll_y = 0.0;
    state.hovered_gap = None;
    state.hovered_status_track = None;
    state.hovered_grid_track = None;
    state.push_modal = None;
    state.context_menu = None;
    state.moving_track = None;
    state.query.clear();
    state.push_preview = None;
    state.gui_state_dirty = true;
    let md_task = refresh_active_file_missing(state);
    sync_raw_editor_if_visible(state);
    Task::batch([md_task, spawn_cached_thumbs_decode(state), spawn_missing_thumbs(state)])
}

pub(super) fn apply_move_track(
    state: &mut AppState,
    pl_idx: usize,
    src_sec: Option<usize>,
    src_idx: usize,
    dst_sec: Option<usize>,
    dst_idx: usize,
    title: &str,
) -> Task<Message> {
    let Some(pl) = state.playlists.get_mut(pl_idx) else {
        return Task::none();
    };
    if !markdown::move_track_at(&mut pl.doc, src_sec, src_idx, dst_sec, dst_idx) {
        return Task::none();
    }
    let pos_num = if src_sec == dst_sec && src_idx < dst_idx {
        dst_idx
    } else {
        dst_idx + 1
    };
    let log_task = persist_doc_change(
        state,
        pl_idx,
        0,
        format!("Moved '{title}' to position #{pos_num}"),
    );
    Task::batch([log_task, restore_tracks_scroll(state)])
}

pub(super) fn persist_doc_change(
    state: &mut AppState,
    pl_idx: usize,
    remote_delta: isize,
    log_msg: String,
) -> Task<Message> {
    let Some(pl) = state.playlists.get_mut(pl_idx) else {
        return Task::none();
    };
    if pl.file_missing || !pl.md_path.is_file() {
        return push_err(
            state,
            "Cannot edit playlist while its .md file is missing.",
        );
    }
    let prev_raw = pl.raw_md.clone();
    let serialized = markdown::serialize(&pl.doc);
    if let Some(parent) = pl.md_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::write(&pl.md_path, &serialized) {
        let path_str = pl.md_path.display().to_string();
        return push_err(state, format!("Failed writing {path_str}: {err}"));
    }
    if prev_raw != serialized {
        if state.doc_undo.len() >= 50 {
            state.doc_undo.remove(0);
        }
        state.doc_undo.push((pl_idx, prev_raw));
        state.doc_redo.clear();
    }
    pl.raw_md = serialized;
    if pl_idx == state.active_pl {
        state.push_preview = None;
    }
    if remote_delta != 0 {
        let mut tc = cache::load_track_cache(&state.home, &pl.name);
        if let Some(cnt) = tc.remote_count.as_mut() {
            *cnt = ((*cnt as isize) + remote_delta).max(0) as usize;
        }
        pl.remote_count = tc.remote_count;
        let _ = cache::save_track_cache(&state.home, &pl.name, &tc);
    }
    if pl_idx == state.active_pl {
        sync_raw_editor_if_visible(state);
    }
    push_log(state, log_msg)
}

pub(super) fn apply_visual_history(state: &mut AppState, redo: bool) -> Task<Message> {
    let entry = if redo {
        state.doc_redo.pop()
    } else {
        state.doc_undo.pop()
    };
    let Some((pl_idx, target_raw)) = entry else {
        return Task::none();
    };
    let Some(pl) = state.playlists.get_mut(pl_idx) else {
        return Task::none();
    };
    let current_raw = pl.raw_md.clone();
    if let Err(err) = fs::write(&pl.md_path, &target_raw) {
        if redo {
            state.doc_redo.push((pl_idx, target_raw));
        } else {
            state.doc_undo.push((pl_idx, target_raw));
        }
        let path_str = pl.md_path.display().to_string();
        return push_err(state, format!("Failed writing {path_str}: {err}"));
    }
    if redo {
        state.doc_undo.push((pl_idx, current_raw));
    } else {
        state.doc_redo.push((pl_idx, current_raw));
    }
    pl.doc = markdown::parse(&target_raw, &pl.name, &pl.url);
    pl.raw_md = target_raw;
    if pl_idx == state.active_pl {
        sync_raw_editor_if_visible(state);
    }
    push_log(
        state,
        if redo {
            "Redid visual playlist edit"
        } else {
            "Undid visual playlist edit"
        },
    )
}

pub fn collect_raw_matches(content: &text_editor::Content, query: &str) -> Vec<(usize, usize, usize)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (line_idx, line) in content.lines().enumerate() {
        for range in highlight::find_line_match_ranges(&line.text, &q) {
            out.push((line_idx, range.start, range.end));
        }
    }
    out
}

pub(super) fn clear_editor_selection(content: &mut text_editor::Content) {
    let cursor = content.cursor();
    if cursor.selection.is_some() {
        // Iced 0.14 `move_to` ignores `selection: None`, so nudge via `Action::Move` to actually clear selection.
        content.perform(text_editor::Action::Move(text_editor::Motion::Left));
        content.move_to(text_editor::Cursor {
            position: cursor.position,
            selection: None,
        });
    }
}

pub(super) fn refresh_raw_match_cache(state: &mut AppState) {
    let mut max_units = 0usize;
    for line in state.raw_editor.lines() {
        let units = line
            .text
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum::<usize>();
        max_units = max_units.max(units);
    }
    state.raw_max_units = max_units;
    if state.page != NavPage::PlaylistDetail
        || state.mode != ViewMode::Raw
        || state.query.trim().is_empty()
    {
        state.raw_match_count = 0;
        state.raw_active_match_line = None;
        return;
    }
    let matches = collect_raw_matches(&state.raw_editor, &state.query);
    state.raw_match_count = matches.len();
    state.raw_active_match_line = if matches.is_empty() {
        state.raw_match_idx = 0;
        None
    } else {
        let idx = state.raw_match_idx.min(matches.len() - 1);
        state.raw_match_idx = idx;
        Some(matches[idx].0)
    };
}

pub(super) fn sync_push_diff_editor(state: &mut AppState) {
    let is_read_only = state
        .cfg
        .playlists
        .get(state.active_pl)
        .is_some_and(|c| c.source_of_truth == config::SourceOfTruth::Remote);
    let text = state
        .push_modal
        .as_ref()
        .and_then(|m| m.preview.as_ref())
        .map(|pr| {
            let shown = if is_read_only {
                crate::push::invert_for_pull(pr)
            } else {
                pr.clone()
            };
            shown
                .diff_lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    state.push_diff_editor = text_editor::Content::with_text(&text);
    state.push_diff_rev = state.push_diff_rev.wrapping_add(1);
    state.push_diff_match_idx = 0;
}

pub(super) fn jump_editor_match(
    content: &mut text_editor::Content,
    scroll_id: &Id,
    match_idx: &mut usize,
    query: &str,
    step: isize,
) -> Task<Message> {
    let matches = collect_raw_matches(content, query);
    if matches.is_empty() {
        *match_idx = 0;
        clear_editor_selection(content);
        return Task::none();
    }
    let len = matches.len() as isize;
    let cur = ((*match_idx).min(matches.len() - 1)) as isize;
    let next_idx = (cur + step).rem_euclid(len) as usize;
    *match_idx = next_idx;
    let (line, start, end) = matches[next_idx];
    content.move_to(text_editor::Cursor {
        position: text_editor::Position { line, column: end },
        selection: Some(text_editor::Position { line, column: start }),
    });
    let y = (8.0 + line as f32 * 20.0 - 80.0).max(0.0);
    operation::scroll_to(
        scroll_id.clone(),
        iced::widget::scrollable::AbsoluteOffset {
            x: Some(0.0),
            y: Some(y),
        },
    )
}

pub(super) fn jump_raw_match(state: &mut AppState, step: isize) -> Task<Message> {
    let task = jump_editor_match(
        &mut state.raw_editor,
        &state.raw_scroll_id,
        &mut state.raw_match_idx,
        &state.query,
        step,
    );
    refresh_raw_match_cache(state);
    task
}

pub(super) fn jump_push_diff_match(state: &mut AppState, step: isize) -> Task<Message> {
    jump_editor_match(
        &mut state.push_diff_editor,
        &state.push_diff_scroll_id,
        &mut state.push_diff_match_idx,
        &state.query,
        step,
    )
}

/// Ensures the song list pane keeps at least 360px and always remains wider than Sections.
pub fn clamped_widths_for(window_w: f32, rail_w: f32, sections_w: f32) -> (f32, f32) {
    let min_rail = 165.0_f32;
    let min_sections = 195.0_f32;
    let min_songs = 360.0_f32;
    let dividers = 12.0_f32;

    let max_rail = (window_w - min_sections - min_songs - dividers).clamp(min_rail, 320.0);
    let rail = rail_w.clamp(min_rail, max_rail);

    let remaining = (window_w - rail - dividers).max(min_sections + min_songs);
    let max_sections = ((remaining - min_songs).min((remaining - 40.0) * 0.5))
        .clamp(min_sections, 420.0);
    let sections = sections_w.clamp(min_sections, max_sections);
    (rail, sections)
}

pub(super) fn refresh_active_file_missing(state: &mut AppState) -> Task<Message> {
    let pl_idx = state.active_pl;
    let Some(pl) = state.playlists.get_mut(pl_idx) else {
        state.active_md_stamp = None;
        return Task::none();
    };
    let meta = fs::metadata(&pl.md_path).ok().filter(|m| m.is_file());
    let exists = meta.is_some();
    if !exists && !pl.file_missing {
        let tc = cache::load_track_cache(&state.home, &pl.name);
        pl.file_missing = true;
        pl.doc = super::workers::doc_from_cache(&pl.name, &pl.url, &tc);
        pl.raw_md.clear();
        state.active_md_stamp = None;
        if state.mode == ViewMode::Raw {
            state.mode = ViewMode::Visual;
        }
        state.moving_track = None;
        state.drag_track = None;
        state.push_modal = None;
        state.add_song_modal = None;
        state.active_section = None;
        return Task::none();
    }
    let Some(meta) = meta else {
        state.active_md_stamp = None;
        return Task::none();
    };
    let stamp = (pl.md_path.clone(), meta.len(), meta.modified().ok());
    if pl.file_missing {
        let raw_md = fs::read_to_string(&pl.md_path).unwrap_or_default();
        pl.doc = markdown::parse(&raw_md, &pl.name, &pl.url);
        pl.raw_md = raw_md;
        pl.file_missing = false;
        state.active_md_stamp = Some(stamp);
        return Task::none();
    }
    if state.active_md_stamp.as_ref() == Some(&stamp) {
        return Task::none();
    }
    state.active_md_stamp = Some(stamp);
    if state.raw_dirty {
        return Task::none();
    }
    let Ok(orig_md) = fs::read_to_string(&pl.md_path) else {
        return Task::none();
    };
    if orig_md == pl.raw_md {
        return Task::none();
    }

    let pl_name = pl.name.clone();
    let pl_url = pl.url.clone();
    let md_path = pl.md_path.clone();
    let (text, missing_ids) = format_links_with_cache(&state.home, &pl_name, &orig_md);
    if text != orig_md && fs::write(&md_path, &text).is_ok() {
        if let Ok(new_meta) = fs::metadata(&md_path) {
            state.active_md_stamp = Some((md_path.clone(), new_meta.len(), new_meta.modified().ok()));
        }
    }
    pl.doc = markdown::parse(&text, &pl_name, &pl_url);
    pl.raw_md = text;
    let sec_count = pl.doc.sections.len();
    state.active_section = state.active_section.filter(|&i| i < sec_count);
    state.push_preview = None;
    if let Some(m) = &mut state.push_modal {
        m.preview = None;
    }
    if state.mode == ViewMode::Raw {
        sync_raw_editor_from_active(state);
    }
    sync_push_diff_editor(state);

    if missing_ids.is_empty() {
        return Task::none();
    }
    let log_task = push_highlight(
        state,
        format!(
            "Detected external edit in '{}'. Fetching metadata for {} new link(s)...",
            pl_name,
            missing_ids.len()
        ),
    );
    let fetch_task = spawn_raw_metadata_fetch(state, pl_idx, md_path, missing_ids);
    Task::batch([log_task, fetch_task])
}

fn format_links_with_cache(
    home: &Path,
    pl_name: &str,
    orig_text: &str,
) -> (String, Vec<String>) {
    let needs_ids = markdown::track_ids_needing_format(orig_text);
    if needs_ids.is_empty() {
        return (orig_text.to_string(), Vec::new());
    }
    let mut cached_meta: HashMap<String, (String, String)> = HashMap::new();
    let mut missing_ids = Vec::new();
    let tc = cache::load_track_cache(home, pl_name);
    for id in &needs_ids {
        if let Some(entry) = tc.find(id)
            && !markdown::needs_metadata(&entry.title, id)
            && !sync::is_unavailable_title(&entry.title)
        {
            cached_meta.insert(id.clone(), (entry.title.clone(), entry.uploader.clone()));
        } else {
            missing_ids.push(id.clone());
        }
    }
    let text = markdown::format_raw_track_lines(orig_text, &cached_meta);
    (text, missing_ids)
}

fn spawn_raw_metadata_fetch(
    state: &AppState,
    pl_idx: usize,
    md_path: PathBuf,
    missing_ids: Vec<String>,
) -> Task<Message> {
    let home = state.home.clone();
    let cfg = state.cfg.clone();
    bg_task(
        move || {
            let mut fetched = Vec::new();
            let mut errors = Vec::new();
            for id in missing_ids {
                match sync::fetch_single_track_info(&home, &cfg, &id) {
                    Ok((track, dur)) => {
                        let thumb = (!super::workers::uses_opus_thumbs())
                            .then(|| sync::ensure_track_thumb(&home, &id))
                            .flatten();
                        fetched.push((track, dur, thumb));
                    }
                    Err(err) => errors.push((id, err)),
                }
            }
            (fetched, errors)
        },
        move |(fetched, errors)| Message::RawMetadataFinished {
            pl_idx,
            md_path,
            fetched,
            errors,
        },
    )
}

pub(super) fn normalize_tool_setting(home: &Path, raw: &str, default_name: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default_name.to_string();
    }
    if let Some(auto) = tools::find_binary(home, default_name) {
        if Path::new(trimmed) == auto {
            return default_name.to_string();
        }
    }
    trimmed.to_string()
}

pub(super) fn save_raw_md(state: &mut AppState) -> Task<Message> {
    let pl_idx = state.active_pl;
    let Some((pl_name, pl_url, md_path, file_missing)) = state
        .playlists
        .get(pl_idx)
        .map(|pl| (pl.name.clone(), pl.url.clone(), pl.md_path.clone(), pl.file_missing))
    else {
        return Task::none();
    };
    if file_missing || !md_path.is_file() {
        return push_err(
            state,
            "Cannot save playlist while its .md file is missing.",
        );
    }
    let orig_text = state.raw_editor.text();
    let needs_count = markdown::track_ids_needing_format(&orig_text).len();
    let (text, missing_ids) = format_links_with_cache(&state.home, &pl_name, &orig_text);
    if let Some(parent) = md_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::write(&md_path, &text) {
        let path_str = md_path.display().to_string();
        return push_err(state, format!("Failed saving {path_str}: {err}"));
    }
    if let Ok(meta) = fs::metadata(&md_path) {
        state.active_md_stamp = Some((md_path.clone(), meta.len(), meta.modified().ok()));
    }
    let formatted_changed = text != orig_text;
    if let Some(pl) = state.playlists.get_mut(pl_idx) {
        pl.doc = markdown::parse(&text, &pl_name, &pl_url);
        pl.raw_md = text.clone();
    }
    if pl_idx == state.active_pl {
        state.push_preview = None;
    }
    if formatted_changed {
        sync_raw_editor_from_active(state);
    } else {
        state.raw_history.set_baseline(&text);
        state.raw_dirty = false;
    }

    let saved_path = md_path.display().to_string();
    if missing_ids.is_empty() {
        let msg = if formatted_changed {
            format!("Saved {saved_path} (formatted {needs_count} link(s)).")
        } else {
            format!("Saved {saved_path}")
        };
        return push_highlight(state, msg);
    }

    let count = missing_ids.len();
    let log_task = push_highlight(
        state,
        format!("Saved {saved_path}. Fetching metadata for {count} new link(s)..."),
    );
    let fetch_task = spawn_raw_metadata_fetch(state, pl_idx, md_path, missing_ids);
    Task::batch([log_task, fetch_task])
}

pub(super) fn normalize_setting_dir(home: &Path, raw: &str, default_rel: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::from(default_rel);
    }
    let candidate = PathBuf::from(trimmed);
    if candidate == home.join(default_rel) {
        PathBuf::from(default_rel)
    } else {
        candidate
    }
}

pub(super) fn missing_tools_from_report(report: &tools::ToolReport) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if report.ytdlp.is_none() {
        missing.push("yt-dlp");
    }
    if report.ffmpeg.is_none() {
        missing.push("ffmpeg");
    }
    if report.js_runtime.is_none() {
        missing.push("js runtime");
    }
    missing
}

pub(super) fn refresh_tool_state(state: &mut AppState) {
    refresh_tool_state_with(state, true);
}

pub(super) fn refresh_tool_state_with(state: &mut AppState, allow_auto_promote: bool) {
    state.tool_report = if state.dev_sandbox && state.dev_sandbox_hide_tools {
        let tools_dir = state.home.join("tools");
        let pick = |names: &[&str]| {
            names
                .iter()
                .map(|n| tools_dir.join(n))
                .find(|p| p.is_file())
        };
        tools::ToolReport {
            ytdlp: pick(&["yt-dlp.exe", "yt-dlp"]),
            ffmpeg: pick(&["ffmpeg.exe", "ffmpeg"]),
            firefox: None,
            js_runtime: pick(&["deno.exe", "deno"]).map(|p| ("deno", p)),
        }
    } else {
        tools::inspect_tools(&state.home, &state.cfg)
    };
    state.missing_tools = missing_tools_from_report(&state.tool_report);
    sync_cookie_browser_with_firefox(state, allow_auto_promote);
}

pub(super) fn sync_cookie_browser_with_firefox(state: &mut AppState, allow_auto_promote: bool) {
    let has_fx = state.tool_report.firefox.is_some();
    let cur = state.cfg.cookies_from_browser.trim();
    let want = if !has_fx {
        "auto"
    } else if allow_auto_promote && (cur.is_empty() || !cur.eq_ignore_ascii_case("firefox")) {
        "firefox"
    } else if !cur.eq_ignore_ascii_case("auto") && !cur.eq_ignore_ascii_case("firefox") {
        "firefox"
    } else {
        return;
    };

    if !cur.eq_ignore_ascii_case(want) {
        state.cfg.cookies_from_browser = want.to_string();
        state.settings.cookies_browser = want.to_string();
        let _ = config::save(&state.home, &state.cfg);
    }
}

pub(super) fn current_nav_snapshot(state: &AppState) -> NavSnapshot {
    NavSnapshot {
        page: state.page,
        active_pl: state.active_pl,
        active_section: state.active_section,
        active_status: state.active_status,
        mode: state.mode,
        track_layout: state.track_layout,
    }
}

pub(super) fn push_nav_history(state: &mut AppState) {
    let snap = current_nav_snapshot(state);
    if state.nav_back.last() != Some(&snap) {
        if state.nav_back.len() >= 64 {
            state.nav_back.remove(0);
        }
        state.nav_back.push(snap);
    }
    state.nav_forward.clear();
}

pub(super) fn apply_nav_snapshot(state: &mut AppState, snap: NavSnapshot) -> Task<Message> {
    let prev_pl = state.active_pl;
    state.page = if snap.page == NavPage::PlaylistDetail && state.playlists.is_empty() {
        NavPage::PlaylistsHome
    } else {
        snap.page
    };
    state.active_pl = snap.active_pl.min(state.playlists.len().saturating_sub(1));
    state.active_section = snap.active_section.filter(|&idx| {
        state
            .playlists
            .get(state.active_pl)
            .is_some_and(|p| idx < p.doc.sections.len())
    });
    state.active_status = if state.active_section.is_some() {
        None
    } else {
        snap.active_status
    };
    let prev_layout = state.track_layout;
    if state.active_pl == prev_pl && prev_layout != snap.track_layout {
        let show_reason = matches!(
            snap.active_status,
            Some(StatusFilter::Pending) | Some(StatusFilter::Deleted)
        );
        state.tracks_scroll_y =
            views_tracks::convert_tracks_scroll_y(state, prev_layout, snap.track_layout, show_reason);
    }
    state.mode = snap.mode;
    state.track_layout = snap.track_layout;
    state.hovered_gap = None;
    state.hovered_status_track = None;
    state.hovered_grid_track = None;
    state.push_modal = None;
    state.context_menu = None;
    state.moving_track = None;
    state.gui_state_dirty = true;
    if state.active_pl != prev_pl {
        let md_task = refresh_active_file_missing(state);
        sync_raw_editor_if_visible(state);
        Task::batch([md_task, spawn_cached_thumbs_decode(state), spawn_missing_thumbs(state)])
    } else {
        if state.mode == ViewMode::Raw && !state.raw_dirty {
            sync_raw_editor_from_active(state);
        }
        restore_scroll_tasks(state)
    }
}

pub(super) fn snapshot_gui_state(state: &AppState) -> SavedGuiState {
    let page = match state.page {
        NavPage::PlaylistsHome => "PlaylistsHome",
        NavPage::PlaylistDetail => "PlaylistDetail",
        NavPage::AddPlaylist => "AddPlaylist",
        NavPage::Push => "PlaylistsHome",
        NavPage::Settings => "Settings",
    }
    .to_string();
    SavedGuiState {
        page,
        active_playlist: state.playlists.get(state.active_pl).map(|p| p.name.clone()),
        active_section: state.active_section,
        active_status: state.active_status,
        mode: match state.mode {
            ViewMode::Visual => "Visual".to_string(),
            ViewMode::Raw => "Raw".to_string(),
        },
        track_layout: match state.track_layout {
            TrackLayout::List => "List".to_string(),
            TrackLayout::Grid => "Grid".to_string(),
        },
        query: state.query.clone(),
        sections_open: state.sections_open,
        tools_open: state.tools_open,
        console_open: Some(state.console_open),
        console_window_open: state.console_window.is_some(),
        rail_width: state.rail_width,
        sections_width: state.sections_width,
        console_height: state.console_height,
        window_width: state.main_restored_size.0,
        window_height: state.main_restored_size.1,
        tracks_scroll_y: state.tracks_scroll_y,
        raw_scroll_y: state.raw_scroll_y,
        sections_scroll_y: state.sections_scroll_y,
        home_scroll_y: state.home_scroll_y,
        settings_scroll_y: state.settings_scroll_y,
        deps_prompt_dismissed: state.deps_prompt_dismissed,
    }
}

pub(super) fn flush_gui_state(state: &mut AppState) {
    let snap = snapshot_gui_state(state);
    let _ = persist::save(&state.home, &snap);
    state.gui_state_dirty = false;
    state.last_gui_save_at = Instant::now();
}

pub(super) fn restore_scroll_tasks(state: &AppState) -> Task<Message> {
    let mut tasks = Vec::new();
    let push_if = |tasks: &mut Vec<Task<Message>>, id: &Id, y: f32| {
        if y > 0.0 {
            tasks.push(operation::scroll_to(
                id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(y),
                },
            ));
        }
    };
    match state.page {
        NavPage::PlaylistsHome => push_if(&mut tasks, &state.home_scroll_id, state.home_scroll_y),
        NavPage::PlaylistDetail => {
            push_if(&mut tasks, &state.sections_scroll_id, state.sections_scroll_y);
            match state.mode {
                ViewMode::Visual => {
                    push_if(&mut tasks, &state.tracks_scroll_id, state.tracks_scroll_y);
                }
                ViewMode::Raw => {
                    push_if(&mut tasks, &state.raw_scroll_id, state.raw_scroll_y);
                }
            }
        }
        NavPage::Settings => push_if(&mut tasks, &state.settings_scroll_id, state.settings_scroll_y),
        _ => {}
    }
    Task::batch(tasks)
}

pub(super) fn restore_tracks_scroll(state: &AppState) -> Task<Message> {
    if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Visual {
        operation::scroll_to(
            state.tracks_scroll_id.clone(),
            iced::widget::scrollable::AbsoluteOffset {
                x: Some(0.0),
                y: Some(state.tracks_scroll_y),
            },
        )
    } else {
        Task::none()
    }
}

pub(super) fn clean_failure_reason(raw: &str) -> String {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let chosen = lines
        .iter()
        .copied()
        .find(|l| {
            let s = l.strip_prefix("yt-dlp failed:").unwrap_or(l).trim();
            s.starts_with("ERROR:")
        })
        .or_else(|| lines.first().copied())
        .unwrap_or("");

    let mut s = chosen.strip_prefix("yt-dlp failed:").unwrap_or(chosen).trim();
    for prefix in ["ERROR:", "WARNING:"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
        }
    }
    if s.starts_with('[') {
        if let Some(end) = s.find(']') {
            s = s[end + 1..].trim_start_matches(':').trim();
        }
    }
    if let Some((first, rest)) = s.split_once(": ") {
        let id_part = first.trim();
        if !id_part.is_empty() && !id_part.contains(' ') && id_part.len() <= 20 {
            s = rest.trim();
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn is_md_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

pub(super) fn apply_connect_md_path(state: &mut AppState, chosen: &Path) {
    match sync::validate_existing_md_file(&state.home, &state.cfg, chosen) {
        Ok(_) => {
            state.connect_url = chosen.display().to_string();
            state.connect_error = None;
        }
        Err(err) => {
            state.connect_error = Some(err);
        }
    }
}

pub(super) fn color_target_current(state: &AppState, target: ColorTarget) -> iced::Color {
    let base = style::palette(state.settings.light_mode);
    match target {
        ColorTarget::Bg => style::parse_hex_color(&state.settings.bg_color).unwrap_or(base.main_bg),
        ColorTarget::Surface => {
            style::parse_hex_color(&state.settings.surface_color).unwrap_or(base.tray_bg)
        }
        ColorTarget::Accent => {
            style::parse_hex_color(&state.settings.accent_color).unwrap_or(base.maroon)
        }
    }
}

pub(super) fn set_color_target_hex(state: &mut AppState, target: ColorTarget, hex: String) -> Task<Message> {
    match target {
        ColorTarget::Bg => state.settings.bg_color = hex,
        ColorTarget::Surface => state.settings.surface_color = hex,
        ColorTarget::Accent => state.settings.accent_color = hex,
    }
    persist_settings(state, false)
}

pub(super) fn update_color_setting(raw: &str, dest: &mut String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        dest.clear();
    } else if style::parse_hex_color(trimmed).is_some() {
        let bare = trimmed.strip_prefix('#').unwrap_or(trimmed);
        *dest = format!("#{}", bare.to_ascii_uppercase());
    }
}

pub(super) fn persist_settings(state: &mut AppState, reload_dirs: bool) -> Task<Message> {
    if let Ok(mins) = state.settings.sync_interval.trim().parse::<u64>() {
        let clamped = mins.max(config::MIN_SYNC_INTERVAL_MINUTES);
        state.settings.sync_interval = clamped.to_string();
        if state.cfg.sync_interval_minutes != clamped {
            state.cfg.sync_interval_minutes = clamped;
            state.next_sync_at = Instant::now() + Duration::from_secs(clamped * 60);
        }
    }
    state.cfg.ytdlp_path = normalize_tool_setting(&state.home, &state.settings.ytdlp_path, "yt-dlp");
    state.cfg.ffmpeg_path =
        normalize_tool_setting(&state.home, &state.settings.ffmpeg_path, "ffmpeg");
    let js_trimmed = state.settings.js_runtime_path.trim().trim_matches('"');
    state.cfg.js_runtime_path = if js_trimmed.is_empty() || js_trimmed.eq_ignore_ascii_case("auto") {
        String::new()
    } else {
        js_trimmed.to_string()
    };
    state.cfg.cookies_from_browser = state.settings.cookies_browser.trim().to_string();
    state.cfg.archive_mode = state.settings.archive_mode;
    state.cfg.download_concurrency = state.settings.download_concurrency.max(1);

    state.gui_cfg.light_mode = state.settings.light_mode;
    state.gui_cfg.show_pane_borders = state.settings.show_pane_borders;
    state.gui_cfg.show_status_circles = state.settings.show_status_circles;
    state.gui_cfg.show_playlist_owner = state.settings.show_playlist_owner;
    state.gui_cfg.thumb_quality = state.settings.thumb_quality.clone();
    state.gui_cfg.close_to_tray = state.settings.close_to_tray;
    state.gui_cfg.console_mode = state.settings.console_mode.clone();
    update_color_setting(&state.settings.bg_color, &mut state.gui_cfg.bg_color);
    update_color_setting(&state.settings.surface_color, &mut state.gui_cfg.surface_color);
    update_color_setting(&state.settings.accent_color, &mut state.gui_cfg.accent_color);
    state.gui_cfg.active_preset = state.selected_preset.clone();

    if let Err(err) = config::save(&state.home, &state.cfg) {
        return push_err(state, format!("Settings error: {err}"));
    }
    if let Err(err) = persist::save_gui_config(&state.home, &state.gui_cfg) {
        return push_err(state, format!("GUI settings error: {err}"));
    }
    refresh_tool_state_with(state, false);
    if reload_dirs {
        let _ = sync::discover_folder_playlists(&state.home, &mut state.cfg);
        let (playlists, downloaded_ids) = load_workspace_data(&state.home, &state.cfg);
        state.playlists = playlists;
        state.downloaded_ids = downloaded_ids;
        if state.active_pl >= state.playlists.len() {
            state.active_pl = 0;
        }
        sync_raw_editor_if_visible(state);
        return spawn_cached_thumbs_decode(state);
    }
    Task::none()
}

pub(super) fn reload_all(state: &mut AppState) {
    let prev_name = state.playlists.get(state.active_pl).map(|p| p.name.clone());
    state.gui_cfg = persist::load_gui_config(&state.home);
    if let Ok(fresh) = config::load_or_create(&state.home) {
        state.cfg = fresh;
        let _ = sync::discover_folder_playlists(&state.home, &mut state.cfg);
        state.settings = SettingsForm::from_config(&state.home, &state.cfg, &state.gui_cfg);
    }
    refresh_tool_state(state);
    let (playlists, downloaded_ids) = load_workspace_data(&state.home, &state.cfg);
    state.playlists = playlists;
    state.downloaded_ids = downloaded_ids;
    state.active_pl = prev_name
        .as_deref()
        .and_then(|name| state.playlists.iter().position(|p| p.name == name))
        .unwrap_or(state.active_pl)
        .min(state.playlists.len().saturating_sub(1));
}

pub(super) fn reload_playlist_meta(state: &mut AppState) {
    for pl in &mut state.playlists {
        let tc = cache::load_track_cache(&state.home, &pl.name);
        let is_local = state
            .cfg
            .playlists
            .iter()
            .find(|p| p.name == pl.name)
            .is_some_and(|p| p.source_of_truth == config::SourceOfTruth::Local);
        pl.display_title = if !is_local && !tc.title.trim().is_empty() {
            tc.title.trim().to_string()
        } else {
            pl.name.clone()
        };
        pl.owner_name = tc.owner_name;
        pl.owner_url = tc.owner_url;
        pl.remote_count = tc.remote_count;
        pl.avatar_handle = read_cached_avatar(&state.home, &tc.avatar_file, 64);
        let (cover_h, cover_sz) = read_cached_image(&state.home, &tc.cover_file, (320, 180));
        pl.cover_handle = cover_h;
        pl.cover_size = cover_sz;
    }
}

pub(super) fn sync_raw_editor_from_active(state: &mut AppState) {
    let raw = state
        .playlists
        .get(state.active_pl)
        .map(|p| p.raw_md.as_str())
        .unwrap_or("");
    state.raw_editor = text_editor::Content::with_text(raw);
    state.raw_history.reset(raw);
    state.raw_dirty = false;
    state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
    refresh_raw_match_cache(state);
}

pub(super) fn sync_raw_editor_if_visible(state: &mut AppState) {
    if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
        sync_raw_editor_from_active(state);
    } else {
        state.raw_editor = text_editor::Content::new();
        state.raw_history.reset("");
        state.raw_dirty = false;
        state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
        state.raw_match_count = 0;
        state.raw_active_match_line = None;
        state.raw_max_units = 0;
    }
}
