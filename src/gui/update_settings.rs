//! Settings form, theme colors, console input, dependency install, and network handlers.

use super::actions::*;
use super::console::*;
use super::state::*;
use super::style;
use super::workers::*;
use crate::config;
use crate::tools;
use iced::widget::operation;
use iced::{Task, window};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Instant;

pub(super) fn handle_settings(state: &mut AppState, msg: Message) -> Task<Message> {
    match msg {
        Message::EditInterval(v) => {
            state.settings.sync_interval = v;
            persist_settings(state, false)
        }
        Message::EditDownloadsDir(v) => {
            state.settings.downloads_dir = v;
            Task::none()
        }
        Message::EditPlaylistsDir(v) => {
            state.settings.playlists_dir = v;
            Task::none()
        }
        Message::ApplyDownloadsDir => {
            request_global_dir_change(state, crate::sync::MigrateKind::Downloads)
        }
        Message::ApplyPlaylistsDir => {
            request_global_dir_change(state, crate::sync::MigrateKind::Playlists)
        }
        Message::ResetGlobalDir(kind) => {
            let default_name = match kind {
                crate::sync::MigrateKind::Downloads => "library",
                crate::sync::MigrateKind::Playlists => "playlists",
            };
            let default_abs = state.home.join(default_name).display().to_string();
            match kind {
                crate::sync::MigrateKind::Downloads => state.settings.downloads_dir = default_abs,
                crate::sync::MigrateKind::Playlists => state.settings.playlists_dir = default_abs,
            }
            request_global_dir_change(state, kind)
        }
        Message::ConfirmMigratePaths => {
            let Some(mut modal) = state.migrate_paths_modal.take() else {
                return Task::none();
            };
            if state.busy {
                let err = "Wait for current background job before moving folders.".to_string();
                modal.error = Some(err.clone());
                state.migrate_paths_modal = Some(modal);
                return push_log(state, err);
            }
            match crate::sync::migrate_global_dir(
                &state.home,
                &mut state.cfg,
                modal.kind,
                modal.new_dir_raw.clone(),
                true,
            ) {
                Ok(msg) => {
                    match modal.kind {
                        crate::sync::MigrateKind::Downloads => {
                            state.settings.downloads_dir =
                                config::resolve_path(&state.home, &state.cfg.library_dir)
                                    .display()
                                    .to_string();
                        }
                        crate::sync::MigrateKind::Playlists => {
                            state.settings.playlists_dir =
                                config::resolve_path(&state.home, &state.cfg.playlists_dir)
                                    .display()
                                    .to_string();
                        }
                    }
                    reload_all(state);
                    sync_raw_editor_if_visible(state);
                    push_highlight(state, msg)
                }
                Err(err) => {
                    modal.error = Some(err.clone());
                    state.migrate_paths_modal = Some(modal);
                    push_err(state, format!("Failed updating folder: {err}"))
                }
            }
        }
        Message::CancelMigratePaths => {
            if let Some(modal) = state.migrate_paths_modal.take() {
                match modal.kind {
                    crate::sync::MigrateKind::Downloads => {
                        state.settings.downloads_dir = modal.old_dir;
                    }
                    crate::sync::MigrateKind::Playlists => {
                        state.settings.playlists_dir = modal.old_dir;
                    }
                }
            }
            Task::none()
        }
        Message::PickGlobalPath(target) => {
            if state.picking_file {
                return Task::none();
            }
            state.picking_file = true;
            let init_dir = match target {
                GlobalPathTarget::Ytdlp => {
                    std::path::PathBuf::from(state.settings.ytdlp_path.trim())
                        .parent()
                        .map(|p| p.to_path_buf())
                }
                GlobalPathTarget::Ffmpeg => {
                    std::path::PathBuf::from(state.settings.ffmpeg_path.trim())
                        .parent()
                        .map(|p| p.to_path_buf())
                }
                GlobalPathTarget::JsRuntime => {
                    std::path::PathBuf::from(state.settings.js_runtime_path.trim())
                        .parent()
                        .map(|p| p.to_path_buf())
                }
                _ => None,
            };
            let title = match target {
                GlobalPathTarget::Downloads => "Choose global downloads folder",
                GlobalPathTarget::Playlists => "Choose global playlists .md folder",
                GlobalPathTarget::Ytdlp => "Choose yt-dlp executable",
                GlobalPathTarget::Ffmpeg => "Choose ffmpeg executable",
                GlobalPathTarget::JsRuntime => "Choose JS runtime executable",
            };
            bg_task(
                move || match target {
                    GlobalPathTarget::Downloads | GlobalPathTarget::Playlists => {
                        tools::pick_folder(title)
                    }
                    GlobalPathTarget::Ytdlp
                    | GlobalPathTarget::Ffmpeg
                    | GlobalPathTarget::JsRuntime => {
                        tools::pick_executable_file(init_dir.as_deref(), title)
                    }
                },
                move |picked| Message::GlobalPathPicked(target, picked),
            )
        }
        Message::GlobalPathPicked(target, maybe_path) => {
            state.picking_file = false;
            let Some(chosen) = maybe_path else {
                return Task::none();
            };
            let text = chosen.display().to_string();
            match target {
                GlobalPathTarget::Downloads => {
                    state.settings.downloads_dir = text;
                    request_global_dir_change(state, crate::sync::MigrateKind::Downloads)
                }
                GlobalPathTarget::Playlists => {
                    state.settings.playlists_dir = text;
                    request_global_dir_change(state, crate::sync::MigrateKind::Playlists)
                }
                GlobalPathTarget::Ytdlp => {
                    state.settings.ytdlp_path = text;
                    persist_settings(state, false)
                }
                GlobalPathTarget::Ffmpeg => {
                    state.settings.ffmpeg_path = text;
                    persist_settings(state, false)
                }
                GlobalPathTarget::JsRuntime => {
                    state.settings.js_runtime_path = text;
                    persist_settings(state, false)
                }
            }
        }
        Message::EditYtdlp(v) => {
            state.settings.ytdlp_path = v;
            persist_settings(state, false)
        }
        Message::EditFfmpeg(v) => {
            state.settings.ffmpeg_path = v;
            persist_settings(state, false)
        }
        Message::EditJsRuntime(v) => {
            state.settings.js_runtime_path = v;
            persist_settings(state, false)
        }
        Message::SelectSettingsTab(tab) => {
            state.settings_tab = tab;
            state.settings_scroll_y = 0.0;
            operation::scroll_to(
                state.settings_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(0.0),
                },
            )
        }
        Message::SettingsSearchChanged(q) => {
            state.settings_query = q;
            Task::none()
        }
        Message::ScrollSettingsBy(dy) => operation::scroll_by(
            state.settings_scroll_id.clone(),
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: dy },
        ),
        Message::ConsoleInputChanged(v) => {
            state.console_input = v;
            state.console_history_idx = None;
            if !state.console_at_bottom {
                state.console_at_bottom = true;
                return operation::snap_to_end(state.console_id.clone());
            }
            Task::none()
        }
        Message::PasteInto(target) => {
            iced::clipboard::read().map(move |maybe_text| Message::PasteRead(target, maybe_text))
        }
        Message::PasteRead(target, maybe_text) => {
            let Some(raw) = maybe_text else {
                return Task::none();
            };
            let single_line = || {
                raw.trim_matches(|c| c == '\r' || c == '\n')
                    .replace("\r\n", " ")
                    .replace(['\r', '\n'], " ")
            };
            match target {
                super::PasteTarget::Console => {
                    let mut tasks = vec![operation::focus(state.console_input_id.clone())];
                    let cleaned = single_line();
                    if !cleaned.is_empty() {
                        state.console_input.push_str(&cleaned);
                        state.console_history_idx = None;
                        tasks.push(operation::move_cursor_to_end(state.console_input_id.clone()));
                    }
                    if !state.console_at_bottom {
                        state.console_at_bottom = true;
                        tasks.push(operation::snap_to_end(state.console_id.clone()));
                    }
                    Task::batch(tasks)
                }
                super::PasteTarget::ConnectUrl => {
                    let cleaned = single_line();
                    if !cleaned.is_empty() {
                        state.connect_url.push_str(&cleaned);
                        state.connect_error = None;
                    }
                    Task::none()
                }
                super::PasteTarget::AddSong => {
                    let cleaned = single_line();
                    if !cleaned.is_empty()
                        && let Some(m) = &mut state.add_song_modal
                    {
                        m.input.push_str(&cleaned);
                        m.error = None;
                    }
                    Task::none()
                }
                super::PasteTarget::Search => {
                    let cleaned = single_line();
                    if !cleaned.is_empty() {
                        if state.page == NavPage::Settings {
                            state.settings_query.push_str(&cleaned);
                        } else {
                            state.query.push_str(&cleaned);
                            refresh_raw_match_cache(state);
                        }
                    }
                    Task::batch([
                        operation::focus(state.search_id.clone()),
                        operation::move_cursor_to_end(state.search_id.clone()),
                    ])
                }
                super::PasteTarget::RawEditor => {
                    if raw.is_empty() {
                        Task::none()
                    } else {
                        Task::done(Message::RawAction(iced::widget::text_editor::Action::Edit(
                            iced::widget::text_editor::Edit::Paste(std::sync::Arc::new(raw)),
                        )))
                    }
                }
            }
        }
        Message::SubmitConsoleCommand => {
            let raw = std::mem::take(&mut state.console_input);
            crate::cache::push_command_history(&state.home, &mut state.console_history, &raw);
            state.console_history_idx = None;
            state.console_history_draft.clear();
            state.console_at_bottom = true;
            run_console_command(state, &raw)
        }
        Message::ConsoleHistoryStep(delta) => {
            let console_visible = state.console_open || state.console_window.is_some();
            if !console_visible || state.console_history.is_empty() {
                return Task::none();
            }
            // Ask Iced directly so Up/Down only steps history when `>` actually has focus.
            operation::is_focused(state.console_input_id.clone())
                .map(move |focused| Message::ConsoleHistoryApply(delta, focused))
        }
        Message::ConsoleHistoryApply(delta, focused) => {
            if !focused || state.console_history.is_empty() {
                return Task::none();
            }
            let len = state.console_history.len();
            if delta < 0 {
                let next_idx = match state.console_history_idx {
                    None => {
                        state.console_history_draft = state.console_input.clone();
                        len - 1
                    }
                    Some(0) => 0,
                    Some(i) => i - 1,
                };
                state.console_history_idx = Some(next_idx);
                state.console_input = state.console_history[next_idx].clone();
            } else {
                let Some(cur) = state.console_history_idx else {
                    return Task::none();
                };
                if cur + 1 < len {
                    let next_idx = cur + 1;
                    state.console_history_idx = Some(next_idx);
                    state.console_input = state.console_history[next_idx].clone();
                } else {
                    state.console_history_idx = None;
                    state.console_input = std::mem::take(&mut state.console_history_draft);
                }
            }
            let move_end = operation::move_cursor_to_end(state.console_input_id.clone());
            if !state.console_at_bottom {
                state.console_at_bottom = true;
                Task::batch([move_end, operation::snap_to_end(state.console_id.clone())])
            } else {
                move_end
            }
        }
        Message::EditBrowser(v) => {
            state.settings.cookies_browser = v;
            persist_settings(state, false)
        }
        Message::ToggleArchiveMode(mode) => {
            state.settings.archive_mode = mode;
            persist_settings(state, false)
        }
        Message::ToggleLightMode(v) => {
            state.settings.light_mode = v;
            persist_settings(state, false)
        }
        Message::TogglePaneBorders(v) => {
            state.settings.show_pane_borders = v;
            state.show_pane_borders = v;
            persist_settings(state, false)
        }
        Message::ToggleStatusCircles(v) => {
            state.settings.show_status_circles = v;
            persist_settings(state, false)
        }
        Message::TogglePlaylistOwner(v) => {
            state.settings.show_playlist_owner = v;
            persist_settings(state, false)
        }
        Message::EditThumbQuality(q) => {
            state.settings.thumb_quality = q.clone();
            super::workers::set_thumb_quality(&q);
            state.track_thumbs.clear();
            state.attempted_disk_thumbs.clear();
            let save_task = persist_settings(state, false);
            let decode_task = spawn_cached_thumbs_decode(state);
            Task::batch([save_task, decode_task])
        }
        Message::ToggleCloseToTray(v) => {
            state.settings.close_to_tray = v;
            persist_settings(state, false)
        }
        Message::EditConsoleMode(mode) => {
            let mut close_win = Task::none();
            state.settings.console_mode = mode.clone();
            if mode != "in_app" {
                state.console_open = false;
            }
            if mode != "window" {
                if let Some(cw) = state.console_window.take() {
                    close_win = window::close(cw);
                }
            }
            let save_task = persist_settings(state, false);
            Task::batch([close_win, save_task])
        }
        Message::EditBgColor(v) => {
            state.settings.bg_color = v;
            state.color_picker_hsv = None;
            persist_settings(state, false)
        }
        Message::EditSurfaceColor(v) => {
            state.settings.surface_color = v;
            state.color_picker_hsv = None;
            persist_settings(state, false)
        }
        Message::EditAccentColor(v) => {
            state.settings.accent_color = v;
            state.color_picker_hsv = None;
            persist_settings(state, false)
        }
        Message::ToggleColorPicker(target) => {
            if state.color_picker_target == Some(target) {
                state.color_picker_target = None;
                state.color_picker_hsv = None;
            } else {
                state.color_picker_target = Some(target);
                state.color_picker_hsv = Some(style::rgb_to_hsv(color_target_current(state, target)));
            }
            Task::none()
        }
        Message::ColorWheelChanged(target, h, s) => {
            let (_, _, v) = state
                .color_picker_hsv
                .unwrap_or_else(|| style::rgb_to_hsv(color_target_current(state, target)));
            state.color_picker_hsv = Some((h, s, v));
            let next = style::hsv_to_rgb(h, s, v);
            set_color_target_hex(state, target, style::format_hex_color(next))
        }
        Message::ColorBrightnessChanged(target, v) => {
            let (h, s, _) = state
                .color_picker_hsv
                .unwrap_or_else(|| style::rgb_to_hsv(color_target_current(state, target)));
            let v = v.clamp(0.0, 1.0);
            state.color_picker_hsv = Some((h, s, v));
            let next = style::hsv_to_rgb(h, s, v);
            set_color_target_hex(state, target, style::format_hex_color(next))
        }
        Message::ResetGuiColors => {
            state.settings.bg_color.clear();
            state.settings.surface_color.clear();
            state.settings.accent_color.clear();
            state.color_picker_hsv = None;
            state.selected_preset = None;
            persist_settings(state, false)
        }
        Message::PresetNameChanged(name) => {
            state.preset_name_input = name;
            Task::none()
        }
        Message::TogglePresetDropdown => {
            state.preset_dropdown_open =
                !state.preset_dropdown_open && !state.gui_cfg.theme_presets.is_empty();
            if state.preset_dropdown_open {
                state.preset_update_open = false;
            } else {
                state.editing_preset = None;
                state.editing_preset_name.clear();
            }
            Task::none()
        }
        Message::TogglePresetUpdateMenu => {
            state.preset_update_open =
                !state.preset_update_open && !state.gui_cfg.theme_presets.is_empty();
            if state.preset_update_open {
                state.preset_dropdown_open = false;
                state.editing_preset = None;
                state.editing_preset_name.clear();
            }
            Task::none()
        }
        Message::PresetMenuHover(hovered) => {
            state.preset_menu_hovered = hovered;
            Task::none()
        }
        Message::ClosePresetMenusIfOutside => {
            if !state.preset_dropdown_open && !state.preset_update_open {
                return Task::none();
            }
            if !state.preset_menu_hovered || state.page != NavPage::Settings {
                state.preset_dropdown_open = false;
                state.preset_update_open = false;
                state.editing_preset = None;
                state.editing_preset_name.clear();
            }
            Task::none()
        }
        Message::SaveThemePreset => {
            let name = state.preset_name_input.trim().to_string();
            if name.is_empty() {
                return Task::none();
            }
            if state
                .gui_cfg
                .theme_presets
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&name))
            {
                return push_err(state, format!("Preset '{name}' already exists"));
            }
            push_preset_undo(state);
            state
                .gui_cfg
                .theme_presets
                .push(current_theme_preset(state, name.clone()));
            state.selected_preset = Some(name.clone());
            state.preset_dropdown_open = false;
            state.preset_update_open = false;
            state.editing_preset = None;
            state.editing_preset_name.clear();
            state.preset_name_input.clear();
            let save_task = persist_settings(state, false);
            Task::batch([save_task, push_highlight(state, format!("Saved color preset '{name}'"))])
        }
        Message::ApplyThemePreset(name) => {
            let Some(preset) = state
                .gui_cfg
                .theme_presets
                .iter()
                .find(|p| p.name == name)
                .cloned()
            else {
                return Task::none();
            };
            state.settings.light_mode = preset.light_mode;
            state.settings.bg_color = preset.bg_color;
            state.settings.surface_color = preset.surface_color;
            state.settings.accent_color = preset.accent_color;
            state.color_picker_hsv = None;
            state.selected_preset = Some(preset.name);
            state.preset_dropdown_open = false;
            state.preset_update_open = false;
            state.editing_preset = None;
            state.editing_preset_name.clear();
            persist_settings(state, false)
        }
        Message::UpdateThemePreset(name) => {
            let Some(idx) = state
                .gui_cfg
                .theme_presets
                .iter()
                .position(|p| p.name == name)
            else {
                return Task::none();
            };
            push_preset_undo(state);
            let kept_name = state.gui_cfg.theme_presets[idx].name.clone();
            state.gui_cfg.theme_presets[idx] = current_theme_preset(state, kept_name.clone());
            state.selected_preset = Some(kept_name.clone());
            state.preset_update_open = false;
            let save_task = persist_settings(state, false);
            Task::batch([
                save_task,
                push_highlight(state, format!("Updated color preset '{kept_name}'")),
            ])
        }
        Message::StartRenamePreset(name) => {
            state.editing_preset = Some(name.clone());
            state.editing_preset_name = name;
            operation::focus(state.preset_rename_input_id.clone())
        }
        Message::PresetRenameChanged(v) => {
            state.editing_preset_name = v;
            Task::none()
        }
        Message::CommitRenamePreset => {
            let Some(old_name) = state.editing_preset.take() else {
                return Task::none();
            };
            let new_name = state.editing_preset_name.trim().to_string();
            state.editing_preset_name.clear();
            if new_name.is_empty() || new_name == old_name {
                return Task::none();
            }
            let duplicate = state
                .gui_cfg
                .theme_presets
                .iter()
                .any(|p| p.name != old_name && p.name.eq_ignore_ascii_case(&new_name));
            if duplicate {
                return push_err(state, format!("Preset '{new_name}' already exists"));
            }
            let Some(idx) = state
                .gui_cfg
                .theme_presets
                .iter()
                .position(|p| p.name == old_name)
            else {
                return Task::none();
            };
            push_preset_undo(state);
            state.gui_cfg.theme_presets[idx].name = new_name.clone();
            if state.selected_preset.as_deref() == Some(old_name.as_str()) {
                state.selected_preset = Some(new_name.clone());
            }
            let save_task = persist_settings(state, false);
            Task::batch([
                save_task,
                push_highlight(state, format!("Renamed preset '{old_name}' to '{new_name}'")),
            ])
        }
        Message::DeleteThemePreset(name) => {
            if !state.gui_cfg.theme_presets.iter().any(|p| p.name == name) {
                return Task::none();
            }
            push_preset_undo(state);
            state.gui_cfg.theme_presets.retain(|p| p.name != name);
            if state.selected_preset.as_deref() == Some(name.as_str()) {
                state.selected_preset = None;
            }
            if state.editing_preset.as_deref() == Some(name.as_str()) {
                state.editing_preset = None;
                state.editing_preset_name.clear();
            }
            if state.gui_cfg.theme_presets.is_empty() {
                state.preset_dropdown_open = false;
                state.preset_update_open = false;
            }
            persist_settings(state, false)
        }
        Message::EditConcurrency(n) => {
            state.settings.download_concurrency = n.max(1);
            persist_settings(state, false)
        }
        Message::InstallRequiredDeps => {
            if state.installing_deps || state.installing_firefox || state.installing_js_runtime {
                return Task::none();
            }
            state.installing_deps = true;
            state.deps_error = None;
            let initial = if state.tool_report.ytdlp.is_none() {
                "Downloading yt-dlp..."
            } else if state.tool_report.ffmpeg.is_none() {
                "Downloading ffmpeg..."
            } else {
                "Downloading Deno..."
            };
            state.deps_status = Some(initial.to_string());
            let (tx, rx) = mpsc::channel();
            state.deps_log_rx = Some(rx);
            let scroll = push_highlight(state, initial);
            let home = state.home.clone();
            let cfg = state.cfg.clone();
            let force_local = state.dev_sandbox && state.dev_sandbox_hide_tools;
            let work = bg_task(
                move || tools::install_required_tools(&home, &cfg, Some(&tx), force_local),
                Message::InstallDepsFinished,
            );
            Task::batch([scroll, work])
        }
        Message::InstallDepsFinished(res) => {
            let drained = drain_live_logs(state);
            state.deps_log_rx = None;
            state.installing_deps = false;
            state.deps_status = None;
            if res.is_ok() {
                if state.cfg.ytdlp_path != "yt-dlp"
                    && tools::find_binary(&state.home, &state.cfg.ytdlp_path).is_none()
                    && tools::find_binary(&state.home, "yt-dlp").is_some()
                {
                    state.cfg.ytdlp_path = "yt-dlp".to_string();
                }
                if state.cfg.ffmpeg_path != "ffmpeg"
                    && tools::find_binary(&state.home, &state.cfg.ffmpeg_path).is_none()
                    && tools::find_binary(&state.home, "ffmpeg").is_some()
                {
                    state.cfg.ffmpeg_path = "ffmpeg".to_string();
                }
                let _ = config::save(&state.home, &state.cfg);
                state.settings = SettingsForm::from_config(&state.home, &state.cfg, &state.gui_cfg);
            }
            refresh_tool_state(state);
            match res {
                Ok(msg) => {
                    state.deps_error = None;
                    let log = push_log_kind(state, msg, style::LogKind::Success);
                    Task::batch([drained, log])
                }
                Err(err) => {
                    state.deps_error = Some(err.clone());
                    let log = push_err(state, format!("Dependency install error: {err}"));
                    Task::batch([drained, log])
                }
            }
        }
        Message::InstallFirefox => {
            if state.installing_deps || state.installing_firefox || state.installing_js_runtime {
                return Task::none();
            }
            state.installing_firefox = true;
            state.deps_error = None;
            state.deps_status = Some("Downloading Firefox...".to_string());
            let scroll = push_highlight(state, "Downloading Firefox...");
            let work = bg_task(tools::install_firefox, Message::InstallFirefoxFinished);
            Task::batch([scroll, work])
        }
        Message::InstallFirefoxFinished(res) => {
            state.installing_firefox = false;
            state.deps_status = None;
            refresh_tool_state(state);
            match res {
                Ok(msg) => {
                    state.deps_error = None;
                    push_highlight(state, msg)
                }
                Err(err) => {
                    state.deps_error = Some(err.clone());
                    push_err(state, format!("Firefox install error: {err}"))
                }
            }
        }
        Message::InstallJsRuntime => {
            if state.installing_deps || state.installing_firefox || state.installing_js_runtime {
                return Task::none();
            }
            state.installing_js_runtime = true;
            state.deps_error = None;
            state.deps_status = Some("Downloading Deno...".to_string());
            let scroll = push_highlight(state, "Downloading Deno...");
            let home = state.home.clone();
            let force_local = state.dev_sandbox && state.dev_sandbox_hide_tools;
            let work = bg_task(
                move || tools::install_js_runtime(&home, None, force_local),
                Message::InstallJsRuntimeFinished,
            );
            Task::batch([scroll, work])
        }
        Message::InstallJsRuntimeFinished(res) => {
            state.installing_js_runtime = false;
            state.deps_status = None;
            refresh_tool_state(state);
            match res {
                Ok(msg) => {
                    state.deps_error = None;
                    push_log_kind(state, msg, style::LogKind::Success)
                }
                Err(err) => {
                    state.deps_error = Some(err.clone());
                    push_err(state, format!("Deno install error: {err}"))
                }
            }
        }
        Message::RecheckDeps => {
            state.deps_error = None;
            refresh_tool_state(state);
            let yt = state.tool_report.ytdlp.is_some();
            let ff = state.tool_report.ffmpeg.is_some();
            let fx = state.tool_report.firefox.is_some();
            let js = state
                .tool_report
                .js_runtime
                .as_ref()
                .map(|(rt, _)| *rt)
                .unwrap_or("missing");
            push_log(
                state,
                format!("Dependency check - yt-dlp: {yt}, ffmpeg: {ff}, firefox: {fx}, js: {js}"),
            )
        }
        Message::DismissDepsPrompt => {
            state.deps_prompt_dismissed = true;
            flush_gui_state(state);
            Task::none()
        }
        Message::NetStatusChecked(is_online) => {
            state.checking_net = false;
            state.last_net_check_at = Instant::now();
            if state.online && !is_online {
                state.online = false;
                if state.busy {
                    if let Some(cancel) = &state.sync_cancel {
                        cancel.store(true, Ordering::Relaxed);
                    }
                }
                push_err(state, "Internet connection lost - waiting to reconnect...")
            } else if !state.online && is_online {
                state.online = true;
                let msg = push_highlight(state, "Internet connection restored - restarting sync from start");
                if state.daemon_alive && state.daemon_running && !state.cfg.playlists.is_empty() {
                    if !state.busy && !state.updating_ytdlp {
                        Task::batch([msg, trigger_daemon_sync(state, None, false)])
                    } else {
                        state.pending_sync = Some(None);
                        msg
                    }
                } else {
                    msg
                }
            } else {
                Task::none()
            }
        }
        Message::OpenUrl(url) => {
            state.context_menu = None;
            tools::open_url(&url);
            Task::none()
        }
        Message::SelectFailureText(id) => {
            state.selected_failure_id = id.clone();
            if id.is_some() {
                operation::focus(state.failure_input_id.clone())
            } else {
                Task::none()
            }
        }
        Message::Ignore => Task::none(),
        _ => unreachable!("routed by update.rs"),
    }
}

