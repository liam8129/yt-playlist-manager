//! Native `iced` GUI entrypoint and top-level message controller.

mod actions;
mod console;
mod console_view;
mod copy;
mod highlight;
mod persist;
mod raw_editor;
mod search_overlay;
mod state;
mod style;
mod tray;
mod update;
mod update_playlists;
mod update_settings;
mod update_sync_push;
mod update_window;
mod views;
mod views_home;
mod views_pages;
mod views_tracks;
mod workers;

use console::*;
pub use state::*;
use workers::*;
use update::update;

use crate::config::{self, Config};
use crate::daemon;
use crate::sync;
use crate::tools;
use iced::mouse;
use iced::widget::{Id, image, svg, text_editor};
use iced::{Color, Element, Event, Font, Subscription, Task, Theme, keyboard, window};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Signals an already-running GUI instance on loopback to focus its window.
fn try_focus_existing_instance(home: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(home.join(daemon::GUI_PORT_FILE)) else {
        return false;
    };
    let Ok(port) = raw.trim().parse::<u16>() else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    stream.write_all(b"FOCUS\n").is_ok()
}

/// Binds an ephemeral loopback port and records it so CLI status/stop and relaunches talk to this window.
fn start_instance_listener(
    home: &Path,
    focus_requested: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
) -> Option<PathBuf> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let port_file = home.join(daemon::GUI_PORT_FILE);
    if let Some(parent) = port_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&port_file, port.to_string()).ok()?;
    let pid = std::process::id();
    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 32];
            if let Ok(n) = stream.read(&mut buf) {
                let cmd = String::from_utf8_lossy(&buf[..n]).trim().to_ascii_uppercase();
                match cmd.as_str() {
                    "FOCUS" => focus_requested.store(true, Ordering::Relaxed),
                    "STATUS" => {
                        let _ = stream.write_all(format!("OK {pid}\n").as_bytes());
                    }
                    "STOP" => {
                        quit_requested.store(true, Ordering::Relaxed);
                        let _ = stream.write_all(b"OK stopping\n");
                    }
                    _ => {}
                }
            }
        }
    });
    Some(port_file)
}

pub fn tint_svg<'a>(handle: &svg::Handle, sz: f32, color: Color) -> Element<'a, Message> {
    svg(handle.clone())
        .width(sz)
        .height(sz)
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}

pub fn run(home: &Path, cfg: &Config) -> Result<(), String> {
    if try_focus_existing_instance(home) {
        return Ok(());
    }
    let started_at = Instant::now();
    let home = home.to_path_buf();
    let cfg = cfg.clone();
    let focus_requested = Arc::new(AtomicBool::new(false));
    let quit_requested = Arc::new(AtomicBool::new(false));
    let instance_port_file = start_instance_listener(
        &home,
        Arc::clone(&focus_requested),
        Arc::clone(&quit_requested),
    );

    let (sf_bytes, default_font) = detect_san_francisco_font();
    let consolas_bytes = detect_consolas_font();
    tray::init();

    let boot_focus = Arc::clone(&focus_requested);
    let boot_quit = Arc::clone(&quit_requested);
    let mut app = iced::daemon(
        move || {
            boot(
                home.clone(),
                cfg.clone(),
                started_at,
                Arc::clone(&boot_focus),
                Arc::clone(&boot_quit),
            )
        },
        update,
        views::view_window,
    )
    .title(|state: &AppState, win_id: window::Id| {
        if Some(win_id) == state.console_window {
            "ypm Console".to_string()
        } else {
            "ypm".to_string()
        }
    })
    .theme(|state: &AppState, _win_id: window::Id| {
        if state.settings.light_mode {
            Theme::Light
        } else {
            Theme::Dark
        }
    })
    .default_font(default_font)
    .subscription(subscription)
    .antialiasing(true);

    if let Some(bytes) = sf_bytes {
        app = app.font(bytes);
    }
    for bytes in consolas_bytes {
        app = app.font(bytes);
    }

    let res = app.run().map_err(|e| format!("GUI error: {e}"));
    tray::shutdown();
    if let Some(port_file) = instance_port_file {
        let _ = std::fs::remove_file(port_file);
    }
    res
}

