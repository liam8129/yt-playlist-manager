//! Sync, daemon pause/resume, file actions, undo/redo, and push review handlers.

use super::actions::*;
use super::console::*;
use super::state::*;
use super::style;
use super::workers::*;
use crate::cache;
use crate::config;
use crate::daemon;
use crate::markdown;
use crate::push;
use crate::sync;
use crate::tools;
use iced::{Task, window};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn handle_sync_push(state: &mut AppState, msg: Message) -> Task<Message> {
    match msg {
        Message::RunSync => {
            state.moving_track = None;
            if state
                .playlists
                .get(state.active_pl)
                .is_some_and(|p| p.file_missing || !p.md_path.is_file())
            {
                return push_err(
                    state,
                    "Locate the missing .md file before syncing this playlist.",
                );
            }
            let force =
                state.daemon_alive && state.daemon_running && state.daemon_next_sync_epoch.is_none();
            trigger_daemon_sync(
                state,
                state.playlists.get(state.active_pl).map(|p| p.name.clone()),
                force,
            )
        }
        Message::YtdlpUpdateFinished(res) => {
            state.updating_ytdlp = false;
            state.next_ytdlp_check_at = Instant::now() + tools::YTDLP_UPDATE_INTERVAL;
            refresh_tool_state(state);
            let log_task = match res {
                Ok(msg) => push_highlight(state, msg),
                Err(err) => push_err(state, format!("yt-dlp update check failed: {err}")),
            };
            if let Some(target) = state
                .pending_sync
                .take()
                .filter(|_| state.daemon_alive && state.daemon_running)
            {
                Task::batch([log_task, trigger_daemon_sync(state, target, false)])
            } else {
                log_task
            }
        }
        Message::OpenDaemonMenu => {
            state.moving_track = None;
            state.context_menu = None;
            state.playlist_context_menu = None;
            state.daemon_menu = Some(state.cursor_pos);
            Task::none()
        }
        Message::CloseDaemonMenu => {
            state.daemon_menu = None;
            Task::none()
        }
        Message::DaemonAction(action) => {
            state.daemon_menu = None;
            state.moving_track = None;
            match action {
                DaemonAction::Start => {
                    if state.daemon_alive || state.daemon_starting {
                        return Task::none();
                    }
                    state.daemon_starting = true;
                    let home = state.home.clone();
                    let log = push_log(state, "Starting background daemon...");
                    let spawn = bg_task(move || daemon::spawn_detached(&home), Message::DaemonStarted);
                    Task::batch([log, spawn])
                }
                DaemonAction::Pause => {
                    if !state.daemon_alive || !state.daemon_running {
                        return Task::none();
                    }
                    state.daemon_running = false;
                    state.pending_sync = None;
                    let _ = daemon::pause(&state.home);
                    super::tray::sync_daemon_state(state.daemon_alive, state.daemon_running);
                    if let Some(cancel) = &state.sync_cancel {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    if state.busy {
                        push_log(state, "Pausing active download...")
                    } else {
                        Task::none()
                    }
                }
                DaemonAction::Resume => {
                    if !state.daemon_alive || state.daemon_running {
                        return Task::none();
                    }
                    state.daemon_running = true;
                    let _ = daemon::set_paused(&state.home, false);
                    super::tray::sync_daemon_state(state.daemon_alive, state.daemon_running);
                    Task::none()
                }
                DaemonAction::Stop => {
                    if !state.daemon_alive {
                        return Task::none();
                    }
                    state.pending_sync = None;
                    if let Some(cancel) = &state.sync_cancel {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    let home = state.home.clone();
                    let stop_task = bg_task(move || daemon::stop(&home), Message::DaemonStopped);
                    stop_task
                }
            }
        }
        Message::DaemonStarted(res) => {
            state.daemon_starting = false;
            match res {
                Ok(_) => {
                    if let Some(st) = daemon::status(&state.home) {
                        state.daemon_alive = true;
                        state.daemon_running = !st.paused;
                        state.daemon_next_sync_epoch = st.next_sync_epoch;
                        super::tray::sync_daemon_state(state.daemon_alive, state.daemon_running);
                    }
                    drain_daemon_log(state)
                }
                Err(err) => push_err(state, err),
            }
        }
        Message::DaemonStopped(res) => match res {
            Ok(true) => {
                state.daemon_alive = false;
                state.daemon_next_sync_epoch = None;
                super::tray::sync_daemon_state(false, state.daemon_running);
                drain_daemon_log(state)
            }
            Ok(false) => {
                state.daemon_alive = false;
                state.daemon_next_sync_epoch = None;
                super::tray::sync_daemon_state(false, state.daemon_running);
                push_log(state, "Daemon is not running.")
            }
            Err(err) => push_err(state, err),
        },
        Message::DaemonStatusChecked(st) => {
            let was_syncing = state.daemon_alive
                && state.daemon_running
                && state.daemon_next_sync_epoch.is_none();
            state.daemon_alive = st.is_some();
            state.daemon_next_sync_epoch = st.as_ref().and_then(|s| s.next_sync_epoch);
            if let Some(s) = st {
                state.daemon_running = !s.paused;
            }
            super::tray::sync_daemon_state(state.daemon_alive, state.daemon_running);
            let now_idle = state.daemon_alive
                && state.daemon_running
                && state.daemon_next_sync_epoch.is_some();
            if was_syncing && now_idle {
                reload_all(state);
                sync_raw_editor_if_visible(state);
                return Task::batch([
                    spawn_cached_thumbs_decode(state),
                    spawn_media_backfill(state),
                ]);
            }
            Task::none()
        }
        Message::Tick => {
            if state.quit_requested.swap(false, Ordering::Relaxed) {
                flush_gui_state(state);
                super::tray::shutdown();
                if let Some(cw) = state.console_window.take() {
                    return Task::batch([window::close(cw), iced::exit()]);
                }
                return iced::exit();
            }
            refresh_active_file_missing(state);
            let mut task = if state.hidden_to_tray {
                Task::none()
            } else {
                drain_live_logs(state)
            };
            if state.focus_requested.swap(false, Ordering::Relaxed)
                && let Some(id) = state.main_window
            {
                let clicked_at = Instant::now();
                let was_hidden = state.hidden_to_tray;
                state.hidden_to_tray = false;
                let show = window::set_mode(id, window::Mode::Windowed)
                    .chain(window::minimize(id, false))
                    .chain(window::maximize(id, state.main_maximized))
                    .chain(window::gain_focus(id));
                task = Task::batch([
                    task,
                    if was_hidden {
                        show.chain(Task::done(Message::TrayShown(clicked_at)))
                    } else {
                        show
                    },
                ]);
            }
            let now = Instant::now();
            if state.pending_scroll_restore && !state.boot_loading && !state.hidden_to_tray {
                state.pending_scroll_restore = false;
                task = Task::batch([task, restore_scroll_tasks(state)]);
            }
            if state.gui_state_dirty && now.duration_since(state.last_gui_save_at) >= Duration::from_secs(1) {
                flush_gui_state(state);
            }
            let net_interval = if state.busy || !state.online {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(15)
            };
            if !state.hidden_to_tray
                && !state.checking_net
                && now.duration_since(state.last_net_check_at) >= net_interval
            {
                state.checking_net = true;
                task = Task::batch([task, bg_task(sync::has_internet, Message::NetStatusChecked)]);
            }
            let daemon_poll = if state.hidden_to_tray {
                Duration::from_secs(10)
            } else if state.daemon_alive
                && state.daemon_running
                && state.daemon_next_sync_epoch.is_none()
            {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(3)
            };
            if !state.boot_loading && now.duration_since(state.last_daemon_check_at) >= daemon_poll {
                state.last_daemon_check_at = now;
                if daemon::port_file_path(&state.home).is_file() {
                    let home = state.home.clone();
                    task = Task::batch([
                        task,
                        bg_task(move || daemon::status(&home), Message::DaemonStatusChecked),
                    ]);
                } else {
                    state.daemon_alive = false;
                    state.daemon_next_sync_epoch = None;
                    super::tray::sync_daemon_state(false, state.daemon_running);
                }
            }
            task
        }
        Message::AiOrganizeNotice => {
            state.moving_track = None;
            push_log(
                state,
                "AI Organize is disabled in v2 until sorting & tagging are validated separately.",
            )
        }
        Message::PickPlaylistFile => {
            if state.picking_file {
                return Task::none();
            }
            state.moving_track = None;
            let pl_idx = state.active_pl;
            let Some(pl) = state.playlists.get(pl_idx) else {
                return Task::none();
            };
            state.picking_file = true;
            let init_dir = pl
                .md_path
                .parent()
                .filter(|p| p.is_dir())
                .map(Path::to_path_buf)
                .or_else(|| {
                    let pd = config::resolve_path(&state.home, &state.cfg.playlists_dir);
                    pd.is_dir().then_some(pd)
                });
            let title = format!("Choose playlist .md file for {}", pl.name);
            let hint_msg = format!("Choose the .md file path for '{}' in File Explorer...", pl.name);
            let scroll = push_log(state, hint_msg);
            let work = bg_task(
                move || tools::pick_markdown_file(init_dir.as_deref(), &title),
                move |picked| Message::PlaylistFilePicked(pl_idx, picked),
            );
            Task::batch([scroll, work])
        }
        Message::PlaylistFilePicked(pl_idx, maybe_path) => {
            state.picking_file = false;
            let Some(chosen) = maybe_path else {
                return Task::none();
            };
            let playlists_root = config::resolve_path(&state.home, &state.cfg.playlists_dir);
            let rel_or_abs = if chosen.parent() == Some(playlists_root.as_path()) {
                chosen
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| chosen.display().to_string())
            } else {
                chosen.display().to_string()
            };
            if let Some(cfg_pl) = state.cfg.playlists.get_mut(pl_idx) {
                cfg_pl.md_file = rel_or_abs;
            }
            if let Err(err) = config::save(&state.home, &state.cfg) {
                return push_err(state, format!("Failed saving config.toml: {err}"));
            }
            reload_all(state);
            if pl_idx == state.active_pl {
                sync_raw_editor_if_visible(state);
            }
            let shown = chosen.display().to_string();
            let pl_name = state
                .cfg
                .playlists
                .get(pl_idx)
                .map(|p| p.name.as_str())
                .unwrap_or("playlist");
            crate::cache::append_history(
                &state.home,
                format!("Updated .md location for '{pl_name}' to {shown}"),
            );
            Task::batch([
                push_highlight(state, format!("Updated .md file location: {shown}")),
                spawn_cached_thumbs_decode(state),
            ])
        }
        Message::PickPlaylistDownloadsDir => {
            if state.picking_file {
                return Task::none();
            }
            let pl_idx = state.active_pl;
            let Some(pl) = state.playlists.get(pl_idx) else {
                return Task::none();
            };
            state.picking_file = true;
            let title = format!("Choose downloads folder for {}", pl.name);
            let scroll = push_log(
                state,
                format!("Choose the downloads folder for '{}' in File Explorer...", pl.name),
            );
            let work = bg_task(
                move || tools::pick_folder(&title),
                move |picked| Message::PlaylistDownloadsDirPicked(pl_idx, picked),
            );
            Task::batch([scroll, work])
        }
        Message::PlaylistDownloadsDirPicked(pl_idx, maybe_path) => {
            state.picking_file = false;
            let Some(chosen) = maybe_path else {
                return Task::none();
            };
            let target = if let Some(cfg_pl) = state.cfg.playlists.get(pl_idx) {
                let folder_name = config::sanitize_name(&cfg_pl.name);
                let already_named = chosen
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(&folder_name));
                if already_named {
                    chosen
                } else {
                    chosen.join(folder_name)
                }
            } else {
                chosen
            };
            request_playlist_downloads_change(state, pl_idx, target)
        }
        Message::EditPlaylistDownloadsDir(val) => {
            let pl_idx = state.active_pl;
            if let Some(cfg_pl) = state.cfg.playlists.get_mut(pl_idx) {
                cfg_pl.downloads_dir = val.trim().trim_matches('"').to_string();
            } else {
                return Task::none();
            }
            if let Err(err) = config::save(&state.home, &state.cfg) {
                return push_err(state, format!("Failed saving config.toml: {err}"));
            }
            Task::none()
        }
        Message::EditPlaylistMdFile(val) => {
            let pl_idx = state.active_pl;
            if let Some(cfg_pl) = state.cfg.playlists.get_mut(pl_idx) {
                cfg_pl.md_file = val.trim().trim_matches('"').to_string();
            } else {
                return Task::none();
            }
            if let Err(err) = config::save(&state.home, &state.cfg) {
                return push_err(state, format!("Failed saving config.toml: {err}"));
            }
            reload_all(state);
            sync_raw_editor_if_visible(state);
            Task::none()
        }
        Message::ResetPlaylistDownloadsDir => {
            let pl_idx = state.active_pl;
            request_playlist_downloads_change(state, pl_idx, std::path::PathBuf::new())
        }
        Message::ResetPlaylistMdFile => {
            let pl_idx = state.active_pl;
            if let Some(cfg_pl) = state.cfg.playlists.get_mut(pl_idx) {
                cfg_pl.md_file.clear();
            } else {
                return Task::none();
            }
            if let Err(err) = config::save(&state.home, &state.cfg) {
                return push_err(state, format!("Failed saving config.toml: {err}"));
            }
            reload_all(state);
            sync_raw_editor_if_visible(state);
            push_highlight(
                state,
                "Reset playlist .md file path to global default (existing files left in place)".to_string(),
            )
        }
        Message::SetPlaylistSourceOfTruth(mode) => {
            let pl_idx = state.active_pl;
            let Some(cfg_pl) = state.cfg.playlists.get_mut(pl_idx) else {
                return Task::none();
            };
            cfg_pl.source_of_truth = mode;
            let name = cfg_pl.name.clone();
            if mode == config::SourceOfTruth::Remote {
                state.push_modal = None;
            }
            if let Err(err) = config::save(&state.home, &state.cfg) {
                return push_err(state, format!("Failed saving config.toml: {err}"));
            }
            push_highlight(
                state,
                format!("Source of truth set to '{}' for '{name}'", mode.label()),
            )
        }
        Message::OpenPath(path) => {
            let resolved = config::resolve_path(&state.home, &path);
            let _ = fs::create_dir_all(&resolved);
            tools::reveal_in_explorer(&resolved);
            let shown = resolved.display().to_string();
            push_log(state, format!("Opened folder: {shown}"))
        }
        Message::OpenConfigFile => {
            let cfg_path = state.home.join("config.toml");
            if !cfg_path.is_file() {
                let _ = config::save(&state.home, &state.cfg);
            }
            tools::reveal_in_explorer(&cfg_path);
            push_log(state, format!("Opened config file: {}", cfg_path.display()))
        }
        Message::OpenSectionM3u8(sec_name) => {
            let Some(pl) = state.playlists.get(state.active_pl) else {
                return Task::none();
            };
            let downloads_root = config::resolve_path(&state.home, &state.cfg.downloads_dir);
            let playlist_dl_dir = state
                .cfg
                .playlists
                .get(state.active_pl)
                .map(|cfg_pl| config::resolve_playlist_downloads_dir(&state.home, &state.cfg, cfg_pl))
                .unwrap_or_else(|| downloads_root.join(config::sanitize_name(&pl.name)));
            let m3u8_path =
                markdown::section_m3u8_path(&playlist_dl_dir, &pl.doc.title, &sec_name);
            if !m3u8_path.is_file() {
                let manifest = cache::load_manifest(&state.home);
                let mut dl_map = HashMap::new();
                for t in pl.doc.all_tracks() {
                    if let Some(rel) = manifest.tracks.get(&t.id) {
                        let full = downloads_root.join(rel);
                        if full.is_file() {
                            dl_map.insert(t.id.clone(), full);
                        }
                    }
                }
                if !dl_map.is_empty() {
                    let _ = markdown::write_m3u8_files(&pl.doc, &playlist_dl_dir, &dl_map);
                }
            }
            if m3u8_path.is_file() {
                tools::reveal_in_explorer(&m3u8_path);
                let shown = m3u8_path.display().to_string();
                push_log(state, format!("Opened section .m3u8: {shown}"))
            } else {
                let _ = fs::create_dir_all(&playlist_dl_dir);
                tools::reveal_in_explorer(&playlist_dl_dir);
                push_log(
                    state,
                    format!("Opened playlist folder (.m3u8 not created yet for '{sec_name}')"),
                )
            }
        }
        Message::ToggleSections => {
            state.moving_track = None;
            state.sections_open = !state.sections_open;
            state.gui_state_dirty = true;
            Task::none()
        }
        Message::ToggleTools => {
            state.moving_track = None;
            state.tools_open = !state.tools_open;
            state.gui_state_dirty = true;
            Task::none()
        }
        Message::PushDiffAction(action) => {
            if let iced::widget::text_editor::Action::Scroll { lines } = &action {
                let dy = (*lines as f32) * super::views_tracks::CODE_LINE_H;
                return iced::widget::operation::scroll_by(
                    state.push_diff_scroll_id.clone(),
                    iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: dy },
                );
            }
            if matches!(&action, iced::widget::text_editor::Action::Click(_)) {
                state.push_diff_dragging = true;
            }
            if !action.is_edit() {
                state.push_diff_editor.perform(action);
            }
            Task::none()
        }
        Message::VisualUndo => {
            if state.page == NavPage::Settings {
                super::update_settings::apply_preset_history(state, false)
            } else if state.page == NavPage::PlaylistDetail
                && state.mode == ViewMode::Visual
                && state.push_modal.is_none()
            {
                apply_visual_history(state, false)
            } else {
                Task::none()
            }
        }
        Message::VisualRedo => {
            if state.page == NavPage::Settings {
                super::update_settings::apply_preset_history(state, true)
            } else if state.page == NavPage::PlaylistDetail
                && state.mode == ViewMode::Visual
                && state.push_modal.is_none()
            {
                apply_visual_history(state, true)
            } else {
                Task::none()
            }
        }
        Message::OpenPushModal => {
            state.set_active_pl_settings_open(false);
            if state
                .cfg
                .playlists
                .get(state.active_pl)
                .is_some_and(|c| c.source_of_truth == config::SourceOfTruth::Remote)
            {
                state.push_modal = None;
                return Task::none();
            }
            if state.push_modal.is_some() {
                state.push_modal = None;
                return Task::none();
            }
            let Some(pl) = state.playlists.get(state.active_pl) else {
                return Task::none();
            };
            if pl.file_missing || !pl.md_path.is_file() {
                state.push_modal = None;
                return Task::none();
            }
            let pl_name = pl.name.clone();
            let needs_live =
                !state.push_executing && pl.cached_tracks.iter().all(|t| t.archived) && !state.updating_ytdlp;
            let running = state.push_executing;
            let existing = state
                .push_preview
                .as_ref()
                .filter(|pr| pr.playlist == pl_name)
                .cloned()
                .or_else(|| snapshot_preview_for_active(state));
            state.push_modal = Some(PushModal {
                loading: needs_live,
                preview: existing,
                error: None,
                executing: running,
                progress: state.push_progress.clone(),
            });
            sync_push_diff_editor(state);
            if needs_live {
                start_push_preview(state)
            } else {
                Task::none()
            }
        }
        Message::ClosePushModal => {
            state.push_modal = None;
            Task::none()
        }
        Message::PreviewPush => {
            if state.push_executing {
                return Task::none();
            }
            if let Some(m) = &mut state.push_modal {
                if m.loading || m.executing {
                    return Task::none();
                }
                m.loading = !state.updating_ytdlp;
                m.error = None;
            }
            start_push_preview(state)
        }
        Message::PushPreviewFinished(res) => {
            match res {
                Ok(plan) => {
                    let tc = cache::load_track_cache(&state.home, &plan.playlist);
                    if let Some(pl) = state.playlists.iter_mut().find(|p| p.name == plan.playlist) {
                        pl.cached_tracks = tc.tracks;
                    }
                    let msg = format!(
                        "Push diff [{}]: -{} delete, +{} add, {} reorder moves",
                        plan.playlist,
                        plan.to_delete.len(),
                        plan.to_add.len(),
                        plan.reorder_moves
                    );
                    state.push_preview = Some(plan.clone());
                    state.push_warning = None;
                    if let Some(m) = &mut state.push_modal {
                        m.loading = false;
                        m.error = None;
                        m.preview = Some(plan);
                    }
                    sync_push_diff_editor(state);
                    push_highlight(state, msg)
                }
                Err(err) => {
                    let warn = push::innertube_warning(&err).map(str::to_string);
                    state.push_warning = warn.clone();
                    if let Some(m) = &mut state.push_modal {
                        m.loading = false;
                        m.error = Some(warn.clone().unwrap_or_else(|| err.clone()));
                    }
                    let err_task = push_err(state, format!("Push preview error: {err}"));
                    if let Some(hint) = warn {
                        Task::batch([err_task, push_log(state, format!("Hint: {hint}"))])
                    } else {
                        err_task
                    }
                }
            }
        }
        Message::ExecutePush => {
            if state.updating_ytdlp || state.push_executing {
                return Task::none();
            }
            if state.dev_break_innertube {
                return handle_sync_push(
                    state,
                    Message::PushExecuteFinished(Err(
                        "InnerTube edit_playlist status=STATUS_FAILED (simulated by /dev innertube)"
                            .to_string(),
                    )),
                );
            }
            let Some(target) = state.playlists.get(state.active_pl).map(|p| p.name.clone()) else {
                return Task::none();
            };
            if state
                .cfg
                .playlists
                .get(state.active_pl)
                .is_some_and(|c| c.source_of_truth == config::SourceOfTruth::Remote)
            {
                return push_err(
                    state,
                    format!("Playlist '{target}' is read-only (push disabled)."),
                );
            }
            state.push_executing = true;
            state.push_progress = Some(format!("Starting push for '{target}'..."));
            let (tx, rx) = mpsc::channel();
            state.push_log_rx = Some(rx);
            if let Some(m) = &mut state.push_modal {
                m.executing = true;
                m.progress = state.push_progress.clone();
                m.error = None;
            }
            let scroll = push_highlight(state, format!("Pushing changes for '{target}'..."));
            let home = state.home.clone();
            let cfg = state.cfg.clone();
            let work = bg_task(
                move || {
                    push::execute_with_logs(&home, &cfg, &target, Some(&tx)).map(|s| {
                        format!(
                            "Push complete: -{} deleted, +{} added, {} moved",
                            s.deleted, s.added, s.moves
                        )
                    })
                },
                Message::PushExecuteFinished,
            );
            Task::batch([scroll, work])
        }
        Message::PushExecuteFinished(res) => {
            let drained = drain_live_logs(state);
            state.push_log_rx = None;
            state.push_executing = false;
            state.push_progress = None;
            match res {
                Ok(msg) => {
                    reload_all(state);
                    let updated = snapshot_preview_for_active(state);
                    state.push_preview = updated.clone();
                    state.push_warning = None;
                    if let Some(m) = &mut state.push_modal {
                        m.executing = false;
                        m.loading = false;
                        m.error = None;
                        m.progress = Some(msg.clone());
                        m.preview = updated;
                    }
                    sync_push_diff_editor(state);
                    let log_task = push_log_kind(state, msg, style::LogKind::Success);
                    Task::batch([drained, log_task])
                }
                Err(err) => {
                    let warn = push::innertube_warning(&err).map(str::to_string);
                    state.push_warning = warn.clone();
                    if let Some(m) = &mut state.push_modal {
                        m.executing = false;
                        m.progress = None;
                        m.error = Some(warn.clone().unwrap_or_else(|| err.clone()));
                    }
                    let err_task = push_err(state, format!("Push error: {err}"));
                    if let Some(hint) = warn {
                        Task::batch([drained, err_task, push_log(state, format!("Hint: {hint}"))])
                    } else {
                        Task::batch([drained, err_task])
                    }
                }
            }
        }
        _ => unreachable!("routed by update.rs"),
    }
}