pub(super) fn preset_colors_eq(
    preset: &super::persist::ThemePreset,
    light_mode: bool,
    bg_color: &str,
    surface_color: &str,
    accent_color: &str,
) -> bool {
    let pb = style::palette(preset.light_mode);
    let cb = style::palette(light_mode);
    let p_bg = style::parse_hex_color(&preset.bg_color).unwrap_or(pb.main_bg);
    let p_sf = style::parse_hex_color(&preset.surface_color).unwrap_or(pb.tray_bg);
    let p_ac = style::parse_hex_color(&preset.accent_color).unwrap_or(pb.maroon);
    let c_bg = style::parse_hex_color(bg_color).unwrap_or(cb.main_bg);
    let c_sf = style::parse_hex_color(surface_color).unwrap_or(cb.tray_bg);
    let c_ac = style::parse_hex_color(accent_color).unwrap_or(cb.maroon);
    let same = |a: iced::Color, b: iced::Color| {
        (a.r - b.r).abs() < 0.002 && (a.g - b.g).abs() < 0.002 && (a.b - b.b).abs() < 0.002
    };
    preset.light_mode == light_mode && same(p_bg, c_bg) && same(p_sf, c_sf) && same(p_ac, c_ac)
}

fn current_theme_preset(state: &AppState, name: String) -> super::persist::ThemePreset {
    super::persist::ThemePreset {
        name,
        light_mode: state.settings.light_mode,
        bg_color: state.settings.bg_color.trim().to_string(),
        surface_color: state.settings.surface_color.trim().to_string(),
        accent_color: state.settings.accent_color.trim().to_string(),
    }
}