fn subscription(state: &AppState) -> Subscription<Message> {
    let ticker = Subscription::run(|| {
        iced::stream::channel(16, |mut tx: iced::futures::channel::mpsc::Sender<Message>| async move {
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(450));
                    if tx.is_closed() {
                        break;
                    }
                    let _ = tx.try_send(Message::Tick);
                }
            });
            std::future::pending::<()>().await;
        })
    });

    let events = iced::event::listen_with(|event, _, win_id| match event {
        Event::Window(window::Event::Resized(size)) => {
            Some(Message::WindowResized(win_id, size.width, size.height))
        }
        Event::Window(window::Event::CloseRequested) => Some(Message::CloseWindow(win_id)),
        Event::Window(window::Event::Closed) => Some(Message::WindowClosed(win_id)),
        Event::Window(window::Event::FileHovered(path)) => {
            Some(Message::FileHovered(win_id, path))
        }
        Event::Window(window::Event::FileDropped(path)) => {
            Some(Message::FileDropped(win_id, path))
        }
        Event::Window(window::Event::FilesHoveredLeft) => {
            Some(Message::FilesHoveredLeft(win_id))
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.command()
                && matches!(key, keyboard::Key::Character(ref c) if c.eq_ignore_ascii_case("s")) =>
        {
            Some(Message::SaveRawIfRaw)
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) if modifiers.command()
            && !modifiers.alt()
            && (matches!(key, keyboard::Key::Character(ref c) if c == "`" || c == "~")
                || matches!(key.to_latin(physical_key), Some('`'))) =>
        {
            Some(Message::OpenConsoleSidebar)
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.command()
                && !modifiers.alt()
                && matches!(key, keyboard::Key::Character(ref c) if c.eq_ignore_ascii_case("f")) =>
        {
            Some(Message::FocusSearch)
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.command()
                && !modifiers.alt()
                && !modifiers.shift()
                && matches!(key, keyboard::Key::Character(ref c) if c.eq_ignore_ascii_case("z")) =>
        {
            Some(Message::VisualUndo)
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.command()
                && !modifiers.alt()
                && (matches!(key, keyboard::Key::Character(ref c) if c.eq_ignore_ascii_case("y"))
                    || (modifiers.shift()
                        && matches!(key, keyboard::Key::Character(ref c) if c.eq_ignore_ascii_case("z")))) =>
        {
            Some(Message::VisualRedo)
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::CancelInteractive),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            ..
        }) => Some(Message::ConsoleHistoryStep(-1)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowDown),
            ..
        }) => Some(Message::ConsoleHistoryStep(1)),
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::CursorMoved(position.x, position.y))
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
            Some(Message::ClosePresetMenusIfOutside)
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::StopDrag)
        }
        _ => None,
    });

    let mut subs = vec![ticker, events];
    if tray::is_available() {
        let tray_sub = Subscription::run(|| {
            iced::stream::channel(
                16,
                |mut tx: iced::futures::channel::mpsc::Sender<Message>| async move {
                    if let Some(rx) = tray::take_receiver() {
                        std::thread::spawn(move || {
                            while let Ok((action, clicked_at)) = rx.recv() {
                                if tx.is_closed() {
                                    break;
                                }
                                let _ = tx.try_send(Message::TrayAction(action, clicked_at));
                            }
                        });
                    }
                    std::future::pending::<()>().await;
                },
            )
        });
        subs.push(tray_sub);
    }
    if state.console_window_dragging {
        // Poll at ~22 Hz while dragging the detached console instead of subscribing to per-pixel
        // Window::Moved events, which force full Iced redraws on every pixel of a drag.
        let drag_poll = Subscription::run(|| {
            iced::stream::channel(8, |mut tx: iced::futures::channel::mpsc::Sender<Message>| async move {
                std::thread::spawn(move || {
                    loop {
                        std::thread::sleep(Duration::from_millis(45));
                        if tx.is_closed() {
                            break;
                        }
                        let _ = tx.try_send(Message::DragPollTick);
                    }
                });
                std::future::pending::<()>().await;
            })
        });
        subs.push(drag_poll);
    }
    Subscription::batch(subs)
}

