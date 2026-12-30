//! In-app console log buffer, file persistence, live event drain, and commands.

use super::actions::{refresh_tool_state, reload_all, sync_raw_editor_if_visible};
use super::persist;
use super::state::{AppState, LogLine, Message, NavPage, SettingsForm};
use super::style;
use super::update;
use super::workers::{bg_task, spawn_cached_thumbs_decode, spawn_media_backfill, trigger_daemon_sync};
use crate::cache;
use crate::cli::{self, Command};
use crate::commands;
use crate::config;
use crate::daemon;
use crate::sync;
use iced::widget::operation;
use iced::{Point, Task, window};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(super) fn console_log_file_path(home: &Path) -> PathBuf {
    cache::logs_dir(home).join("console.log")
}

pub(super) fn reset_console_log_file(state: &AppState) {
    let path = console_log_file_path(&state.home);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body: String = state
        .logs
        .iter()
        .map(|l| format!("{}\n", cli::strip_ansi(&l.text)))
        .collect();
    let _ = fs::write(path, body);
}

pub(super) fn push_log_entry(state: &mut AppState, entry: LogLine) -> Task<Message> {
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(console_log_file_path(&state.home))
    {
        let plain = cli::strip_ansi(&entry.text);
        let _ = std::io::Write::write_all(&mut f, format!("{plain}\n").as_bytes());
    }
    state.logs.push(entry);
    if state.logs.len() > 250 {
        let excess = state.logs.len() - 250;
        state.logs.drain(0..excess);
    }
    state.console_rev = state.console_rev.wrapping_add(1);
    if (state.console_open || state.console_window.is_some()) && state.console_at_bottom {
        operation::snap_to_end(state.console_id.clone())
    } else {
        Task::none()
    }
}

pub(super) fn push_log(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Info)
}

pub(super) fn push_log_kind(
    state: &mut AppState,
    line: impl Into<String>,
    kind: style::LogKind,
) -> Task<Message> {
    push_log_entry(
        state,
        LogLine {
            text: line.into(),
            kind,
            track_id: None,
        },
    )
}

pub(super) fn push_err(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Error)
}

pub(super) fn push_highlight(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Highlight)
}

pub(super) fn mark_track_downloaded(state: &mut AppState, video_id: &str) {
    state.downloaded_ids.insert(video_id.to_string());
    if let Some(entry) = state
        .logs
        .iter_mut()
        .rev()
        .find(|l| l.track_id.as_deref() == Some(video_id))
    {
        entry.kind = style::LogKind::Success;
    }
}

pub(super) fn drain_live_logs(state: &mut AppState) -> Task<Message> {
    let mut buffered = Vec::new();
    if let Some(rx) = &state.live_log_rx {
        while let Ok(ev) = rx.try_recv() {
            buffered.push(ev);
        }
    }
    let mut scroll = Task::none();
    let mut meta_synced = false;
    for ev in buffered {
        match ev {
            sync::SyncEvent::Log(line) => {
                scroll = push_log(state, line);
            }
            sync::SyncEvent::MetadataSynced => {
                meta_synced = true;
            }
            sync::SyncEvent::TrackDownloading { video_id, text } => {
                scroll = push_log_entry(
                    state,
                    LogLine {
                        text,
                        kind: style::LogKind::Info,
                        track_id: Some(video_id),
                    },
                );
            }
            sync::SyncEvent::TrackDownloaded { video_id } => {
                mark_track_downloaded(state, &video_id);
            }
            sync::SyncEvent::TrackFailed { text } => {
                scroll = push_err(state, text);
            }
            sync::SyncEvent::NetworkLost => {
                if state.online {
                    state.online = false;
                    scroll = push_err(state, "Internet connection lost - waiting to reconnect...");
                }
            }
        }
    }
    let meta_task = if meta_synced {
        reload_all(state);
        sync_raw_editor_if_visible(state);
        Task::batch([spawn_cached_thumbs_decode(state), spawn_media_backfill(state)])
    } else {
        Task::none()
    };
    let mut push_lines = Vec::new();
    if let Some(rx) = &state.push_log_rx {
        while let Ok(line) = rx.try_recv() {
            push_lines.push(line);
        }
    }
    for line in push_lines {
        state.push_progress = Some(line.clone());
        if let Some(m) = &mut state.push_modal {
            m.progress = Some(line.clone());
        }
        scroll = push_log(state, line);
    }
    let mut deps_lines = Vec::new();
    if let Some(rx) = &state.deps_log_rx {
        while let Ok(line) = rx.try_recv() {
            deps_lines.push(line);
        }
    }
    for line in deps_lines {
        if line.starts_with("Installed ") {
            refresh_tool_state(state);
        }
        state.deps_status = Some(line.clone());
        scroll = push_log(state, line);
    }
    let daemon_task = drain_daemon_log(state);
    Task::batch([scroll, meta_task, daemon_task])
}