fn push_preset_undo(state: &mut AppState) {
    if state.preset_undo.len() >= 50 {
        state.preset_undo.remove(0);
    }
    state
        .preset_undo
        .push((state.gui_cfg.theme_presets.clone(), state.selected_preset.clone()));
    state.preset_redo.clear();
}

pub(super) fn apply_preset_history(state: &mut AppState, redo: bool) -> Task<Message> {
    let popped = if redo {
        state.preset_redo.pop()
    } else {
        state.preset_undo.pop()
    };
    let Some((presets, selected)) = popped else {
        return Task::none();
    };
    let cur = (
        state.gui_cfg.theme_presets.clone(),
        state.selected_preset.clone(),
    );
    if redo {
        state.preset_undo.push(cur);
    } else {
        state.preset_redo.push(cur);
    }
    state.gui_cfg.theme_presets = presets;
    state.selected_preset =
        selected.filter(|n| state.gui_cfg.theme_presets.iter().any(|p| p.name == *n));
    if state.gui_cfg.theme_presets.is_empty() {
        state.preset_dropdown_open = false;
        state.preset_update_open = false;
    }
    let save_task = persist_settings(state, false);
    let msg = if redo {
        "Redid color preset change"
    } else {
        "Undid color preset change"
    };
    Task::batch([save_task, push_highlight(state, msg.to_string())])
}