fn boot(
    home: PathBuf,
    cfg: Config,
    started_at: Instant,
    focus_requested: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
) -> (AppState, Task<Message>) {
    let logo_handle = image::Handle::from_bytes(include_bytes!("../../assets/logos/ypm-logo.png").to_vec());
    let icons = Icons::load();
    let saved = persist::load(&home);
    let gui_cfg = persist::load_gui_config(&home);

    let page = match saved.page.as_str() {
        "PlaylistDetail" => NavPage::PlaylistDetail,
        "AddPlaylist" => NavPage::AddPlaylist,
        "Settings" => NavPage::Settings,
        _ => NavPage::PlaylistsHome,
    };
    let active_status = if saved.active_section.is_some() {
        None
    } else {
        saved.active_status
    };
    let mode = if saved.mode == "Raw" {
        ViewMode::Raw
    } else {
        ViewMode::Visual
    };
    let track_layout = if saved.track_layout == "Grid" {
        TrackLayout::Grid
    } else {
        TrackLayout::List
    };

    let console_font = if cfg!(windows) {
        Font::with_name("Consolas")
    } else {
        Font::MONOSPACE
    };

    let interval_mins = cfg
        .sync_interval_minutes
        .max(config::MIN_SYNC_INTERVAL_MINUTES);

    let win_w = saved.window_width.clamp(760.0, 3840.0);
    let win_h = saved.window_height.clamp(460.0, 2160.0);
    let start_pane_borders = gui_cfg.show_pane_borders;
    let start_console_open = if gui_cfg.console_mode == "in_app" && !saved.console_window_open {
        saved.console_open.unwrap_or(true)
    } else {
        false
    };
    let (main_id, open_main) = window::open(window::Settings {
        size: iced::Size::new(win_w, win_h),
        min_size: Some(iced::Size::new(760.0, 460.0)),
        position: window::Position::Centered,
        decorations: false,
        exit_on_close_request: false,
        ..Default::default()
    });
    let init_logs = Vec::new();
    let style_main = open_main.then(move |_| {
        Task::batch([
            window::raw_id::<u64>(main_id).map(Message::ApplyWindowStyle),
            window::maximize(main_id, true),
            window::position(main_id).map(move |pos| Message::WindowPosReady(main_id, pos)),
        ])
    });

    let boot_home = home.clone();
    let mut boot_cfg = cfg.clone();
    let load_work = bg_task(
        move || {
            let discovered = sync::discover_folder_playlists(&boot_home, &mut boot_cfg);
            let ((playlists, downloaded_ids), (report, daemon_status)) = std::thread::scope(|s| {
                let tools_handle = s.spawn(|| {
                    (
                        tools::inspect_tools(&boot_home, &boot_cfg),
                        daemon::status(&boot_home),
                    )
                });
                let ws = load_workspace_data(&boot_home, &boot_cfg);
                let td = tools_handle
                    .join()
                    .unwrap_or_else(|_| (tools::inspect_tools(&boot_home, &boot_cfg), None));
                (ws, td)
            });
            BootPayload {
                cfg_playlists: boot_cfg.playlists,
                discovered,
                playlists,
                downloaded_ids,
                report,
                daemon_status,
            }
        },
        Message::BootReady,
    );

    let wheel_rgba = style::build_color_wheel_rgba(168);
    let color_wheel_handle = image::Handle::from_rgba(168, 168, wheel_rgba);

    let start_daemon_running = !daemon::is_paused(&home);
    let real_home = home.clone();
    let initial_preset = gui_cfg
        .active_preset
        .clone()
        .filter(|n| gui_cfg.theme_presets.iter().any(|p| p.name == *n))
        .or_else(|| {
            gui_cfg
                .theme_presets
                .iter()
                .find(|p| {
                    update_settings::preset_colors_eq(
                        p,
                        gui_cfg.light_mode,
                        &gui_cfg.bg_color,
                        &gui_cfg.surface_color,
                        &gui_cfg.accent_color,
                    )
                })
                .map(|p| p.name.clone())
        });
    let initial_daemon_log_pos = std::fs::metadata(daemon::log_file_path(&home))
        .map(|m| m.len())
        .unwrap_or(0);
    let initial_console_history = crate::cache::load_command_history(&home);
    let mut state = AppState {
        settings: SettingsForm::from_config(&home, &cfg, &gui_cfg),
        color_picker_target: None,
        color_picker_hsv: None,
        preset_name_input: String::new(),
        selected_preset: initial_preset,
        preset_dropdown_open: false,
        preset_update_open: false,
        preset_menu_hovered: false,
        editing_preset: None,
        editing_preset_name: String::new(),
        preset_rename_input_id: Id::unique(),
        preset_undo: Vec::new(),
        preset_redo: Vec::new(),
        color_wheel_handle,
        home,
        real_home,
        dev_sandbox: false,
        dev_break_innertube: false,
        next_sync_at: Instant::now() + Duration::from_secs(interval_mins * 60),
        next_ytdlp_check_at: Instant::now() + tools::YTDLP_UPDATE_INTERVAL,
        cfg,
        gui_cfg,
        mono_font: console_font,
        console_font,
        console_id: Id::unique(),
        console_input_id: Id::unique(),
        console_at_bottom: true,
        console_rev: 0,
        logo_handle,
        icons,
        playlists: Vec::new(),
        downloaded_ids: HashSet::new(),
        track_thumbs: HashMap::new(),
        attempted_thumbs: HashSet::new(),
        attempted_disk_thumbs: HashSet::new(),
        thumbs_decoding: false,
        attempted_meta: HashSet::new(),
        page,
        mode,
        track_layout,
        active_pl: 0,
        active_section: None,
        active_status,
        hovered_gap: None,
        hovered_status_track: None,
        hovered_grid_track: None,
        selected_failure_id: None,
        failure_input_id: Id::unique(),
        hovered_playlist: None,
        add_song_modal: None,
        push_modal: None,
        context_menu: None,
        playlist_context_menu: None,
        daemon_menu: None,
        delete_playlist_modal: None,
        rebuild_playlist_modal: None,
        migrate_paths_modal: None,
        drag_playlist: None,
        drag_playlist_target: None,
        moving_track: None,
        drag_track: None,
        drag_target: None,
        suppress_next_open: false,
        cursor_pos: (0.0, 0.0),
        query: saved.query,
        raw_editor: text_editor::Content::new(),
        raw_history: raw_editor::RawHistory::new(""),
        raw_dirty: false,
        push_diff_editor: text_editor::Content::new(),
        home_scroll_id: Id::unique(),
        sections_scroll_id: Id::unique(),
        tracks_scroll_id: Id::unique(),
        raw_scroll_id: Id::unique(),
        push_diff_scroll_id: Id::unique(),
        settings_scroll_id: Id::unique(),
        search_id: Id::unique(),
        nav_back: Vec::new(),
        nav_forward: Vec::new(),
        doc_undo: Vec::new(),
        doc_redo: Vec::new(),
        home_scroll_y: saved.home_scroll_y.max(0.0),
        sections_scroll_y: saved.sections_scroll_y.max(0.0),
        tracks_scroll_y: saved.tracks_scroll_y.max(0.0),
        raw_scroll_y: saved.raw_scroll_y.max(0.0),
        settings_scroll_y: saved.settings_scroll_y.max(0.0),
        gui_state_dirty: false,
        last_gui_save_at: Instant::now(),
        started_at,
        startup_logged: false,
        boot_loading: true,
        boot_saved_playlist: saved.active_playlist,
        boot_saved_section: saved.active_section,
        pending_scroll_restore: saved.home_scroll_y > 0.0
            || saved.sections_scroll_y > 0.0
            || saved.tracks_scroll_y > 0.0
            || saved.raw_scroll_y > 0.0
            || saved.settings_scroll_y > 0.0,
        raw_match_idx: 0,
        raw_match_count: 0,
        raw_active_match_line: None,
        raw_text_rev: 0,
        raw_max_units: 0,
        raw_dragging: false,
        push_diff_rev: 0,
        push_diff_dragging: false,
        push_diff_match_idx: 0,
        connect_url: String::new(),
        connect_source_of_truth: config::SourceOfTruth::Remote,
        connect_error: None,
        push_preview: None,
        busy: false,
        picking_file: false,
        file_drag_hovered: false,
        updating_ytdlp: false,
        pending_sync: None,
        daemon_alive: false,
        daemon_starting: false,
        daemon_running: start_daemon_running,
        daemon_next_sync_epoch: None,
        daemon_log_pos: initial_daemon_log_pos,
        last_daemon_check_at: Instant::now(),
        live_log_rx: None,
        push_log_rx: None,
        deps_log_rx: None,
        push_executing: false,
        push_progress: None,
        push_warning: None,
        sync_cancel: None,
        focus_requested,
        quit_requested,
        hidden_to_tray: false,
        tool_report: tools::ToolReport {
            ytdlp: None,
            ffmpeg: None,
            firefox: None,
            js_runtime: None,
        },
        missing_tools: Vec::new(),
        installing_deps: false,
        installing_firefox: false,
        installing_js_runtime: false,
        deps_status: None,
        deps_error: None,
        deps_prompt_dismissed: saved.deps_prompt_dismissed,
        online: true,
        checking_net: true,
        last_net_check_at: Instant::now(),
        console_open: start_console_open,
        console_drag_anchor: (0.0, 0.0),
        main_window: Some(main_id),
        console_window: None,
        main_win_pos: None,
        console_win_pos: None,
        console_win_width: 760.0,
        main_maximized: true,
        main_restored_size: (win_w, win_h),
        console_maximized: false,
        console_restored_size: (760.0, 320.0),
        titlebar_drag: None,
        console_window_dragging: false,
        console_snap_hover: false,
        sections_open: saved.sections_open,
        tools_open: saved.tools_open,
        pl_settings_open_for: HashSet::new(),
        pl_tabs: HashMap::new(),
        pl_settings_scroll_id: Id::unique(),
        logs: init_logs,
        console_input: String::new(),
        console_history: initial_console_history,
        console_history_idx: None,
        console_history_draft: String::new(),
        show_pane_borders: start_pane_borders,
        settings_tab: SettingsTab::All,
        settings_query: String::new(),
        rail_width: saved.rail_width.clamp(165.0, 340.0),
        sections_width: saved.sections_width.clamp(210.0, 440.0),
        console_height: saved.console_height.clamp(96.0, (win_h * 0.65).max(180.0)),
        window_width: win_w,
        window_height: win_h,
        dragging: None,
    };
    reset_console_log_file(&state);

    let mut tasks = vec![
        style_main,
        load_work,
        bg_task(sync::has_internet, Message::NetStatusChecked),
    ];
    if saved.console_window_open && state.gui_cfg.console_mode != "terminal" {
        tasks.push(open_console_window(&mut state));
    }
    (state, Task::batch(tasks))
}