pub(super) fn drain_daemon_log(state: &mut AppState) -> Task<Message> {
    let path = daemon::log_file_path(&state.home);
    let Ok(mut file) = fs::File::open(&path) else {
        return Task::none();
    };
    let Ok(meta) = file.metadata() else {
        return Task::none();
    };
    let len = meta.len();
    if len < state.daemon_log_pos {
        state.daemon_log_pos = 0;
    }
    if len == state.daemon_log_pos {
        return Task::none();
    }
    let to_read = (len - state.daemon_log_pos).min(64 * 1024) as usize;
    if file.seek(SeekFrom::Start(state.daemon_log_pos)).is_err() {
        return Task::none();
    }
    let mut buf = vec![0u8; to_read];
    let Ok(n) = file.read(&mut buf) else {
        return Task::none();
    };
    let slice = &buf[..n];
    let Some(last_nl) = slice.iter().rposition(|&b| b == b'\n') else {
        return Task::none();
    };
    state.daemon_log_pos += (last_nl + 1) as u64;
    let chunk = String::from_utf8_lossy(&slice[..=last_nl]);
    let mut added = false;
    let mut should_reload = false;
    for raw_line in chunk.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let kind = if lower.contains("[failed]")
            || lower.contains("sync cycle error:")
            || lower.contains("error:")
            || lower.contains("failed:")
            || lower.starts_with("failed ")
        {
            should_reload = true;
            style::LogKind::Error
        } else if line.contains("Downloaded:") {
            should_reload = true;
            style::LogKind::Success
        } else if line.contains("Deleted:") {
            should_reload = true;
            style::LogKind::Error
        } else if line.contains("Downloading:") {
            should_reload = true;
            style::LogKind::Info
        } else if line.starts_with("Scheduled pull started")
            || line.starts_with("Manual pull started")
            || line.starts_with("Resuming scheduled pull")
        {
            style::LogKind::Highlight
        } else {
            style::LogKind::Info
        };
        let track_id = line
            .rsplit_once('(')
            .and_then(|(_, tail)| tail.strip_suffix(')'))
            .filter(|id| {
                id.len() == 11
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .map(str::to_string);
        state.logs.push(LogLine {
            text: line.to_string(),
            kind,
            track_id,
        });
        added = true;
    }
    if !added {
        return Task::none();
    }
    if state.logs.len() > 250 {
        let excess = state.logs.len() - 250;
        state.logs.drain(0..excess);
    }
    state.console_rev = state.console_rev.wrapping_add(1);
    let scroll = if (state.console_open || state.console_window.is_some()) && state.console_at_bottom
    {
        operation::snap_to_end(state.console_id.clone())
    } else {
        Task::none()
    };
    if should_reload {
        reload_all(state);
        sync_raw_editor_if_visible(state);
        Task::batch([scroll, spawn_cached_thumbs_decode(state), spawn_media_backfill(state)])
    } else {
        scroll
    }
}

pub(super) fn docked_console_size(state: &AppState) -> (f32, f32) {
    let border_gap = if state.gui_cfg.show_pane_borders { 6.0 } else { 0.0 };
    let w = (state.window_width - state.rail_width - border_gap).max(420.0);
    let h = state.console_height.max(220.0);
    (w, h)
}

pub(super) fn open_console_window(state: &mut AppState) -> Task<Message> {
    let size = if state.console_restored_size.0 >= 420.0 && state.console_restored_size.1 >= 220.0 {
        state.console_restored_size
    } else {
        docked_console_size(state)
    };
    open_console_window_at(state, None, Some(size))
}

pub(super) fn open_console_window_at(
    state: &mut AppState,
    pos: Option<Point>,
    size: Option<(f32, f32)>,
) -> Task<Message> {
    if let Some(id) = state.console_window {
        return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
    }
    let (win_w, win_h) = size.unwrap_or_else(|| docked_console_size(state));
    let win_w = win_w.max(420.0);
    let win_h = win_h.max(220.0);
    let position = match pos {
        Some(pt) => window::Position::Specific(pt),
        None => window::Position::Centered,
    };
    let (id, open_task) = window::open(window::Settings {
        size: iced::Size::new(win_w, win_h),
        min_size: Some(iced::Size::new(420.0, 220.0)),
        position,
        decorations: false,
        ..Default::default()
    });
    state.console_window = Some(id);
    state.console_win_width = win_w;
    state.console_restored_size = (win_w, win_h);
    state.console_snap_hover = false;
    let style_task = open_task.then(move |_| window::raw_id::<u64>(id).map(Message::ApplyWindowStyle));
    Task::batch([style_task, operation::snap_to_end(state.console_id.clone())])
}

pub(super) fn is_console_in_dock_zone(state: &AppState, cx: f32, cy: f32) -> bool {
    let Some((mx, my)) = state.main_win_pos else {
        return false;
    };
    let center_x = cx + state.console_win_width * 0.5;
    let dock_top = my + state.window_height - state.console_height - 56.0;
    let dock_bottom = my + state.window_height + 64.0;
    let in_x = center_x >= mx + state.rail_width * 0.5 && center_x <= mx + state.window_width;
    let in_y = cy >= dock_top && cy <= dock_bottom;
    in_x && in_y
}

pub(super) fn dock_console_window(state: &mut AppState) -> Task<Message> {
    let close_task = match state.console_window.take() {
        Some(cw) => window::close(cw),
        None => Task::none(),
    };
    state.console_window_dragging = false;
    state.console_snap_hover = false;
    state.console_open = true;
    state.gui_state_dirty = true;
    Task::batch([close_task, operation::snap_to_end(state.console_id.clone())])
}

pub(super) fn run_console_command(state: &mut AppState, raw: &str) -> Task<Message> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Task::none();
    }
    let echo = push_log(state, format!("> {trimmed}"));
    if trimmed.eq_ignore_ascii_case("/dev") {
        state.dev_mode = !state.dev_mode;
        if state.dev_mode {
            return Task::batch([
                echo,
                push_highlight(state, "Dev mode enabled (type /dev --help for commands, or /dev to exit)."),
            ]);
        }
        return Task::batch([echo, push_log(state, "Dev mode disabled.")]);
    }
    let effective = if state.dev_mode {
        let first = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            first.as_str(),
            "sandbox" | "innertube" | "dump-ytdlp" | "dump-innertube" | "refresh-images"
        ) {
            format!("/dev {trimmed}")
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };
    let parsed = match cli::parse_line(&effective) {
        Ok(cmd) => cmd,
        Err(err) => return Task::batch([echo, push_err(state, err)]),
    };

    let res_task = match parsed {
        Command::Help(topic) => {
            let text = cli::format_help(topic.as_deref(), true);
            push_log(state, text.trim_end().to_string())
        }
        Command::Sync { target, force, .. } => {
            if !state.daemon_alive {
                push_log(
                    state,
                    "Daemon is not running. Start it to pull.",
                )
            } else if !state.daemon_running {
                push_log(
                    state,
                    "Daemon is paused. Resume it to pull.",
                )
            } else {
                match target.as_deref() {
                    Some(name) => match config::resolve_playlist(&state.cfg, name) {
                        Ok(pl) => trigger_daemon_sync(state, Some(pl.name.clone()), force),
                        Err(err) => push_err(state, err),
                    },
                    None => trigger_daemon_sync(state, None, force),
                }
            }
        }
        Command::Connect { url, source } => {
            let cleaned = url.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string();
            if cleaned.is_empty() {
                push_err(state, "Enter a playlist URL or valid .md file path.")
            } else if state.busy {
                push_err(state, "A sync or connect job is already running.")
            } else {
                let is_local_md = sync::looks_like_local_md_input(&cleaned);
                let chosen_mode = source.unwrap_or(config::SourceOfTruth::Remote);
                let needs_remote = !is_local_md || chosen_mode != config::SourceOfTruth::Local;
                if needs_remote && state.updating_ytdlp {
                    push_err(state, "Checking yt-dlp updates - please wait a moment and try again.")
                } else {
                    state.busy = true;
                    let (tx, rx) = std::sync::mpsc::channel();
                    state.live_log_rx = Some(rx);
                    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    state.sync_cancel = Some(cancel.clone());
                    let home = state.home.clone();
                    let mut cfg = state.cfg.clone();
                    let start_log = push_log(state, format!("Connecting {cleaned}..."));
                    let work = bg_task(
                        move || {
                            if is_local_md && chosen_mode == config::SourceOfTruth::Local {
                                let (mut pl, msg) = sync::register_existing_md(
                                    &home,
                                    &mut cfg,
                                    Path::new(&cleaned),
                                )?;
                                let target_url = sync::normalize_playlist_url(&pl.url);
                                if let Some(entry) = cfg
                                    .playlists
                                    .iter_mut()
                                    .find(|p| sync::normalize_playlist_url(&p.url) == target_url)
                                {
                                    entry.source_of_truth = chosen_mode;
                                    pl.source_of_truth = chosen_mode;
                                }
                                config::save(&home, &cfg)?;
                                Ok((pl, msg))
                            } else if is_local_md {
                                sync::connect_local_md(
                                    &home,
                                    &mut cfg,
                                    Path::new(&cleaned),
                                    chosen_mode,
                                    Some(&tx),
                                    Some(&cancel),
                                )
                            } else {
                                let (mut pl, msg) = sync::connect_url_only(
                                    &home,
                                    &mut cfg,
                                    &cleaned,
                                    Some(&tx),
                                    Some(&cancel),
                                )?;
                                if chosen_mode != config::SourceOfTruth::Remote {
                                    let target_url = sync::normalize_playlist_url(&pl.url);
                                    if let Some(entry) = cfg.playlists.iter_mut().find(|p| {
                                        sync::normalize_playlist_url(&p.url) == target_url
                                    }) {
                                        entry.source_of_truth = chosen_mode;
                                        pl.source_of_truth = chosen_mode;
                                    }
                                    config::save(&home, &cfg)?;
                                }
                                Ok((pl, msg))
                            }
                        },
                        Message::ConnectFinished,
                    );
                    Task::batch([start_log, work])
                }
            }
        }
        Command::Reload => reload_config_and_state(state),
        Command::Pause => {
            if !state.daemon_alive {
                push_log(
                    state,
                    "Daemon is not running. Click Daemon to start it.",
                )
            } else if state.daemon_running {
                update(state, Message::DaemonAction(super::state::DaemonAction::Pause))
            } else {
                push_log(state, "Already paused.")
            }
        }
        Command::Resume => {
            if !state.daemon_alive {
                push_log(
                    state,
                    "Daemon is not running. Click Daemon to start it.",
                )
            } else if !state.daemon_running {
                update(state, Message::DaemonAction(super::state::DaemonAction::Resume))
            } else {
                push_log(state, "Already running.")
            }
        }
        Command::Stop { gui, all } => {
            let stop_daemon = all || !gui;
            let stop_gui = all || gui;
            if stop_daemon && stop_gui {
                let home = state.home.clone();
                let start_log = push_log(state, "Stopping daemon and GUI...");
                let work = bg_task(
                    move || {
                        let mut lines = Vec::new();
                        if crate::daemon::stop(&home)? {
                            lines.push("Daemon stopped.".to_string());
                        } else {
                            lines.push("Daemon is not running.".to_string());
                        }
                        Ok(lines)
                    },
                    |result| Message::ConsoleCmdFinished {
                        result,
                        reload_after: false,
                        is_check: false,
                        quit_after: true,
                    },
                );
                Task::batch([start_log, work])
            } else if stop_gui {
                super::update_window::handle_window(
                    state,
                    Message::TrayAction(super::tray::TrayAction::Quit, std::time::Instant::now()),
                )
            } else {
                update(state, Message::DaemonAction(super::state::DaemonAction::Stop))
            }
        }
        Command::Clear => {
            state.logs.clear();
            state.console_rev = state.console_rev.wrapping_add(1);
            reset_console_log_file(state);
            Task::none()
        }
        Command::Exit => {
            state.console_open = false;
            state.console_window_dragging = false;
            state.console_snap_hover = false;
            state.gui_state_dirty = true;
            match state.console_window.take() {
                Some(cw) => window::close(cw),
                None => Task::none(),
            }
        }
        Command::Gui => push_log(state, "Already inside the GUI."),
        Command::Console { .. } => push_log(state, "Already inside ypm console."),
        // Hidden developer helper (intentionally omitted from `help`).
        Command::Dev { sub, param } => run_dev_command(state, sub.as_deref(), param.as_deref()),
        other => {
            let reload_after = matches!(
                other,
                Command::Delete { .. } | Command::Migrate { .. } | Command::Push { .. }
            );
            let is_check = matches!(other, Command::Check | Command::Install { .. });
            let home = state.home.clone();
            let mut cfg = state.cfg.clone();
            bg_task(
                move || commands::run(&home, &mut cfg, other, false, true),
                move |result| Message::ConsoleCmdFinished {
                    result,
                    reload_after,
                    is_check,
                    quit_after: false,
                },
            )
        }
    };
    Task::batch([echo, res_task])
}