fn request_global_dir_change(
    state: &mut AppState,
    kind: crate::sync::MigrateKind,
) -> Task<Message> {
    let (raw_str, fallback, old_cfg_dir) = match kind {
        crate::sync::MigrateKind::Downloads => (
            state.settings.downloads_dir.trim(),
            "library",
            &state.cfg.library_dir,
        ),
        crate::sync::MigrateKind::Playlists => (
            state.settings.playlists_dir.trim(),
            "playlists",
            &state.cfg.playlists_dir,
        ),
    };
    if raw_str.is_empty() {
        return Task::none();
    }
    let new_dir_raw = normalize_setting_dir(&state.home, raw_str, fallback);
    let old_abs = config::resolve_path(&state.home, old_cfg_dir);
    let new_abs = config::resolve_path(&state.home, &new_dir_raw);
    let old_canon = std::fs::canonicalize(&old_abs).unwrap_or_else(|_| old_abs.clone());
    let new_canon = std::fs::canonicalize(&new_abs).unwrap_or_else(|_| new_abs.clone());
    if old_canon == new_canon {
        return Task::none();
    }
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
            match kind {
                crate::sync::MigrateKind::Downloads => {
                    state.settings.downloads_dir = new_abs.display().to_string();
                }
                crate::sync::MigrateKind::Playlists => {
                    state.settings.playlists_dir = new_abs.display().to_string();
                }
            }
            reload_all(state);
            sync_raw_editor_if_visible(state);
            push_highlight(state, msg)
        }
        Err(err) => push_err(state, format!("Failed updating folder: {err}")),
    }
}