#[cfg(test)]
mod tests {
    use super::actions::{clamped_widths_for, clean_failure_reason};

    #[test]
    fn cleans_multiline_ytdlp_failure_to_single_line() {
        let raw = "yt-dlp failed: WARNING: [youtube] test_vid_01: Signature solving failed: missing JS runtime\nWARNING: [youtube] test_vid_01: n challenge solving failed";
        assert_eq!(
            clean_failure_reason(raw),
            "Signature solving failed: missing JS runtime"
        );
    }

    #[test]
    fn song_list_stays_wider_than_sections_on_narrow_windows() {
        for win_w in [760.0_f32, 820.0, 960.0, 1280.0, 1920.0] {
            let (rail, sections) = clamped_widths_for(win_w, 260.0, 400.0);
            let songs = win_w - rail - sections - 12.0;
            assert!(
                songs >= 360.0 - 0.1,
                "win_w={win_w}: songs={songs} fell below minimum"
            );
            assert!(
                songs > sections,
                "win_w={win_w}: songs={songs} should exceed sections={sections}"
            );
        }
    }

    #[test]
    fn toggling_pane_borders_preserves_widget_tree_tags() {
        use iced::advanced::widget::Tree;

        fn collect_tags(tree: &Tree, path: &str, out: &mut Vec<(String, iced::advanced::widget::tree::Tag)>) {
            out.push((path.to_string(), tree.tag));
            for (i, c) in tree.children.iter().enumerate() {
                collect_tags(c, &format!("{path}/{i}"), out);
            }
        }

        let dir = std::env::temp_dir().join(format!("ypm_tree_diff_{}", std::process::id()));
        let (mut state, _) = super::boot(
            dir.clone(),
            crate::config::Config::default(),
            std::time::Instant::now(),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        state.boot_loading = false;
        state.deps_prompt_dismissed = true;
        state.page = super::NavPage::Settings;
        state.console_open = true;
        state.show_pane_borders = false;
        state.settings.show_pane_borders = false;
        let win_id = state.main_window.unwrap_or_else(iced::window::Id::unique);
        let mut t1 = Vec::new();
        {
            let el1 = super::views::view_window(&state, win_id);
            collect_tags(&Tree::new(el1.as_widget()), "root", &mut t1);
        }

        state.show_pane_borders = true;
        state.settings.show_pane_borders = true;
        let mut t2 = Vec::new();
        {
            let el2 = super::views::view_window(&state, win_id);
            collect_tags(&Tree::new(el2.as_widget()), "root", &mut t2);
        }

        let mut diffs = Vec::new();
        for (a, b) in t1.iter().zip(t2.iter()) {
            if a.0 != b.0 || a.1 != b.1 {
                diffs.push((a.0.clone(), b.0.clone(), a.1, b.1));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(diffs.is_empty(), "tree mismatch: len {} vs {}, first diffs: {:?}", t1.len(), t2.len(), &diffs[..diffs.len().min(5)]);
        assert_eq!(t1.len(), t2.len(), "tree node count changed!");
    }

    #[test]
    fn repro_console_and_settings_scroll_reset() {
        use iced::advanced::widget::Tree;

        fn count_scrollable_trees(tree: &Tree, path: &str, out: &mut Vec<(String, iced::advanced::widget::tree::Tag)>) {
            if !matches!(tree.state, iced::advanced::widget::tree::State::None) {
                out.push((path.to_string(), tree.tag));
            }
            for (i, c) in tree.children.iter().enumerate() {
                count_scrollable_trees(c, &format!("{path}/{i}"), out);
            }
        }

        let dir = std::env::temp_dir().join(format!("ypm_repro_scroll_{}", std::process::id()));
        let (mut state, _) = super::boot(
            dir.clone(),
            crate::config::Config::default(),
            std::time::Instant::now(),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        state.boot_loading = false;
        state.deps_prompt_dismissed = true;
        state.page = super::NavPage::PlaylistDetail;
        state.console_open = true;
        state.playlists.push(super::LoadedPlaylist {
            name: "Test".to_string(),
            display_title: "Test".to_string(),
            url: "https://example.com/playlist?list=TEST".to_string(),
            md_path: dir.join("Test.md"),
            file_missing: false,
            owner_name: "Tester".to_string(),
            owner_url: String::new(),
            avatar_handle: None,
            cover_handle: None,
            cover_size: None,
            remote_count: Some(0),
            doc: crate::markdown::PlaylistDoc {
                title: "Test".to_string(),
                url: "https://example.com/playlist?list=TEST".to_string(),
                root_tracks: Vec::new(),
                sections: Vec::new(),
            },
            raw_md: String::new(),
            durations: Default::default(),
            uploaders: Default::default(),
            archived_ids: Default::default(),
            unavailable_ids: Default::default(),
            cached_titles: Default::default(),
            failed_reasons: Default::default(),
            cached_tracks: Vec::new(),
        });
        let win_id = state.main_window.unwrap_or_else(iced::window::Id::unique);

        let mut tree = {
            let el = super::views::view_window(&state, win_id);
            Tree::new(el.as_widget())
        };
        let mut s_before = Vec::new();
        count_scrollable_trees(&tree, "root", &mut s_before);

        // Toggle push modal ON
        state.push_modal = Some(super::PushModal {
            loading: false,
            preview: None,
            error: None,
            executing: false,
            progress: None,
        });
        {
            let el = super::views::view_window(&state, win_id);
            tree.diff(el.as_widget());
        }
        let mut s_after_push = Vec::new();
        count_scrollable_trees(&tree, "root", &mut s_after_push);

        // Toggle pane borders ON while on Settings
        state.push_modal = None;
        state.page = super::NavPage::Settings;
        let mut tree2 = {
            let el = super::views::view_window(&state, win_id);
            Tree::new(el.as_widget())
        };
        let mut st_before = Vec::new();
        count_scrollable_trees(&tree2, "root", &mut st_before);
        state.show_pane_borders = true;
        state.settings.show_pane_borders = true;
        {
            let el = super::views::view_window(&state, win_id);
            tree2.diff(el.as_widget());
        }
        let mut st_after = Vec::new();
        count_scrollable_trees(&tree2, "root", &mut st_after);

        let after_map: std::collections::HashMap<_, _> = s_after_push.iter().cloned().collect();
        let removed: Vec<_> = s_before.iter().filter(|(p, t)| after_map.get(p) != Some(t)).collect();

        let sb_map: std::collections::HashMap<_, _> = st_before.iter().cloned().collect();
        let sa_map: std::collections::HashMap<_, _> = st_after.iter().cloned().collect();
        let st_rem: Vec<_> = st_before.iter().filter(|(p, t)| sa_map.get(p) != Some(t)).collect();
        let st_add: Vec<_> = st_after.iter().filter(|(p, t)| sb_map.get(p) != Some(t)).collect();

        let _ = std::fs::remove_dir_all(&dir);
        let console_removed: Vec<_> = removed.iter().filter(|(p, _)| p.starts_with("root/0/0/2/2/3")).collect();
        assert!(console_removed.is_empty(), "opening Push destroyed console nodes: {console_removed:?}");
        assert!(st_rem.is_empty() && st_add.is_empty(), "toggling borders changed stateful nodes: rem={st_rem:?} add={st_add:?}");
    }

    #[test]
    fn instance_lock_ignores_stale_port_and_focuses_live_listener() {
        let dir = std::env::temp_dir().join(format!("ypm_inst_lock_{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("cache"));
        let port_file = dir.join(crate::daemon::GUI_PORT_FILE);

        // Bind then drop to grab an unused port for the stale-file check.
        let dead_port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(&port_file, dead_port.to_string()).unwrap();
        assert!(!super::try_focus_existing_instance(&dir));

        let focus = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let quit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let created = super::start_instance_listener(
            &dir,
            std::sync::Arc::clone(&focus),
            std::sync::Arc::clone(&quit),
        );
        assert_eq!(created.as_deref(), Some(port_file.as_path()));
        assert_eq!(crate::daemon::gui_status(&dir), Some(std::process::id()));
        assert!(super::try_focus_existing_instance(&dir));

        for _ in 0..40 {
            if focus.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(focus.load(std::sync::atomic::Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_save_update_delete_support_undo_and_redo() {
        let dir = std::env::temp_dir().join(format!("ypm_preset_undo_{}", std::process::id()));
        let (mut state, _) = super::boot(
            dir.clone(),
            crate::config::Config::default(),
            std::time::Instant::now(),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        state.page = super::NavPage::Settings;
        state.settings.accent_color = "#112233".to_string();
        state.preset_name_input = "Sample".to_string();
        let _ = super::update::update(&mut state, super::Message::SaveThemePreset);
        assert_eq!(state.gui_cfg.theme_presets.len(), 1);
        assert_eq!(state.gui_cfg.theme_presets[0].accent_color, "#112233");

        state.settings.accent_color = "#445566".to_string();
        let _ = super::update::update(
            &mut state,
            super::Message::UpdateThemePreset("Sample".to_string()),
        );
        assert_eq!(state.gui_cfg.theme_presets[0].accent_color, "#445566");

        let _ = super::update::update(
            &mut state,
            super::Message::DeleteThemePreset("Sample".to_string()),
        );
        assert!(state.gui_cfg.theme_presets.is_empty());

        // Undo delete -> restores updated preset
        let _ = super::update::update(&mut state, super::Message::VisualUndo);
        assert_eq!(state.gui_cfg.theme_presets.len(), 1);
        assert_eq!(state.gui_cfg.theme_presets[0].accent_color, "#445566");

        // Undo update -> restores original saved preset
        let _ = super::update::update(&mut state, super::Message::VisualUndo);
        assert_eq!(state.gui_cfg.theme_presets[0].accent_color, "#112233");

        // Redo update -> reapplies updated preset
        let _ = super::update::update(&mut state, super::Message::VisualRedo);
        assert_eq!(state.gui_cfg.theme_presets[0].accent_color, "#445566");

        // Blank name does nothing, and duplicate names are rejected with an error log.
        state.preset_name_input.clear();
        let _ = super::update::update(&mut state, super::Message::SaveThemePreset);
        assert_eq!(state.gui_cfg.theme_presets.len(), 1);
        state.preset_name_input = "sample".to_string();
        let _ = super::update::update(&mut state, super::Message::SaveThemePreset);
        assert_eq!(state.gui_cfg.theme_presets.len(), 1);
        assert!(
            state
                .logs
                .last()
                .is_some_and(|l| l.text.contains("already exists"))
        );

        // Save a second preset, then rename it and verify active_preset follows.
        state.settings.accent_color = "#778899".to_string();
        state.preset_name_input = "Slate".to_string();
        let _ = super::update::update(&mut state, super::Message::SaveThemePreset);
        assert_eq!(state.gui_cfg.theme_presets.len(), 2);
        assert_eq!(state.gui_cfg.active_preset.as_deref(), Some("Slate"));

        let _ = super::update::update(
            &mut state,
            super::Message::StartRenamePreset("Slate".to_string()),
        );
        let _ = super::update::update(
            &mut state,
            super::Message::PresetRenameChanged("Ocean".to_string()),
        );
        let _ = super::update::update(&mut state, super::Message::CommitRenamePreset);
        assert_eq!(state.gui_cfg.theme_presets[1].name, "Ocean");
        assert_eq!(state.gui_cfg.active_preset.as_deref(), Some("Ocean"));

        // Clicking outside closes the dropdown only when cursor isn't over it.
        let _ = super::update::update(&mut state, super::Message::TogglePresetDropdown);
        assert!(state.preset_dropdown_open);
        let _ = super::update::update(&mut state, super::Message::PresetMenuHover(true));
        let _ = super::update::update(&mut state, super::Message::ClosePresetMenusIfOutside);
        assert!(state.preset_dropdown_open);
        let _ = super::update::update(&mut state, super::Message::PresetMenuHover(false));
        let _ = super::update::update(&mut state, super::Message::ClosePresetMenusIfOutside);
        assert!(!state.preset_dropdown_open);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
