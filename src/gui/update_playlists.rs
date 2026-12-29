//! Navigation, playlist management, track actions, and raw editor message handlers.

use super::actions::*;
use super::console::*;
use super::persist::StatusFilter;
use super::raw_editor;
use super::state::*;
use super::style;
use super::views_tracks;
use super::workers::*;
use crate::cache;
use crate::config;
use crate::markdown;
use crate::sync;
use crate::tools;
use iced::widget::{image, operation};
use iced::Task;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

pub(super) fn handle_playlists(state: &mut AppState, msg: Message) -> Task<Message> {
    match msg {
        Message::SelectPage(page) => {
            if state.page != page {
                push_nav_history(state);
            }
            if page == NavPage::AddPlaylist
                && state.tool_report.ytdlp.is_some()
                && state.tool_report.ffmpeg.is_some()
            {
                state.deps_prompt_dismissed = true;
            }
            state.page = page;
            state.connect_error = None;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.hovered_grid_track = None;
            state.push_modal = None;
            state.context_menu = None;
            state.moving_track = None;
            state.gui_state_dirty = true;
            if page == NavPage::PlaylistDetail || page == NavPage::PlaylistsHome {
                return Task::batch([
                    restore_scroll_tasks(state),
                    spawn_cached_thumbs_decode(state),
                ]);
            }
            restore_scroll_tasks(state)
        }
        Message::SelectPlaylist(idx) => select_playlist_preserving_tab(state, idx),
        Message::SelectPlaylistSection(idx, sec_idx) => {
            select_playlist_view(state, idx, Some(sec_idx))
        }
        Message::PlaylistPressDown(idx, name) => {
            if state.playlist_context_menu.is_some()
                || state.delete_playlist_modal.is_some()
                || state.rebuild_playlist_modal.is_some()
            {
                return Task::none();
            }
            state.drag_playlist = Some(DragPlaylist {
                playlist_idx: idx,
                name,
                start: state.cursor_pos,
                active: false,
            });
            state.drag_playlist_target = None;
            Task::none()
        }
        Message::PlaylistGapHover(gap) => {
            if state.drag_playlist.as_ref().is_some_and(|d| d.active) {
                state.drag_playlist_target = gap;
            }
            Task::none()
        }
        Message::OpenPlaylistContextMenu(idx) => {
            if idx >= state.playlists.len() {
                return Task::none();
            }
            state.drag_playlist = None;
            state.drag_playlist_target = None;
            state.context_menu = None;
            state.moving_track = None;
            state.playlist_context_menu = Some(PlaylistContextMenu {
                playlist_idx: idx,
                x: state.cursor_pos.0,
                y: state.cursor_pos.1,
            });
            Task::none()
        }
        Message::ClosePlaylistContextMenu => {
            state.playlist_context_menu = None;
            Task::none()
        }
        Message::OpenDeletePlaylistModal => {
            let Some(menu) = state.playlist_context_menu.take() else {
                return Task::none();
            };
            let Some(cfg_pl) = state.cfg.playlists.get(menu.playlist_idx) else {
                return Task::none();
            };
            let md_path = config::resolve_playlist_md_path(&state.home, &state.cfg, cfg_pl);
            let md_exists = md_path.is_file();
            let dl_dir = config::resolve_playlist_downloads_dir(&state.home, &state.cfg, cfg_pl);
            let pl_dir = config::resolve_path(&state.home, &state.cfg.playlists_dir);
            let abs_md = fs::canonicalize(&md_path).unwrap_or_else(|_| md_path.clone());
            let abs_dir = fs::canonicalize(&pl_dir).unwrap_or(pl_dir);
            let inside = abs_md.parent() == Some(abs_dir.as_path());
            state.delete_playlist_modal = Some(DeletePlaylistModal {
                playlist_idx: menu.playlist_idx,
                name: cfg_pl.name.clone(),
                md_path: md_path.display().to_string(),
                md_exists,
                downloads_dir: dl_dir.display().to_string(),
                external_md: !inside,
                delete_external_md: false,
                error: None,
            });
            Task::none()
        }
        Message::CloseDeletePlaylistModal => {
            state.delete_playlist_modal = None;
            if !state
                .rebuild_playlist_modal
                .as_ref()
                .is_some_and(|m| m.rebuilding)
            {
                state.rebuild_playlist_modal = None;
            }
            state.migrate_paths_modal = None;
            Task::none()
        }
        Message::ToggleDeleteExternalMd(val) => {
            if let Some(m) = &mut state.delete_playlist_modal {
                m.delete_external_md = val;
            }
            Task::none()
        }
        Message::OpenRebuildPlaylistModal => {
            let idx = state.active_pl;
            let Some(pl) = state.cfg.playlists.get(idx) else {
                return Task::none();
            };
            let target_md = config::resolve_path(&state.home, &state.cfg.playlists_dir)
                .join(format!("{}.md", config::sanitize_name(&pl.name)));
            state.rebuild_playlist_modal = Some(RebuildPlaylistModal {
                playlist_idx: idx,
                name: pl.name.clone(),
                target_md_path: target_md.display().to_string(),
                rebuilding: false,
                error: None,
            });
            Task::none()
        }
        Message::CloseRebuildPlaylistModal => {
            if state
                .rebuild_playlist_modal
                .as_ref()
                .is_some_and(|m| m.rebuilding)
            {
                return Task::none();
            }
            state.rebuild_playlist_modal = None;
            Task::none()
        }
        Message::ConfirmRebuildPlaylist => {
            if state.busy || state.updating_ytdlp {
                if let Some(m) = &mut state.rebuild_playlist_modal {
                    m.error = Some(
                        "Wait for the current background job to finish before rebuilding."
                            .to_string(),
                    );
                }
                return Task::none();
            }
            let Some(modal) = &mut state.rebuild_playlist_modal else {
                return Task::none();
            };
            if modal.rebuilding {
                return Task::none();
            }
            modal.rebuilding = true;
            modal.error = None;
            let idx = modal.playlist_idx;
            let name = modal.name.clone();
            state.busy = true;
            let home = state.home.clone();
            let mut cfg = state.cfg.clone();
            let log = push_log(state, format!("Rebuilding '{name}' from YouTube..."));
            let work = bg_task(
                move || sync::rebuild_playlist_md(&home, &mut cfg, idx),
                Message::RebuildPlaylistFinished,
            );
            Task::batch([log, work])
        }
        Message::RebuildPlaylistFinished(res) => {
            state.busy = false;
            match res {
                Ok((pl, msg)) => {
                    state.rebuild_playlist_modal = None;
                    reload_all(state);
                    let target_url = sync::normalize_playlist_url(&pl.url);
                    let target_idx = state
                        .playlists
                        .iter()
                        .position(|p| sync::normalize_playlist_url(&p.url) == target_url)
                        .unwrap_or(state.active_pl);
                    let select = select_playlist_view(state, target_idx, None);
                    Task::batch([select, spawn_media_backfill(state), push_highlight(state, msg)])
                }
                Err(err) => {
                    if let Some(m) = &mut state.rebuild_playlist_modal {
                        m.rebuilding = false;
                        m.error = Some(err.clone());
                    }
                    push_err(state, format!("Rebuild error: {err}"))
                }
            }
        }
        Message::ConfirmDeletePlaylist => {
            let Some(modal) = state.delete_playlist_modal.take() else {
                return Task::none();
            };
            if state.busy {
                return push_log(state, "Wait for current background job before deleting a playlist.");
            }
            let delete_md = modal.md_exists && (!modal.external_md || modal.delete_external_md);
            match sync::delete_playlist_data(&state.home, &mut state.cfg, modal.playlist_idx, delete_md) {
                Ok(msg) => {
                    let was_active = state.active_pl == modal.playlist_idx;
                    state.push_preview = None;
                    state.push_modal = None;
                    state.context_menu = None;
                    state.moving_track = None;
                    reload_all(state);
                    if was_active || state.playlists.is_empty() {
                        state.active_pl = 0;
                        state.active_section = None;
                        state.active_status = None;
                        state.page = NavPage::PlaylistsHome;
                    }
                    sync_raw_editor_if_visible(state);
                    state.gui_state_dirty = true;
                    push_highlight(state, msg)
                }
                Err(err) => {
                    push_err(state, format!("Delete playlist error: {err}"))
                }
            }
        }
        Message::SelectSection(sec) => {
            if state.active_section != sec || state.active_status.is_some() {
                push_nav_history(state);
            }
            state.set_active_pl_settings_open(false);
            state.active_section = sec;
            state.active_status = None;
            state.tracks_scroll_y = 0.0;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.context_menu = None;
            state.gui_state_dirty = true;
            operation::scroll_to(
                state.tracks_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(0.0),
                },
            )
        }
        Message::SelectStatusFilter(filter) => {
            if state.active_status != Some(filter) || state.active_section.is_some() {
                push_nav_history(state);
            }
            state.set_active_pl_settings_open(false);
            state.active_status = Some(filter);
            state.active_section = None;
            state.tracks_scroll_y = 0.0;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.context_menu = None;
            state.gui_state_dirty = true;
            operation::scroll_to(
                state.tracks_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(0.0),
                },
            )
        }
        Message::NavBack => {
            let Some(prev) = state.nav_back.pop() else {
                return Task::none();
            };
            state.nav_forward.push(current_nav_snapshot(state));
            apply_nav_snapshot(state, prev)
        }
        Message::NavForward => {
            let Some(next) = state.nav_forward.pop() else {
                return Task::none();
            };
            state.nav_back.push(current_nav_snapshot(state));
            apply_nav_snapshot(state, next)
        }
        Message::FocusSearch => operation::focus(state.search_id.clone()),
        Message::TogglePlaylistSettings => {
            state.moving_track = None;
            state.push_modal = None;
            state.context_menu = None;
            let next = !state.is_active_pl_settings_open();
            state.set_active_pl_settings_open(next);
            if next {
                operation::scroll_to(
                    state.pl_settings_scroll_id.clone(),
                    iced::widget::scrollable::AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(0.0),
                    },
                )
            } else {
                Task::none()
            }
        }
        Message::SetMode(mode) => {
            if mode == ViewMode::Raw
                && state
                    .playlists
                    .get(state.active_pl)
                    .is_some_and(|p| p.file_missing || !p.md_path.is_file())
            {
                return Task::none();
            }
            if state.mode != mode {
                push_nav_history(state);
            }
            state.mode = mode;
            state.set_active_pl_settings_open(false);
            state.push_modal = None;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.hovered_grid_track = None;
            state.context_menu = None;
            state.moving_track = None;
            state.gui_state_dirty = true;
            if mode == ViewMode::Raw && !state.raw_dirty {
                sync_raw_editor_from_active(state);
            }
            restore_scroll_tasks(state)
        }
        Message::SetTrackLayout(layout) => {
            let prev_layout = state.track_layout;
            if prev_layout != layout || state.mode != ViewMode::Visual {
                push_nav_history(state);
            }
            if prev_layout != layout {
                let show_reason = matches!(
                    state.active_status,
                    Some(StatusFilter::Pending) | Some(StatusFilter::Deleted)
                );
                state.tracks_scroll_y =
                    views_tracks::convert_tracks_scroll_y(state, prev_layout, layout, show_reason);
            }
            state.mode = ViewMode::Visual;
            state.set_active_pl_settings_open(false);
            state.track_layout = layout;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.hovered_grid_track = None;
            state.context_menu = None;
            state.gui_state_dirty = true;
            operation::scroll_to(
                state.tracks_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(state.tracks_scroll_y),
                },
            )
        }
        Message::SearchChanged(q) => {
            state.query = q;
            state.raw_match_idx = 0;
            state.push_diff_match_idx = 0;
            state.hovered_gap = None;
            state.hovered_status_track = None;
            state.context_menu = None;
            state.gui_state_dirty = true;
            if state.push_modal.is_some() {
                if state.query.trim().is_empty() {
                    clear_editor_selection(&mut state.push_diff_editor);
                    Task::none()
                } else {
                    jump_push_diff_match(state, 0)
                }
            } else if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
                if state.query.trim().is_empty() {
                    clear_editor_selection(&mut state.raw_editor);
                    refresh_raw_match_cache(state);
                    Task::none()
                } else {
                    jump_raw_match(state, 0)
                }
            } else if state.page == NavPage::PlaylistDetail {
                state.tracks_scroll_y = 0.0;
                operation::scroll_to(
                    state.tracks_scroll_id.clone(),
                    iced::widget::scrollable::AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(0.0),
                    },
                )
            } else if state.page == NavPage::PlaylistsHome {
                state.home_scroll_y = 0.0;
                operation::scroll_to(
                    state.home_scroll_id.clone(),
                    iced::widget::scrollable::AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(0.0),
                    },
                )
            } else {
                Task::none()
            }
        }
        Message::RawSearchStep(step) => {
            if state.push_modal.is_some() {
                jump_push_diff_match(state, step)
            } else if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
                jump_raw_match(state, step)
            } else {
                Task::none()
            }
        }
        Message::HoverGap(gap) => {
            state.hovered_gap = gap;
            if state.drag_track.as_ref().is_some_and(|d| d.active) {
                state.drag_target = gap;
            }
            Task::none()
        }
        Message::HoverTrackStatus(id) => {
            state.hovered_status_track = id;
            Task::none()
        }
        Message::GridCardEnter(id) => {
            state.hovered_grid_track = Some(id);
            Task::none()
        }
        Message::GridCardExit(id) => {
            if state.hovered_grid_track.as_deref() == Some(id.as_str()) {
                state.hovered_grid_track = None;
            }
            Task::none()
        }
        Message::SidebarPlaylistEnter(idx) => {
            state.hovered_playlist = Some(idx);
            Task::none()
        }
        Message::SidebarPlaylistExit(idx) => {
            if state.hovered_playlist == Some(idx) {
                state.hovered_playlist = None;
            }
            Task::none()
        }
        Message::TrackPressDown(sec_idx, item_idx, title, url) => {
            state.context_menu = None;
            state.suppress_next_open = false;
            if state
                .playlists
                .get(state.active_pl)
                .is_some_and(|p| p.file_missing || !p.md_path.is_file())
            {
                return Task::none();
            }
            if state.moving_track.is_none() {
                state.drag_track = Some(DragTrack {
                    playlist_idx: state.active_pl,
                    section_idx: sec_idx,
                    item_idx,
                    title,
                    url,
                    start: state.cursor_pos,
                    active: false,
                });
                state.drag_target = None;
            }
            Task::none()
        }
        Message::OpenTrackContextMenu(sec_idx, item_idx, track_num, id, title, is_pending) => {
            state.drag_track = None;
            state.drag_target = None;
            state.context_menu = Some(TrackContextMenu {
                playlist_idx: state.active_pl,
                section_idx: sec_idx,
                item_idx,
                track_num,
                id,
                title,
                is_pending,
                x: state.cursor_pos.0,
                y: state.cursor_pos.1,
            });
            Task::none()
        }
        Message::CloseTrackContextMenu => {
            state.context_menu = None;
            Task::none()
        }
        Message::StartChangePosition => {
            if let Some(menu) = state.context_menu.take()
                && state
                    .playlists
                    .get(menu.playlist_idx)
                    .is_some_and(|p| !p.file_missing && p.md_path.is_file())
            {
                state.moving_track = Some(MovingTrack {
                    playlist_idx: menu.playlist_idx,
                    section_idx: menu.section_idx,
                    item_idx: menu.item_idx,
                    id: menu.id,
                    title: menu.title,
                });
            }
            restore_tracks_scroll(state)
        }
        Message::CancelChangePosition => {
            state.moving_track = None;
            restore_tracks_scroll(state)
        }
        Message::PlaceMovingTrack(dst_sec, dst_idx) => {
            let Some(moving) = state.moving_track.take() else {
                return Task::none();
            };
            apply_move_track(
                state,
                moving.playlist_idx,
                moving.section_idx,
                moving.item_idx,
                dst_sec,
                dst_idx,
                &moving.title,
            )
        }
        Message::QueueTrackForPushFromMenu => {
            let Some(menu) = state.context_menu.take() else {
                return Task::none();
            };
            let Some(pl) = state.playlists.get_mut(menu.playlist_idx) else {
                return Task::none();
            };
            let pl_name = pl.name.clone();
            let mut tc = cache::load_track_cache(&state.home, &pl_name);
            let entry = tc.ensure_mut(&menu.id);
            entry.archived = false;
            entry.unavailable = false;
            entry.on_remote = false;
            if let Err(err) = cache::save_track_cache(&state.home, &pl_name, &tc) {
                return push_err(state, format!("Failed saving track cache: {err}"));
            }
            pl.archived_ids.remove(&menu.id);
            pl.unavailable_ids.remove(&menu.id);
            pl.cached_tracks = tc.tracks;
            if menu.playlist_idx == state.active_pl {
                state.push_preview = None;
            }
            push_highlight(
                state,
                format!("Queued '{}' for push in '{pl_name}'.", menu.title),
            )
        }
        Message::RetryDownloadFromMenu => {
            let Some(menu) = state.context_menu.take() else {
                return Task::none();
            };
            if !state.daemon_alive {
                return push_log(
                    state,
                    "Daemon is not running. Start it to download tracks.",
                );
            }
            if !state.daemon_running {
                return push_log(
                    state,
                    "Daemon is paused. Resume it to download tracks.",
                );
            }
            if state.busy || state.updating_ytdlp {
                return push_log(state, "Wait for current background job before retrying download.");
            }
            let Some(cfg_pl) = state.cfg.playlists.get(menu.playlist_idx).cloned() else {
                return Task::none();
            };
            state.busy = true;
            let scroll = push_log_entry(
                state,
                LogLine {
                    text: format!("[{}] Downloading: {} ({})", cfg_pl.name, menu.title, menu.id),
                    kind: style::LogKind::Info,
                    track_id: Some(menu.id.clone()),
                },
            );
            let home = state.home.clone();
            let cfg = state.cfg.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            state.sync_cancel = Some(cancel.clone());
            let work = bg_task(
                move || {
                    sync::download_one_track(
                        &home,
                        &cfg,
                        &cfg_pl.name,
                        &menu.id,
                        &menu.title,
                        menu.track_num,
                        cfg_pl.number_files,
                        Some(&cancel),
                    )
                },
                Message::RetryDownloadFinished,
            );
            Task::batch([scroll, work])
        }
        Message::RetryDownloadFinished(res) => {
            state.busy = false;
            let was_cancelled = state
                .sync_cancel
                .take()
                .is_some_and(|c| c.load(Ordering::Relaxed));
            let res_task = match res {
                Ok(video_id) => {
                    reload_all(state);
                    mark_track_downloaded(state, &video_id);
                    push_log_entry(
                        state,
                        LogLine {
                            text: format!("Downloaded ({video_id})"),
                            kind: style::LogKind::Success,
                            track_id: Some(video_id),
                        },
                    )
                }
                Err(_) if was_cancelled => {
                    reload_all(state);
                    push_log(state, "Download paused")
                }
                Err(err) => {
                    reload_all(state);
                    push_err(state, err)
                }
            };
            if let Some(target) = state
                .pending_sync
                .take()
                .filter(|_| state.daemon_alive && state.daemon_running && !state.updating_ytdlp)
            {
                Task::batch([res_task, trigger_daemon_sync(state, target, false)])
            } else {
                res_task
            }
        }
        Message::DeleteTrackFromMenu => {
            let Some(menu) = state.context_menu.take() else {
                return Task::none();
            };
            let Some(pl) = state.playlists.get_mut(menu.playlist_idx) else {
                return Task::none();
            };
            if pl.file_missing || !pl.md_path.is_file() {
                return push_err(
                    state,
                    "Cannot delete songs while the playlist .md file is missing.",
                );
            }
            let Some(removed) = markdown::remove_track_at(&mut pl.doc, menu.section_idx, menu.item_idx) else {
                return Task::none();
            };
            if state.moving_track.as_ref().is_some_and(|m| m.id == removed.id) {
                state.moving_track = None;
            }
            persist_doc_change(
                state,
                menu.playlist_idx,
                -1,
                format!("Deleted '{}'", removed.title),
            )
        }
        Message::CancelInteractive => {
            if let Some(modal) = state.migrate_paths_modal.take() {
                match modal.kind {
                    crate::sync::MigrateKind::Downloads => {
                        state.settings.downloads_dir = modal.old_dir;
                    }
                    crate::sync::MigrateKind::Playlists => {
                        state.settings.playlists_dir = modal.old_dir;
                    }
                    crate::sync::MigrateKind::PlaylistDownloads(_) => {}
                }
                return Task::none();
            }
            state.context_menu = None;
            state.playlist_context_menu = None;
            state.daemon_menu = None;
            state.delete_playlist_modal = None;
            if !state
                .rebuild_playlist_modal
                .as_ref()
                .is_some_and(|m| m.rebuilding)
            {
                state.rebuild_playlist_modal = None;
            }
            state.drag_playlist = None;
            state.drag_playlist_target = None;
            state.moving_track = None;
            state.add_song_modal = None;
            state.push_modal = None;
            state.drag_track = None;
            state.drag_target = None;
            state.selected_failure_id = None;
            state.set_active_pl_settings_open(false);
            state.editing_preset = None;
            state.editing_preset_name.clear();
            Task::none()
        }
        Message::OpenAddSongModal(section_idx, item_idx, section_name) => {
            state.hovered_gap = None;
            state.add_song_modal = Some(AddSongModal {
                playlist_idx: state.active_pl,
                section_idx,
                item_idx,
                section_name,
                input: String::new(),
                error: None,
                submitting: false,
            });
            Task::none()
        }
        Message::CloseAddSongModal => {
            state.add_song_modal = None;
            Task::none()
        }
        Message::AddSongInputChanged(val) => {
            if let Some(m) = &mut state.add_song_modal {
                m.input = val;
                m.error = None;
            }
            Task::none()
        }
        Message::SubmitAddSong => {
            let Some(m) = &mut state.add_song_modal else {
                return Task::none();
            };
            if m.submitting {
                return Task::none();
            }
            let Some(vid) = markdown::parse_song_id(&m.input) else {
                m.error = Some("Enter a valid YouTube video ID or link.".to_string());
                return Task::none();
            };
            m.submitting = true;
            m.error = None;

            let pl_idx = m.playlist_idx;
            let sec_idx = m.section_idx;
            let item_idx = m.item_idx;
            let home = state.home.clone();
            let cfg = state.cfg.clone();

            bg_task(
                move || {
                    let (track, dur) = sync::fetch_single_track_info(&home, &cfg, &vid)?;
                    let thumb = sync::ensure_track_thumb(&home, &vid);
                    Ok((pl_idx, sec_idx, item_idx, track, dur, thumb))
                },
                Message::AddSongFinished,
            )
        }
        Message::AddSongFinished(res) => match res {
            Ok((pl_idx, sec_idx, item_idx, remote_track, dur, thumb)) => {
                state.add_song_modal = None;
                let mut log_msg = format!("Added track {}", remote_track.id);
                if let Some(pl) = state.playlists.get_mut(pl_idx) {
                    let track = markdown::Track {
                        id: remote_track.id.clone(),
                        title: remote_track.title.clone(),
                        uploader: remote_track.uploader.clone(),
                    };
                    markdown::insert_track_at(&mut pl.doc, sec_idx, item_idx, track);
                    let serialized = markdown::serialize(&pl.doc);
                    if let Some(parent) = pl.md_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Err(err) = fs::write(&pl.md_path, &serialized) {
                        let msg = format!("Failed writing {}: {err}", pl.md_path.display());
                        return push_err(state, msg);
                    }
                    pl.raw_md = serialized;
                    pl.durations.insert(remote_track.id.clone(), dur);
                    if !remote_track.uploader.is_empty() {
                        pl.uploaders
                            .insert(remote_track.id.clone(), remote_track.uploader.clone());
                    }

                    let mut tc = cache::load_track_cache(&state.home, &pl.name);
                    let entry = tc.ensure_mut(&remote_track.id);
                    entry.title = remote_track.title.clone();
                    if !remote_track.uploader.is_empty() {
                        entry.uploader = remote_track.uploader.clone();
                    }
                    entry.duration = dur;
                    entry.archived = false;
                    entry.unavailable = false;
                    entry.on_remote = false;
                    pl.archived_ids.remove(&remote_track.id);
                    pl.unavailable_ids.remove(&remote_track.id);
                    let _ = cache::save_track_cache(&state.home, &pl.name, &tc);
                    pl.cached_tracks = tc.tracks;
                    log_msg = format!("Added '{}' to '{}'", remote_track.title, pl.name);
                }
                if pl_idx == state.active_pl {
                    state.push_preview = None;
                    sync_raw_editor_if_visible(state);
                }
                if let Some(bytes) = thumb {
                    if let Some((w, h, rgba)) = decode_track_rgba(&bytes) {
                        state
                            .track_thumbs
                            .insert(remote_track.id, image::Handle::from_rgba(w, h, rgba));
                    }
                }
                push_highlight(state, log_msg)
            }
            Err(err) => {
                if let Some(m) = &mut state.add_song_modal {
                    m.submitting = false;
                    m.error = Some(err.clone());
                }
                push_err(state, format!("Add song error: {err}"))
            }
        },
        Message::RawAction(action) => {
            if let iced::widget::text_editor::Action::Scroll { lines } = &action {
                let dy = (*lines as f32) * views_tracks::CODE_LINE_H;
                return operation::scroll_by(
                    state.raw_scroll_id.clone(),
                    iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: dy },
                );
            }
            if matches!(&action, iced::widget::text_editor::Action::Click(_)) {
                state.raw_dragging = true;
            }
            if action.is_edit() {
                let kind = raw_editor::classify_action(&action);
                let before_text = state.raw_editor.text();
                let before_cursor = state.raw_editor.cursor();
                state.raw_editor.perform(action);
                let after_text = state.raw_editor.text();
                if after_text != before_text {
                    let after_cursor = state.raw_editor.cursor();
                    state
                        .raw_history
                        .record_edit(before_text, before_cursor, after_cursor, kind);
                    state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
                    refresh_raw_match_cache(state);
                }
                state.raw_dirty = state.raw_history.is_dirty(&after_text);
            } else {
                state.raw_editor.perform(action);
            }
            Task::none()
        }
        Message::RawUndo => {
            if state.raw_history.undo(&mut state.raw_editor) {
                let text = state.raw_editor.text();
                state.raw_dirty = state.raw_history.is_dirty(&text);
                state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
                refresh_raw_match_cache(state);
            }
            Task::none()
        }
        Message::RawRedo => {
            if state.raw_history.redo(&mut state.raw_editor) {
                let text = state.raw_editor.text();
                state.raw_dirty = state.raw_history.is_dirty(&text);
                state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
                refresh_raw_match_cache(state);
            }
            Task::none()
        }
        Message::RawEditCmd(cmd) => {
            let before_text = state.raw_editor.text();
            let before_cursor = state.raw_editor.cursor();
            if raw_editor::apply_cmd(&mut state.raw_editor, cmd) {
                let after_text = state.raw_editor.text();
                let after_cursor = state.raw_editor.cursor();
                let kind = match cmd {
                    raw_editor::RawEditCmd::DeleteWordLeft
                    | raw_editor::RawEditCmd::DeleteWordRight => raw_editor::EditKind::Deleting,
                    _ => raw_editor::EditKind::Discrete,
                };
                state
                    .raw_history
                    .record_edit(before_text, before_cursor, after_cursor, kind);
                state.raw_dirty = state.raw_history.is_dirty(&after_text);
                state.raw_text_rev = state.raw_text_rev.wrapping_add(1);
                refresh_raw_match_cache(state);
            }
            Task::none()
        }
        Message::SaveRawIfRaw => {
            if state.page == NavPage::PlaylistDetail
                && state.mode == ViewMode::Raw
                && state.raw_dirty
                && !state.busy
            {
                save_raw_md(state)
            } else {
                Task::none()
            }
        }
        Message::RawMetadataFinished {
            pl_idx,
            md_path,
            fetched,
            errors,
        } => {
            let mut tasks = Vec::new();
            let mut meta_map: HashMap<String, (String, String)> = HashMap::new();
            let Some((pl_name, pl_url, path_matches)) = state
                .playlists
                .get(pl_idx)
                .map(|p| (p.name.clone(), p.url.clone(), p.md_path == md_path))
            else {
                return Task::none();
            };

            if !fetched.is_empty() && path_matches {
                let mut tc = cache::load_track_cache(&state.home, &pl_name);
                for (track, dur, thumb) in fetched {
                    meta_map.insert(
                        track.id.clone(),
                        (track.title.clone(), track.uploader.clone()),
                    );
                    let entry = tc.ensure_mut(&track.id);
                    entry.title = track.title.clone();
                    if !track.uploader.is_empty() {
                        entry.uploader = track.uploader.clone();
                    }
                    if dur.is_some() {
                        entry.duration = dur;
                    }
                    if let Some(pl) = state.playlists.get_mut(pl_idx) {
                        pl.durations.insert(track.id.clone(), dur);
                        if !track.uploader.is_empty() {
                            pl.uploaders
                                .insert(track.id.clone(), track.uploader.clone());
                        }
                    }
                    if let Some(bytes) = thumb
                        && let Some((w, h, rgba)) = decode_track_rgba(&bytes)
                    {
                        state
                            .track_thumbs
                            .insert(track.id, image::Handle::from_rgba(w, h, rgba));
                    }
                }
                let _ = cache::save_track_cache(&state.home, &pl_name, &tc);

                let editing_dirty = pl_idx == state.active_pl
                    && state.page == NavPage::PlaylistDetail
                    && state.mode == ViewMode::Raw
                    && state.raw_dirty;
                if editing_dirty {
                    tasks.push(push_log(
                        state,
                        format!(
                            "Cached metadata for {} link(s); save again to format.",
                            meta_map.len()
                        ),
                    ));
                } else if let Ok(disk_raw) = fs::read_to_string(&md_path) {
                    let formatted = markdown::format_raw_track_lines(&disk_raw, &meta_map);
                    if formatted != disk_raw {
                        if let Err(err) = fs::write(&md_path, &formatted) {
                            tasks.push(push_err(
                                state,
                                format!("Failed updating {}: {err}", md_path.display()),
                            ));
                        } else {
                            if let Some(pl) = state.playlists.get_mut(pl_idx) {
                                pl.doc = markdown::parse(&formatted, &pl_name, &pl_url);
                                pl.raw_md = formatted;
                            }
                            if pl_idx == state.active_pl {
                                sync_raw_editor_if_visible(state);
                            }
                            tasks.push(push_highlight(
                                state,
                                format!(
                                    "Formatted {} link(s) with metadata in '{pl_name}'.",
                                    meta_map.len()
                                ),
                            ));
                        }
                    }
                }
            }

            for (id, err) in errors {
                tasks.push(push_err(
                    state,
                    format!("Metadata lookup failed for {id}: {err}"),
                ));
            }
            Task::batch(tasks)
        }
        Message::ConnectUrlChanged(u) => {
            state.connect_url = u;
            state.connect_error = None;
            Task::none()
        }
        Message::PickConnectMdFile => {
            if state.picking_file {
                return Task::none();
            }
            state.connect_error = None;
            state.picking_file = true;
            let pd = config::resolve_path(&state.home, &state.cfg.playlists_dir);
            let init_dir = pd.is_dir().then_some(pd);
            bg_task(
                move || {
                    tools::pick_markdown_file(
                        init_dir.as_deref(),
                        "Select an existing playlist .md file",
                    )
                },
                Message::ConnectMdFilePicked,
            )
        }
        Message::SetConnectSourceOfTruth(mode) => {
            state.connect_source_of_truth = mode;
            Task::none()
        }
        Message::ConnectMdFilePicked(maybe_path) => {
            state.picking_file = false;
            if let Some(chosen) = maybe_path {
                apply_connect_md_path(state, &chosen);
            }
            Task::none()
        }
        Message::SubmitConnect => {
            let raw_input = state
                .connect_url
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            if raw_input.is_empty() {
                return Task::none();
            }
            state.connect_error = None;

            let is_local_md = sync::looks_like_local_md_input(&raw_input);
            let chosen_mode = state.connect_source_of_truth;
            let needs_remote = !is_local_md || chosen_mode != config::SourceOfTruth::Local;

            if state.busy {
                state.connect_error = Some(
                    "A sync or download is already running - please wait a moment and try again."
                        .to_string(),
                );
                return Task::none();
            }
            if needs_remote && state.updating_ytdlp {
                state.connect_error = Some(
                    "Checking yt-dlp updates - please wait a moment and try again.".to_string(),
                );
                return Task::none();
            }

            if is_local_md && chosen_mode == config::SourceOfTruth::Local {
                return match sync::register_existing_md(
                    &state.home,
                    &mut state.cfg,
                    Path::new(&raw_input),
                ) {
                    Ok((mut pl, added_msg)) => {
                        let target_url = sync::normalize_playlist_url(&pl.url);
                        if let Some(cfg_pl) = state
                            .cfg
                            .playlists
                            .iter_mut()
                            .find(|p| sync::normalize_playlist_url(&p.url) == target_url)
                        {
                            cfg_pl.source_of_truth = chosen_mode;
                            pl.source_of_truth = chosen_mode;
                        }
                        if let Err(err) = config::save(&state.home, &state.cfg) {
                            return push_err(state, format!("Failed saving config.toml: {err}"));
                        }
                        state.connect_url.clear();
                        state.connect_source_of_truth = config::SourceOfTruth::Remote;
                        reload_all(state);
                        let target_idx = state
                            .playlists
                            .iter()
                            .position(|p| sync::normalize_playlist_url(&p.url) == target_url)
                            .unwrap_or_else(|| state.playlists.len().saturating_sub(1));
                        let select_task = select_playlist_view(state, target_idx, None);
                        let log_task = push_highlight(state, added_msg);
                        let backfill_task = spawn_media_backfill(state);
                        let sync_task = if !state.daemon_alive {
                            push_log(
                                state,
                                format!(
                                    "Connected '{}'. Start the daemon to download tracks.",
                                    pl.name
                                ),
                            )
                        } else if !state.daemon_running {
                            push_log(
                                state,
                                format!(
                                    "Connected '{}'. Resume the daemon to download tracks.",
                                    pl.name
                                ),
                            )
                        } else if state.online && !state.missing_tools.contains(&"yt-dlp") {
                            trigger_daemon_sync(state, Some(pl.name), false)
                        } else {
                            Task::none()
                        };
                        Task::batch([log_task, select_task, backfill_task, sync_task])
                    }
                    Err(err) => {
                        state.connect_error = Some(err.clone());
                        push_err(state, format!("Connect error: {err}"))
                    }
                };
            }

            state.busy = true;
            let scroll = push_log(state, format!("Connecting {raw_input}..."));
            let (tx, rx) = mpsc::channel();
            state.live_log_rx = Some(rx);
            let cancel = Arc::new(AtomicBool::new(false));
            state.sync_cancel = Some(cancel.clone());

            let home = state.home.clone();
            let mut cfg = state.cfg.clone();
            let work = bg_task(
                move || {
                    if is_local_md {
                        sync::connect_local_md(
                            &home,
                            &mut cfg,
                            Path::new(&raw_input),
                            chosen_mode,
                            Some(&tx),
                            Some(&cancel),
                        )
                    } else {
                        sync::connect_url_only(&home, &mut cfg, &raw_input, Some(&tx), Some(&cancel))
                    }
                },
                Message::ConnectFinished,
            );
            Task::batch([scroll, work])
        }
        Message::ConnectFinished(res) => {
            state.busy = false;
            let drain = drain_live_logs(state);
            state.live_log_rx = None;
            state.sync_cancel = None;
            match res {
                Ok((pl, _)) => {
                    state.connect_url.clear();
                    state.connect_source_of_truth = config::SourceOfTruth::Remote;
                    state.connect_error = None;
                    reload_all(state);
                    let target_url = sync::normalize_playlist_url(&pl.url);
                    let target_idx = state
                        .playlists
                        .iter()
                        .position(|p| sync::normalize_playlist_url(&p.url) == target_url)
                        .unwrap_or_else(|| state.playlists.len().saturating_sub(1));
                    let select_task = select_playlist_view(state, target_idx, None);
                    let sync_task = if !state.daemon_alive {
                        push_log(
                            state,
                            format!(
                                "Connected '{}'. Start the daemon to download tracks.",
                                pl.name
                            ),
                        )
                    } else if !state.daemon_running {
                        push_log(
                            state,
                            format!(
                                "Connected '{}'. Resume the daemon to download tracks.",
                                pl.name
                            ),
                        )
                    } else if state.online && !state.missing_tools.contains(&"yt-dlp") {
                        trigger_daemon_sync(state, Some(pl.name), false)
                    } else {
                        Task::none()
                    };
                    Task::batch([
                        drain,
                        select_task,
                        spawn_media_backfill(state),
                        sync_task,
                    ])
                }
                Err(err) => {
                    state.connect_error = Some(friendly_connect_error(&err));
                    let e = push_err(state, format!("Connect error: {err}"));
                    Task::batch([drain, e])
                }
            }
        }
        _ => unreachable!("routed by update.rs"),
    }
}

fn friendly_connect_error(err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("http error 404")
        || lower.contains("404: not found")
        || lower.contains("playlist does not exist")
        || lower.contains("unsupported url")
        || lower.contains("incomplete youtube id")
        || lower.contains("not a valid url")
    {
        "Invalid playlist URL. Make sure the correct link was copied.".to_string()
    } else if lower.contains("yt-dlp failed") || err.lines().count() > 2 {
        "Failed to connect playlist. Check the console for details.".to_string()
    } else {
        err.to_string()
    }
}