fn request_playlist_downloads_change(
    state: &mut AppState,
    pl_idx: usize,
    new_dir_raw: std::path::PathBuf,
) -> Task<Message> {
    let Some(cfg_pl) = state.cfg.playlists.get(pl_idx) else {
        return Task::none();
    };
    let old_abs = config::resolve_playlist_downloads_dir(&state.home, &state.cfg, cfg_pl);
    let new_abs = if new_dir_raw.as_os_str().is_empty() {
        config::resolve_path(&state.home, &state.cfg.downloads_dir)
            .join(config::sanitize_name(&cfg_pl.name))
    } else {
        config::resolve_path(&state.home, &new_dir_raw)
    };
    let old_canon = fs::canonicalize(&old_abs).unwrap_or_else(|_| old_abs.clone());
    let new_canon = fs::canonicalize(&new_abs).unwrap_or_else(|_| new_abs.clone());
    if old_canon == new_canon {
        return Task::none();
    }
    let kind = crate::sync::MigrateKind::PlaylistDownloads(pl_idx);
    let items = crate::sync::list_migratable_items(&state.home, &state.cfg, kind, &new_dir_raw);
    if !items.is_empty() {
        let error = crate::sync::migration_conflict_error(&items);
        let log_err = error.clone();
        state.migrate_paths_modal = Some(MigratePathsModal {
            kind,
            old_dir: old_abs.display().to_string(),
            new_dir_raw,
            new_dir_display: new_abs.display().to_string(),
            item_count: items.len(),
            error,
        });
        return if let Some(err) = log_err {
            push_err(state, format!("Failed updating folder: {err}"))
        } else {
            Task::none()
        };
    }
    if state.busy {
        return push_log(
            state,
            "Wait for current background job before changing folders.",
        );
    }
    match crate::sync::migrate_global_dir(&state.home, &mut state.cfg, kind, new_dir_raw, false) {
        Ok(msg) => {
            reload_all(state);
            push_highlight(state, msg)
        }
        Err(err) => push_err(state, format!("Failed updating folder: {err}")),
    }
}