fn sandboxes_root(real_home: &Path) -> PathBuf {
    real_home.with_file_name(".ypm-dev-sandbox")
}

fn sandbox_profile_home(real_home: &Path, name: &str) -> PathBuf {
    sandboxes_root(real_home).join(config::sanitize_name(name))
}

fn list_sandbox_profiles(real_home: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(sandboxes_root(real_home)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir() && e.path().join("config.toml").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn reload_config_and_state(state: &mut AppState) -> Task<Message> {
    let cfg = match config::load_or_create(&state.home) {
        Ok(c) => c,
        Err(err) => {
            return push_err(
                state,
                format!("Failed reloading config.toml (keeping current config): {err}"),
            );
        }
    };
    let prev_active_name = state.playlists.get(state.active_pl).map(|p| p.name.clone());
    state.cfg = cfg;
    state.gui_cfg = persist::load_gui_config(&state.home);
    state.selected_preset = state.gui_cfg.active_preset.clone();
    state.settings = SettingsForm::from_config(&state.home, &state.cfg, &state.gui_cfg);
    reload_all(state);
    if let Some(name) = prev_active_name {
        if let Some(idx) = state.playlists.iter().position(|p| p.name == name) {
            state.active_pl = idx;
        } else {
            state.active_pl = state.active_pl.min(state.playlists.len().saturating_sub(1));
            if state.playlists.is_empty() && state.page == NavPage::PlaylistDetail {
                state.page = NavPage::PlaylistsHome;
            }
        }
    }
    state.active_section = state.active_section.filter(|&idx| {
        state
            .playlists
            .get(state.active_pl)
            .is_some_and(|p| idx < p.doc.sections.len())
    });
    sync_raw_editor_if_visible(state);
    refresh_tool_state(state);
    let thumb_task = spawn_cached_thumbs_decode(state);

    let msg = if state.busy && state.daemon_running {
        state.pending_sync = Some(None);
        if let Some(cancel) = &state.sync_cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        push_highlight(
            state,
            "Reloaded config & playlists; restarting active sync with new settings...",
        )
    } else {
        push_highlight(
            state,
            format!("Reloaded config & playlists ({} playlist(s)).", state.playlists.len()),
        )
    };
    Task::batch([thumb_task, msg])
}

fn switch_profile(
    state: &mut AppState,
    target_home: PathBuf,
    is_sandbox: bool,
    hide_tools: bool,
) -> Task<Message> {
    state.home = target_home;
    state.dev_sandbox = is_sandbox;
    state.dev_sandbox_hide_tools = is_sandbox && hide_tools;
    state.cfg = config::load_or_create(&state.home).unwrap_or_default();
    state.gui_cfg = persist::load_gui_config(&state.home);
    state.settings = SettingsForm::from_config(&state.home, &state.cfg, &state.gui_cfg);
    state.active_pl = 0;
    state.active_section = None;
    state.active_status = None;
    state.page = NavPage::PlaylistsHome;
    state.deps_prompt_dismissed = persist::load(&state.home).deps_prompt_dismissed;
    state.push_preview = None;
    state.push_modal = None;
    state.push_warning = None;
    state.context_menu = None;
    state.track_thumbs.clear();
    state.attempted_thumbs.clear();
    state.attempted_disk_thumbs.clear();
    reload_all(state);
    refresh_tool_state(state);
    push_highlight(
        state,
        if is_sandbox {
            let deps_note = if hide_tools {
                "system PATH tools hidden"
            } else {
                "using system tools"
            };
            format!("Switched to dev sandbox ({}) - {deps_note}", state.home.display())
        } else {
            format!("Switched back to real user ({})", state.home.display())
        },
    )
}

fn parse_sandbox_name_and_deps(raw: &str) -> (String, bool) {
    let mut use_system_deps = false;
    let mut parts = Vec::new();
    for tok in raw.split_whitespace() {
        if tok.eq_ignore_ascii_case("deps") {
            use_system_deps = true;
        } else {
            parts.push(tok);
        }
    }
    (parts.join(" "), use_system_deps)
}

fn run_dev_command(state: &mut AppState, sub: Option<&str>, param: Option<&str>) -> Task<Message> {
    match sub {
        Some("sandbox") => {
            let arg = param.map(str::trim).unwrap_or("");
            if arg.eq_ignore_ascii_case("list") {
                let profiles = list_sandbox_profiles(&state.real_home);
                if profiles.is_empty() {
                    return push_log(state, "No sandbox profiles yet. Run `sandbox create <name> [deps]`.");
                }
                let active_dir = state.dev_sandbox.then(|| state.home.clone());
                let lines: Vec<String> = profiles
                    .into_iter()
                    .map(|name| {
                        let path = sandbox_profile_home(&state.real_home, &name);
                        let mark = if active_dir.as_deref() == Some(path.as_path()) {
                            "* "
                        } else {
                            "  "
                        };
                        format!("{mark}{name}")
                    })
                    .collect();
                let mut tasks = vec![push_log(state, "Sandbox profiles:")];
                for line in lines {
                    tasks.push(push_log(state, line));
                }
                return Task::batch(tasks);
            }

            let (first, rest) = arg
                .split_once(char::is_whitespace)
                .map(|(a, b)| (a, b.trim()))
                .unwrap_or((arg, ""));

            if first.eq_ignore_ascii_case("delete") || first.eq_ignore_ascii_case("rm") {
                if state.busy || state.updating_ytdlp || state.push_executing {
                    return push_err(state, "Wait for active tasks to finish before deleting sandboxes.");
                }
                if rest.is_empty() {
                    return push_err(state, "Usage: sandbox delete <name|--all>");
                }
                if rest.eq_ignore_ascii_case("--all") {
                    let root = sandboxes_root(&state.real_home);
                    let back = if state.dev_sandbox {
                        switch_profile(state, state.real_home.clone(), false, false)
                    } else {
                        Task::none()
                    };
                    let msg = match fs::remove_dir_all(&root) {
                        Ok(()) => push_highlight(state, format!("Deleted all sandbox profiles ({})", root.display())),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            push_log(state, "No sandbox profiles exist.")
                        }
                        Err(e) => push_err(state, format!("Failed deleting sandboxes: {e}")),
                    };
                    return Task::batch([back, msg]);
                }
                let safe = config::sanitize_name(rest);
                let target_dir = sandbox_profile_home(&state.real_home, &safe);
                let back = if state.dev_sandbox && state.home == target_dir {
                    switch_profile(state, state.real_home.clone(), false, false)
                } else {
                    Task::none()
                };
                let msg = match fs::remove_dir_all(&target_dir) {
                    Ok(()) => push_highlight(state, format!("Deleted sandbox profile '{safe}' ({})", target_dir.display())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        push_log(state, format!("Sandbox profile '{safe}' does not exist."))
                    }
                    Err(e) => push_err(state, format!("Failed deleting sandbox '{safe}': {e}")),
                };
                return Task::batch([back, msg]);
            }

            if state.busy || state.updating_ytdlp || state.push_executing {
                return push_err(state, "Wait for active tasks to finish before switching profile.");
            }

            if first.eq_ignore_ascii_case("create") {
                let (name, use_system_deps) = parse_sandbox_name_and_deps(rest);
                if name.is_empty() {
                    return push_err(state, "Usage: sandbox create <name> [deps]");
                }
                let dir = sandbox_profile_home(&state.real_home, &name);
                return switch_profile(state, dir, true, !use_system_deps);
            }

            let (profile_name, use_system_deps) = parse_sandbox_name_and_deps(arg);
            let hide_tools = !use_system_deps;
            if profile_name.is_empty() {
                if state.dev_sandbox && !use_system_deps {
                    switch_profile(state, state.real_home.clone(), false, false)
                } else if state.dev_sandbox && use_system_deps {
                    let dir = state.home.clone();
                    switch_profile(state, dir, true, false)
                } else {
                    let dir = sandbox_profile_home(&state.real_home, "default");
                    switch_profile(state, dir, true, hide_tools)
                }
            } else {
                let dir = sandbox_profile_home(&state.real_home, &profile_name);
                if !dir.join("config.toml").is_file() {
                    return push_err(
                        state,
                        format!("Sandbox profile '{profile_name}' not found. Run `sandbox create {profile_name} [deps]`."),
                    );
                }
                if state.dev_sandbox
                    && state.home == dir
                    && state.dev_sandbox_hide_tools == hide_tools
                {
                    switch_profile(state, state.real_home.clone(), false, false)
                } else {
                    switch_profile(state, dir, true, hide_tools)
                }
            }
        }
        Some("innertube") => {
            state.dev_break_innertube = !state.dev_break_innertube;
            if state.dev_break_innertube {
                state.push_warning = Some(
                    "InnerTube rejected the edit (STATUS_FAILED) - check Firefox sign-in or YouTube availability."
                        .to_string(),
                );
                push_err(state, "Simulated InnerTube failure ENABLED (/dev innertube to restore)")
            } else {
                state.push_warning = None;
                push_highlight(state, "Simulated InnerTube failure DISABLED")
            }
        }
        Some(cmd_name @ ("dump-ytdlp" | "dump-innertube")) => {
            let cmd = Command::Dev {
                sub: Some(cmd_name.to_string()),
                param: param.map(str::to_string),
            };
            let home = state.home.clone();
            let mut cfg = state.cfg.clone();
            let start_log = push_log(state, format!("Running /dev {cmd_name}..."));
            let work = bg_task(
                move || commands::run(&home, &mut cfg, cmd, false, true),
                |result| Message::ConsoleCmdFinished {
                    result,
                    reload_after: false,
                    is_check: false,
                    quit_after: false,
                },
            );
            Task::batch([start_log, work])
        }
        Some("refresh-images") => {
            let cmd = Command::Dev {
                sub: Some("refresh-images".to_string()),
                param: param.map(str::to_string),
            };
            match commands::run(&state.home, &mut state.cfg, cmd, false, true) {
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
            }
        }
        _ => {
            let tasks: Vec<Task<Message>> = commands::dev_help_lines()
                .into_iter()
                .map(|line| push_log(state, line))
                .collect();
            Task::batch(tasks)
        }
    }
}
