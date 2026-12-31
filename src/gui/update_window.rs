//! Console window, pane resizing, window events, drag-and-drop, and boot media handlers.

use super::actions::*;
use super::console::*;
use super::persist;
use super::state::*;
use super::workers::*;
use crate::config;
use crate::tools;
use iced::widget::{image, operation};
use iced::{Point, Task, window};

fn format_open_seconds(elapsed: std::time::Duration) -> String {
    let secs = elapsed.as_secs_f64();
    if secs > 0.0 && secs < 0.001 {
        let mut decimals = 4usize;
        while decimals < 6 && (secs * 10_f64.powi(decimals as i32)) < 1.0 {
            decimals += 1;
        }
        format!("{secs:.decimals$} seconds")
    } else {
        format!("{secs:.3} seconds")
    }
}

pub(super) fn handle_window(state: &mut AppState, msg: Message) -> Task<Message> {
    match msg {
        Message::OpenConsoleSidebar => {
            state.moving_track = None;
            state.gui_state_dirty = true;
            if let Some(id) = state.console_window {
                return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
            }
            match state.gui_cfg.console_mode.as_str() {
                "window" => open_console_window(state),
                "terminal" => {
                    tools::open_external_terminal(&console_log_file_path(&state.home));
                    push_log(state, "Opened external terminal console")
                }
                _ => {
                    if state.console_open {
                        state.console_open = false;
                        Task::none()
                    } else {
                        state.console_open = true;
                        state.console_at_bottom = true;
                        Task::batch([
                            operation::snap_to_end(state.console_id.clone()),
                            operation::focus(state.console_input_id.clone()),
                        ])
                    }
                }
            }
        }
        Message::DockConsoleWindow => dock_console_window(state),
        Message::MaximizeConsoleToWindow => {
            state.console_open = false;
            state.console_maximized = true;
            state.gui_state_dirty = true;
            let open = open_console_window(state);
            let max_task = match state.console_window {
                Some(id) => window::maximize(id, true),
                None => Task::none(),
            };
            Task::batch([open, max_task])
        }
        Message::CloseDockedConsole => {
            state.console_open = false;
            state.console_height = persist::SavedGuiState::default().console_height;
            state.gui_state_dirty = true;
            Task::none()
        }
        Message::CopyText(text) => iced::clipboard::write(text),
        Message::ConsoleScrolled(at_bottom) => {
            state.console_at_bottom = at_bottom;
            Task::none()
        }
        Message::FocusConsoleInput => operation::focus(state.console_input_id.clone()),
        Message::StartDrag(pane) => {
            state.dragging = Some(pane);
            state.console_drag_anchor = state.cursor_pos;
            Task::none()
        }
        Message::CursorMoved(x, y) => {
            state.cursor_pos = (x, y);
            let mut activated_drag = false;
            if let Some(drag) = &mut state.drag_track {
                if !drag.active && (x - drag.start.0).hypot(y - drag.start.1) > 8.0 {
                    drag.active = true;
                    activated_drag = true;
                }
            }
            if let Some(dp) = &mut state.drag_playlist {
                if !dp.active && (x - dp.start.0).hypot(y - dp.start.1) > 6.0 {
                    dp.active = true;
                }
            }
            let drag_scroll = if activated_drag {
                restore_tracks_scroll(state)
            } else {
                Task::none()
            };
            let mut task = Task::none();
            if let Some((drag_win, sx, sy)) = state.titlebar_drag {
                if (x - sx).hypot(y - sy) > 6.0 {
                    state.titlebar_drag = None;
                    let is_console = Some(drag_win) == state.console_window;
                    let (mx, my) = if is_console {
                        state.console_win_pos.unwrap_or((0.0, 0.0))
                    } else {
                        state.main_win_pos.unwrap_or((0.0, 0.0))
                    };
                    let cur_w = if is_console {
                        state.console_win_width
                    } else {
                        state.window_width
                    };
                    let restored_w = if is_console {
                        state.console_restored_size.0
                    } else {
                        state.main_restored_size.0
                    };
                    if is_console {
                        state.console_maximized = false;
                        state.console_window_dragging = true;
                    } else {
                        state.main_maximized = false;
                    }
                    let ratio = (sx / cur_w.max(1.0)).clamp(0.05, 0.95);
                    let target_x = (mx + x) - restored_w * ratio;
                    let target_y = (my + y - 15.0).max(0.0);
                    task = window::maximize(drag_win, false)
                        .chain(window::move_to(drag_win, iced::Point::new(target_x, target_y)))
                        .chain(window::drag(drag_win));
                }
            }
            let drag_task = match state.dragging {
                Some(DragPane::Rail) => {
                    let (rw, _) = clamped_widths_for(state.window_width, x, state.sections_width);
                    state.rail_width = rw;
                    Task::none()
                }
                Some(DragPane::Sections) => {
                    let (rw, sw) =
                        clamped_widths_for(state.window_width, state.rail_width, x - state.rail_width - 6.0);
                    state.rail_width = rw;
                    state.sections_width = sw;
                    Task::none()
                }
                Some(DragPane::Console) => {
                    let max_h = (state.window_height * 0.65).max(180.0);
                    state.console_height = (state.window_height - y - 10.0).clamp(96.0, max_h);
                    Task::none()
                }
                Some(DragPane::ConsoleDockDrag) => {
                    let (ax, ay) = state.console_drag_anchor;
                    if (x - ax).hypot(y - ay) > 14.0 {
                        state.dragging = None;
                        state.console_open = false;
                        let (dock_w, dock_h) = docked_console_size(state);
                        let border_gap = if state.gui_cfg.show_pane_borders { 6.0 } else { 0.0 };
                        let spawn = state.main_win_pos.map(|(mx, my)| {
                            let dock_x = mx + state.rail_width + border_gap + (x - ax);
                            let dock_y = my + state.window_height - dock_h + (y - ay);
                            Point::new(dock_x.max(0.0), dock_y.max(0.0))
                        });
                        open_console_window_at(state, spawn, Some((dock_w, dock_h)))
                    } else {
                        Task::none()
                    }
                }
                None => Task::none(),
            };
            Task::batch([drag_scroll, task, drag_task])
        }
        Message::WindowResized(win_id, w, h) => {
            let mut tasks = vec![
                window::is_maximized(win_id).map(move |m| Message::WindowMaximized(win_id, m)),
            ];
            if Some(win_id) == state.console_window {
                state.console_win_width = w;
                if !state.console_maximized && w >= 420.0 && h >= 220.0 {
                    state.console_restored_size = (w, h);
                }
            } else if Some(win_id) == state.main_window {
                state.window_width = w;
                state.window_height = h;
                state.gui_state_dirty = true;
                let max_h = (h * 0.65).max(180.0);
                if state.console_height > max_h {
                    state.console_height = max_h;
                }
                if state.pending_scroll_restore && !state.boot_loading {
                    state.pending_scroll_restore = false;
                    tasks.push(restore_scroll_tasks(state));
                }
            }
            Task::batch(tasks)
        }
        Message::WindowMaximized(win_id, is_max) => {
            if Some(win_id) == state.main_window {
                state.main_maximized = is_max;
                if !is_max && state.window_width >= 760.0 && state.window_height >= 460.0 {
                    state.main_restored_size = (state.window_width, state.window_height);
                }
            } else if Some(win_id) == state.console_window {
                state.console_maximized = is_max;
                if !is_max && state.console_win_width >= 300.0 {
                    state.console_restored_size.0 = state.console_win_width;
                }
            }
            Task::none()
        }
        Message::WindowPosReady(win_id, pos_opt) => {
            if let Some(pos) = pos_opt {
                if Some(win_id) == state.main_window {
                    state.main_win_pos = Some((pos.x, pos.y));
                } else if Some(win_id) == state.console_window {
                    state.console_win_pos = Some((pos.x, pos.y));
                    if state.console_window_dragging {
                        state.console_snap_hover = is_console_in_dock_zone(state, pos.x, pos.y);
                    }
                }
            }
            Task::none()
        }
        Message::DragPollTick => {
            if !state.console_window_dragging {
                return Task::none();
            }
            if !tools::is_left_mouse_down() {
                state.console_window_dragging = false;
                if state.console_snap_hover {
                    state.console_snap_hover = false;
                    return dock_console_window(state);
                }
                return Task::none();
            }
            if let Some(cw) = state.console_window {
                return window::position(cw).map(move |pos| Message::WindowPosReady(cw, pos));
            }
            Task::none()
        }
        Message::WindowClosed(win_id) => {
            if Some(win_id) == state.console_window {
                state.console_window = None;
                state.console_open = false;
                state.console_window_dragging = false;
                state.console_snap_hover = false;
                state.gui_state_dirty = true;
                Task::none()
            } else if Some(win_id) == state.main_window {
                flush_gui_state(state);
                if let Some(cw) = state.console_window.take() {
                    Task::batch([window::close(cw), iced::exit()])
                } else {
                    iced::exit()
                }
            } else {
                Task::none()
            }
        }
        Message::FileHovered(win_id, path) => {
            if Some(win_id) == state.main_window
                && (state.page == NavPage::AddPlaylist || is_md_path(&path))
            {
                state.file_drag_hovered = true;
            }
            Task::none()
        }
        Message::FilesHoveredLeft(win_id) => {
            if Some(win_id) == state.main_window {
                state.file_drag_hovered = false;
            }
            Task::none()
        }
        Message::FileDropped(win_id, path) => {
            state.file_drag_hovered = false;
            if Some(win_id) == state.main_window
                && !state.busy
                && (state.page == NavPage::AddPlaylist || is_md_path(&path))
            {
                if state.page != NavPage::AddPlaylist {
                    push_nav_history(state);
                    state.page = NavPage::AddPlaylist;
                    state.gui_state_dirty = true;
                }
                apply_connect_md_path(state, &path);
            }
            Task::none()
        }
        Message::ApplyWindowStyle(raw_hwnd) => {
            persist::apply_rounded_corners(raw_hwnd);
            if !state.startup_logged {
                state.startup_logged = true;
                return push_highlight(
                    state,
                    format!(
                        "GUI opened in {}",
                        format_open_seconds(state.started_at.elapsed())
                    ),
                );
            }
            Task::none()
        }
        Message::Scrolled(target, y) => {
            let y = y.max(0.0);
            match target {
                ScrollTarget::Home => state.home_scroll_y = y,
                ScrollTarget::Sections => state.sections_scroll_y = y,
                ScrollTarget::Tracks => state.tracks_scroll_y = y,
                ScrollTarget::Raw => state.raw_scroll_y = y,
                ScrollTarget::Settings => state.settings_scroll_y = y,
            }
            state.gui_state_dirty = true;
            Task::none()
        }
        Message::DragWindow(win_id) => {
            let is_max = (Some(win_id) == state.main_window && state.main_maximized)
                || (Some(win_id) == state.console_window && state.console_maximized);
            if is_max {
                state.titlebar_drag = Some((win_id, state.cursor_pos.0, state.cursor_pos.1));
                return Task::none();
            }
            if Some(win_id) == state.console_window {
                state.console_window_dragging = true;
                if let Some(main_id) = state.main_window {
                    return Task::batch([
                        window::position(main_id)
                            .map(move |pos| Message::WindowPosReady(main_id, pos)),
                        window::drag(win_id),
                    ]);
                }
            }
            window::drag(win_id)
        }
        Message::MinimizeWindow(win_id) => window::minimize(win_id, true),
        Message::MaximizeWindow(win_id) => window::toggle_maximize(win_id),
        Message::CloseWindow(win_id) => {
            if Some(win_id) == state.main_window {
                flush_gui_state(state);
                if state.gui_cfg.close_to_tray && super::tray::is_available() {
                    state.hidden_to_tray = true;
                    let hide_main = window::set_mode(win_id, window::Mode::Hidden);
                    if let Some(cw) = state.console_window.take() {
                        state.console_open = false;
                        return Task::batch([window::close(cw), hide_main]);
                    }
                    return hide_main;
                }
                super::tray::shutdown();
                if let Some(cw) = state.console_window.take() {
                    return Task::batch([window::close(cw), iced::exit()]);
                }
                return iced::exit();
            }
            window::close(win_id)
        }
        Message::TrayAction(action, clicked_at) => match action {
            super::tray::TrayAction::Show => {
                let Some(id) = state.main_window else {
                    return Task::none();
                };
                let was_hidden = state.hidden_to_tray;
                state.hidden_to_tray = false;
                let show = window::set_mode(id, window::Mode::Windowed)
                    .chain(window::minimize(id, false))
                    .chain(window::maximize(id, state.main_maximized))
                    .chain(window::gain_focus(id));
                if was_hidden {
                    show.chain(Task::done(Message::TrayShown(clicked_at)))
                } else {
                    show
                }
            }
            super::tray::TrayAction::StartDaemon => {
                super::update_sync_push::handle_sync_push(
                    state,
                    Message::DaemonAction(DaemonAction::Start),
                )
            }
            super::tray::TrayAction::PauseDaemon => {
                super::update_sync_push::handle_sync_push(
                    state,
                    Message::DaemonAction(DaemonAction::Pause),
                )
            }
            super::tray::TrayAction::ResumeDaemon => {
                super::update_sync_push::handle_sync_push(
                    state,
                    Message::DaemonAction(DaemonAction::Resume),
                )
            }
            super::tray::TrayAction::StopDaemon => {
                super::update_sync_push::handle_sync_push(
                    state,
                    Message::DaemonAction(DaemonAction::Stop),
                )
            }
            super::tray::TrayAction::Quit => {
                flush_gui_state(state);
                super::tray::shutdown();
                if let Some(cw) = state.console_window.take() {
                    Task::batch([window::close(cw), iced::exit()])
                } else {
                    iced::exit()
                }
            }
        },
        Message::ConsoleCmdFinished {
            result,
            reload_after,
            is_check,
            quit_after,
        } => {
            if is_check {
                refresh_tool_state(state);
            }
            let out_task = match result {
                Ok(lines) => {
                    let mut tasks = Vec::new();
                    for line in lines {
                        if !line.is_empty() {
                            tasks.push(push_log(state, line));
                        }
                    }
                    if reload_after {
                        reload_all(state);
                        sync_raw_editor_if_visible(state);
                        tasks.push(spawn_cached_thumbs_decode(state));
                    }
                    Task::batch(tasks)
                }
                Err(err) => push_err(state, err),
            };
            if quit_after {
                flush_gui_state(state);
                super::tray::shutdown();
                if let Some(cw) = state.console_window.take() {
                    return Task::batch([out_task, window::close(cw), iced::exit()]);
                }
                return Task::batch([out_task, iced::exit()]);
            }
            out_task
        }
        Message::RefreshImagesFinished(res) => match res {
            Ok(lines) => {
                state.track_thumbs.clear();
                state.attempted_thumbs.clear();
                state.attempted_disk_thumbs.clear();
                reload_all(state);
                let mut tasks = vec![spawn_media_backfill(state), spawn_cached_thumbs_decode(state)];
                for line in lines {
                    tasks.push(push_highlight(state, line));
                }
                Task::batch(tasks)
            }
            Err(err) => push_err(state, err),
        },
        Message::TrayShown(clicked_at) => {
            push_highlight(
                state,
                format!("GUI opened in {}", format_open_seconds(clicked_at.elapsed())),
            )
        }
        Message::StartWindowResize(win_id, dir) => window::drag_resize(win_id, dir),
        Message::StopDrag => {
            state.titlebar_drag = None;
            if state.dragging.take().is_some() {
                state.gui_state_dirty = true;
            }
            if let Some(drag) = state.drag_track.take() {
                let target = state.drag_target.take();
                if drag.active {
                    state.suppress_next_open = true;
                    if let Some((dst_sec, dst_idx)) = target {
                        return apply_move_track(
                            state,
                            drag.playlist_idx,
                            drag.section_idx,
                            drag.item_idx,
                            dst_sec,
                            dst_idx,
                            &drag.title,
                        );
                    }
                } else if !state.suppress_next_open && state.moving_track.is_none() {
                    tools::open_url(&drag.url);
                } else {
                    state.suppress_next_open = false;
                }
            }
            if let Some(dp) = state.drag_playlist.take() {
                let target = state.drag_playlist_target.take();
                if dp.active {
                    if let Some(insert_at) = target {
                        let len = state.cfg.playlists.len();
                        if insert_at <= len
                            && dp.playlist_idx < len
                            && insert_at != dp.playlist_idx
                            && insert_at != dp.playlist_idx + 1
                        {
                            let active_name =
                                state.playlists.get(state.active_pl).map(|p| p.name.clone());
                            let moved = state.cfg.playlists.remove(dp.playlist_idx);
                            let dst = if insert_at > dp.playlist_idx {
                                insert_at - 1
                            } else {
                                insert_at
                            };
                            state.cfg.playlists.insert(dst, moved);
                            if let Err(err) = config::save(&state.home, &state.cfg) {
                                return push_err(
                                    state,
                                    format!("Failed saving playlist order: {err}"),
                                );
                            }
                            reload_all(state);
                            if let Some(name) = active_name {
                                if let Some(new_idx) =
                                    state.playlists.iter().position(|p| p.name == name)
                                {
                                    state.active_pl = new_idx;
                                }
                            }
                            return push_log(state, format!("Moved playlist '{}'", dp.name));
                        }
                    }
                    return Task::none();
                } else {
                    return select_playlist_preserving_tab(state, dp.playlist_idx);
                }
            }
            state.drag_target = None;
            state.raw_dragging = false;
            state.push_diff_dragging = false;
            Task::none()
        }
        Message::BootReady(payload) => {
            state.boot_loading = false;
            state.cfg.playlists = payload.cfg_playlists;
            state.playlists = payload.playlists;
            state.downloaded_ids = payload.downloaded_ids;
            state.active_pl = state
                .boot_saved_playlist
                .take()
                .as_deref()
                .and_then(|name| state.playlists.iter().position(|p| p.name == name))
                .unwrap_or(0)
                .min(state.playlists.len().saturating_sub(1));
            if state.page == NavPage::PlaylistDetail && state.playlists.is_empty() {
                state.page = NavPage::PlaylistsHome;
            }
            state.active_section = state.boot_saved_section.take().filter(|&idx| {
                state
                    .playlists
                    .get(state.active_pl)
                    .is_some_and(|p| idx < p.doc.sections.len())
            });
            if state.active_section.is_some() {
                state.active_status = None;
            }
            state.tool_report = payload.report;
            state.missing_tools = missing_tools_from_report(&state.tool_report);
            sync_cookie_browser_with_firefox(state, true);
            sync_raw_editor_if_visible(state);

            let ws_ms = state.started_at.elapsed().as_millis();
            let mut logs = vec![
                push_highlight(
                    state,
                    format!(
                        "Loaded {} playlist(s), {} downloaded track(s) ({ws_ms}ms)",
                        state.playlists.len(),
                        state.downloaded_ids.len()
                    ),
                ),
            ];
            let checks = [
                ("yt-dlp", state.tool_report.ytdlp.clone()),
                ("ffmpeg", state.tool_report.ffmpeg.clone()),
                ("firefox", state.tool_report.firefox.clone()),
            ];
            for (name, path) in checks {
                let task = match path {
                    Some(p) => push_highlight(state, format!("Init check [{name}]: ready -> {}", p.display())),
                    None => push_err(state, format!("Init check [{name}]: missing")),
                };
                logs.push(task);
            }
            logs.push(match &state.tool_report.js_runtime {
                Some((rt, p)) => push_highlight(
                    state,
                    format!("Init check [js runtime]: ready -> {} ({rt})", p.display()),
                ),
                None => push_err(state, "Init check [js runtime]: missing"),
            });
            if !payload.discovered.is_empty() {
                logs.push(push_highlight(
                    state,
                    format!(
                        "Discovered {} playlist(s) in playlists folder: {}",
                        payload.discovered.len(),
                        payload.discovered.join(", ")
                    ),
                ));
            }
            if state.pending_scroll_restore {
                state.pending_scroll_restore = false;
                logs.push(restore_scroll_tasks(state));
            }
            state.daemon_alive = payload.daemon_status.is_some();
            state.daemon_next_sync_epoch = payload
                .daemon_status
                .as_ref()
                .and_then(|s| s.next_sync_epoch);
            if let Some(st) = &payload.daemon_status {
                state.daemon_running = !st.paused;
            }
            super::tray::sync_daemon_state(state.daemon_alive, state.daemon_running);
            let interval_mins = state
                .cfg
                .sync_interval_minutes
                .max(config::MIN_SYNC_INTERVAL_MINUTES);
            let daemon_line = match &payload.daemon_status {
                Some(st) if st.paused => push_log(
                    state,
                    format!("Daemon paused (pid {})", st.pid),
                ),
                Some(st) => push_highlight(
                    state,
                    format!("Daemon running (pid {}, interval: {interval_mins}m)", st.pid),
                ),
                None => push_log(
                    state,
                    "Daemon is not running.",
                ),
            };
            logs.push(daemon_line);
            logs.push(spawn_cached_thumbs_decode(state));
            logs.push(spawn_missing_covers(state));
            logs.push(spawn_missing_thumbs(state));
            Task::batch(logs)
        }
        Message::CachedThumbsReady {
            pl_idx,
            items,
            more,
        } => {
            state.thumbs_decoding = false;
            for (id, w, h, rgba) in items {
                state.track_thumbs.insert(id, image::Handle::from_rgba(w, h, rgba));
            }
            if state.page == NavPage::PlaylistDetail && (more || state.active_pl != pl_idx) {
                spawn_cached_thumbs_decode(state)
            } else {
                Task::none()
            }
        }
        Message::ThumbsLoaded(items) => {
            for (id, bytes) in items {
                let handle = if let Some((w, h, rgba)) = decode_track_rgba(&bytes) {
                    image::Handle::from_rgba(w, h, rgba)
                } else {
                    image::Handle::from_bytes(bytes)
                };
                state.track_thumbs.insert(id, handle);
            }
            spawn_missing_thumbs(state)
        }
        Message::CoversRefreshed(changed) => {
            if changed {
                reload_playlist_meta(state);
                push_log(state, "Updated playlist metadata & remote track counts")
            } else {
                Task::none()
            }
        }
        _ => unreachable!("routed by update.rs"),
    }
}
