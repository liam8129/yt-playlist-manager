//! Native `iced` GUI entrypoint.

mod highlight;
mod persist;
mod raw_editor;
mod style;
mod views;
mod views_home;
mod views_pages;
mod views_tracks;

use crate::cache;
use crate::config::{self, Config, sanitize_name};
use crate::daemon;
use crate::markdown::{self, PlaylistDoc};
use crate::push::{self, PushPreview};
use crate::sync;
use crate::tools;
use iced::mouse;
use iced::widget::{Id, image, operation, svg, text_editor};
use iced::{Color, Element, Event, Font, Point, Subscription, Task, Theme, keyboard, window};
use persist::{SavedGuiState, StatusFilter};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPage {
    PlaylistsHome,
    PlaylistDetail,
    AddPlaylist,
    #[allow(dead_code)]
    Push,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Visual,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackLayout {
    List,
    Grid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavSnapshot {
    pub page: NavPage,
    pub active_pl: usize,
    pub active_section: Option<usize>,
    pub active_status: Option<StatusFilter>,
    pub mode: ViewMode,
    pub track_layout: TrackLayout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTarget {
    Home,
    Sections,
    Tracks,
    Raw,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPane {
    Rail,
    Sections,
    Console,
    ConsoleDockDrag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorTarget {
    Bg,
    Surface,
    Accent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    All,
    Dependencies,
    Sync,
    Paths,
    Appearance,
    Shortcuts,
}

#[derive(Debug, Clone)]
pub struct AddSongModal {
    pub playlist_idx: usize,
    pub section_idx: Option<usize>,
    pub item_idx: usize,
    pub section_name: String,
    pub input: String,
    pub error: Option<String>,
    pub submitting: bool,
}

#[derive(Debug, Clone)]
pub struct PushModal {
    pub loading: bool,
    pub preview: Option<PushPreview>,
    pub error: Option<String>,
    pub executing: bool,
    pub progress: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TrackContextMenu {
    pub playlist_idx: usize,
    pub section_idx: Option<usize>,
    pub item_idx: usize,
    pub track_num: usize,
    pub id: String,
    pub title: String,
    pub is_pending: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone)]
pub struct MovingTrack {
    pub playlist_idx: usize,
    pub section_idx: Option<usize>,
    pub item_idx: usize,
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct DragTrack {
    pub playlist_idx: usize,
    pub section_idx: Option<usize>,
    pub item_idx: usize,
    pub title: String,
    pub url: String,
    pub start: (f32, f32),
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct PlaylistContextMenu {
    pub playlist_idx: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone)]
pub struct DeletePlaylistModal {
    pub playlist_idx: usize,
    pub name: String,
    pub inside_playlists_dir: bool,
    pub delete_md: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DragPlaylist {
    pub playlist_idx: usize,
    pub name: String,
    pub start: (f32, f32),
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct LoadedPlaylist {
    pub name: String,
    pub url: String,
    pub md_path: PathBuf,
    pub file_missing: bool,
    pub owner_name: String,
    pub owner_url: String,
    pub avatar_handle: Option<image::Handle>,
    pub cover_handle: Option<image::Handle>,
    #[allow(dead_code)]
    pub cover_size: Option<(u32, u32)>,
    pub remote_count: Option<usize>,
    pub doc: PlaylistDoc,
    pub raw_md: String,
    pub durations: HashMap<String, Option<u64>>,
    pub uploaders: HashMap<String, String>,
    pub unavailable_ids: HashSet<String>,
    pub cached_titles: HashMap<String, String>,
    pub failed_reasons: HashMap<String, String>,
    pub cached_tracks: Vec<cache::CachedTrack>,
}

#[derive(Debug, Clone)]
pub struct BootPayload {
    pub cfg_playlists: Vec<config::PlaylistConfig>,
    pub discovered: Vec<String>,
    pub playlists: Vec<LoadedPlaylist>,
    pub downloaded_ids: HashSet<String>,
    pub report: tools::ToolReport,
}
impl LoadedPlaylist {
    pub fn total_count(&self) -> usize {
        self.remote_count.unwrap_or_else(|| self.doc.all_tracks().len())
    }
}

pub struct SettingsForm {
    pub sync_interval: String,
    pub downloads_dir: String,
    pub playlists_dir: String,
    pub ytdlp_path: String,
    pub ffmpeg_path: String,
    pub js_runtime_path: String,
    pub cookies_browser: String,
    pub archive_missing: bool,
    pub light_mode: bool,
    pub show_pane_borders: bool,
    pub console_mode: String,
    pub bg_color: String,
    pub surface_color: String,
    pub accent_color: String,
    pub download_concurrency: usize,
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub text: String,
    pub kind: style::LogKind,
    pub track_id: Option<String>,
}

pub struct Icons {
    pub playlists: svg::Handle,
    pub settings: svg::Handle,
    pub play: svg::Handle,
    pub pause: svg::Handle,
    pub sync: svg::Handle,
    pub ai: svg::Handle,
    pub trash: svg::Handle,
    pub reload: svg::Handle,
    pub folder: svg::Handle,
    pub drop_file: svg::Handle,
    pub checkmark: svg::Handle,
    pub archive: svg::Handle,
    pub x: svg::Handle,
    pub plus: svg::Handle,
    pub search: svg::Handle,
    pub grid: svg::Handle,
    pub list: svg::Handle,
    pub console: svg::Handle,
    pub chevron_up: svg::Handle,
    pub chevron_down: svg::Handle,
    pub sections: svg::Handle,
    pub wrench: svg::Handle,
    pub ytdlp: svg::Handle,
    pub ffmpeg: svg::Handle,
    pub firefox: svg::Handle,
    pub javascript: svg::Handle,
    pub git_compare: svg::Handle,
    pub git_pr: svg::Handle,
    pub git_branch_check: svg::Handle,
    pub git_branch_x: svg::Handle,
    pub settings_home: svg::Handle,
    pub dependencies: svg::Handle,
    pub cloud_download: svg::Handle,
    pub customization: svg::Handle,
    pub keybinds: svg::Handle,
}

impl Icons {
    fn load() -> Self {
        Self {
            playlists: svg::Handle::from_memory(include_bytes!("../../assets/playlists-icon.svg").as_slice()),
            settings: svg::Handle::from_memory(include_bytes!("../../assets/settings-icon.svg").as_slice()),
            play: svg::Handle::from_memory(include_bytes!("../../assets/play-icon.svg").as_slice()),
            pause: svg::Handle::from_memory(include_bytes!("../../assets/pause-icon.svg").as_slice()),
            sync: svg::Handle::from_memory(include_bytes!("../../assets/sync-icon.svg").as_slice()),
            ai: svg::Handle::from_memory(include_bytes!("../../assets/ai-icon.svg").as_slice()),
            trash: svg::Handle::from_memory(include_bytes!("../../assets/trash-icon.svg").as_slice()),
            reload: svg::Handle::from_memory(include_bytes!("../../assets/reload-icon.svg").as_slice()),
            folder: svg::Handle::from_memory(include_bytes!("../../assets/folder-icon.svg").as_slice()),
            drop_file: svg::Handle::from_memory(include_bytes!("../../assets/drop-file-icon.svg").as_slice()),
            checkmark: svg::Handle::from_memory(include_bytes!("../../assets/checkmark-icon.svg").as_slice()),
            archive: svg::Handle::from_memory(include_bytes!("../../assets/archive-icon.svg").as_slice()),
            x: svg::Handle::from_memory(include_bytes!("../../assets/x-icon.svg").as_slice()),
            plus: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M11 4h2v7h7v2h-7v7h-2v-7H4v-2h7z'/></svg>".as_slice(),
            ),
            search: svg::Handle::from_memory(include_bytes!("../../assets/magnifyingGlass-icon.svg").as_slice()),
            grid: svg::Handle::from_memory(include_bytes!("../../assets/grid-icon.svg").as_slice()),
            list: svg::Handle::from_memory(include_bytes!("../../assets/list-icon.svg").as_slice()),
            console: svg::Handle::from_memory(include_bytes!("../../assets/console-icon.svg").as_slice()),
            chevron_up: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M12 7.5l8 8-1.5 1.5L12 10.5 5.5 17 4 15.5z'/></svg>".as_slice(),
            ),
            chevron_down: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M12 16.5l-8-8L5.5 7 12 13.5 18.5 7 20 8.5z'/></svg>".as_slice(),
            ),
            sections: svg::Handle::from_memory(include_bytes!("../../assets/sections-icon.svg").as_slice()),
            wrench: svg::Handle::from_memory(include_bytes!("../../assets/wrench-icon.svg").as_slice()),
            ytdlp: svg::Handle::from_memory(include_bytes!("../../assets/yt-dlp.svg").as_slice()),
            ffmpeg: svg::Handle::from_memory(include_bytes!("../../assets/ffmpeg.svg").as_slice()),
            firefox: svg::Handle::from_memory(include_bytes!("../../assets/firefox.svg").as_slice()),
            javascript: svg::Handle::from_memory(include_bytes!("../../assets/javascript.svg").as_slice()),
            git_compare: svg::Handle::from_memory(include_bytes!("../../assets/git-compare.svg").as_slice()),
            git_pr: svg::Handle::from_memory(include_bytes!("../../assets/git-pull-request.svg").as_slice()),
            git_branch_check: svg::Handle::from_memory(include_bytes!("../../assets/git-branch-check.svg").as_slice()),
            git_branch_x: svg::Handle::from_memory(include_bytes!("../../assets/git-branch-x.svg").as_slice()),
            settings_home: svg::Handle::from_memory(include_bytes!("../../assets/settings-home-icon.svg").as_slice()),
            dependencies: svg::Handle::from_memory(include_bytes!("../../assets/dependencies-icon.svg").as_slice()),
            cloud_download: svg::Handle::from_memory(include_bytes!("../../assets/cloud-download-icon.svg").as_slice()),
            customization: svg::Handle::from_memory(include_bytes!("../../assets/customization-icon.svg").as_slice()),
            keybinds: svg::Handle::from_memory(include_bytes!("../../assets/keybinds-icon.svg").as_slice()),
        }
    }
}

pub fn tint_svg<'a>(handle: &svg::Handle, sz: f32, color: Color) -> Element<'a, Message> {
    svg(handle.clone())
        .width(sz)
        .height(sz)
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}

pub struct AppState {
    pub home: PathBuf,
    pub cfg: Config,
    pub gui_cfg: persist::GuiConfig,
    pub mono_font: Font,
    pub console_font: Font,
    pub console_id: Id,
    pub logo_handle: image::Handle,
    pub icons: Icons,
    pub playlists: Vec<LoadedPlaylist>,
    pub downloaded_ids: HashSet<String>,
    pub track_thumbs: HashMap<String, image::Handle>,
    pub attempted_thumbs: HashSet<String>,
    pub attempted_disk_thumbs: HashSet<String>,
    pub thumbs_decoding: bool,
    pub attempted_meta: HashSet<String>,
    pub page: NavPage,
    pub mode: ViewMode,
    pub track_layout: TrackLayout,
    pub active_pl: usize,
    pub active_section: Option<usize>,
    pub active_status: Option<StatusFilter>,
    pub hovered_gap: Option<(Option<usize>, usize)>,
    pub hovered_status_track: Option<String>,
    pub hovered_grid_track: Option<String>,
    pub hovered_playlist: Option<usize>,
    pub add_song_modal: Option<AddSongModal>,
    pub push_modal: Option<PushModal>,
    pub context_menu: Option<TrackContextMenu>,
    pub playlist_context_menu: Option<PlaylistContextMenu>,
    pub delete_playlist_modal: Option<DeletePlaylistModal>,
    pub drag_playlist: Option<DragPlaylist>,
    pub drag_playlist_target: Option<usize>,
    pub moving_track: Option<MovingTrack>,
    pub drag_track: Option<DragTrack>,
    pub drag_target: Option<(Option<usize>, usize)>,
    pub suppress_next_open: bool,
    pub cursor_pos: (f32, f32),
    pub query: String,
    pub raw_editor: text_editor::Content,
    pub raw_history: raw_editor::RawHistory,
    pub raw_dirty: bool,
    pub push_diff_editor: text_editor::Content,
    pub home_scroll_id: Id,
    pub sections_scroll_id: Id,
    pub tracks_scroll_id: Id,
    pub raw_scroll_id: Id,
    pub push_diff_scroll_id: Id,
    pub settings_scroll_id: Id,
    pub search_id: Id,
    pub nav_back: Vec<NavSnapshot>,
    pub nav_forward: Vec<NavSnapshot>,
    pub doc_undo: Vec<(usize, String)>,
    pub doc_redo: Vec<(usize, String)>,
    pub home_scroll_y: f32,
    pub sections_scroll_y: f32,
    pub tracks_scroll_y: f32,
    pub raw_scroll_y: f32,
    pub settings_scroll_y: f32,
    pub gui_state_dirty: bool,
    pub last_gui_save_at: Instant,
    pub started_at: Instant,
    pub startup_logged: bool,
    pub boot_loading: bool,
    pub boot_saved_playlist: Option<String>,
    pub boot_saved_section: Option<usize>,
    pub pending_scroll_restore: bool,
    pub raw_match_idx: usize,
    pub push_diff_match_idx: usize,
    pub connect_url: String,
    pub connect_error: Option<String>,
    pub push_preview: Option<PushPreview>,
    pub settings: SettingsForm,
    pub color_picker_target: Option<ColorTarget>,
    pub color_wheel_handle: image::Handle,
    pub busy: bool,
    pub picking_file: bool,
    pub file_drag_hovered: bool,
    pub updating_ytdlp: bool,
    pub pending_sync: Option<Option<String>>,
    pub daemon_running: bool,
    pub next_sync_at: Instant,
    pub next_ytdlp_check_at: Instant,
    pub live_log_rx: Option<Receiver<sync::SyncEvent>>,
    pub push_log_rx: Option<Receiver<String>>,
    pub deps_log_rx: Option<Receiver<String>>,
    pub push_executing: bool,
    pub push_progress: Option<String>,
    pub sync_cancel: Option<Arc<AtomicBool>>,
    pub tool_report: tools::ToolReport,
    pub missing_tools: Vec<&'static str>,
    pub installing_deps: bool,
    pub installing_firefox: bool,
    pub installing_js_runtime: bool,
    pub deps_status: Option<String>,
    pub deps_error: Option<String>,
    pub deps_prompt_dismissed: bool,
    pub online: bool,
    pub checking_net: bool,
    pub last_net_check_at: Instant,
    pub console_open: bool,
    pub console_drag_anchor: (f32, f32),
    pub main_window: Option<window::Id>,
    pub console_window: Option<window::Id>,
    pub main_win_pos: Option<(f32, f32)>,
    pub console_win_pos: Option<(f32, f32)>,
    pub console_win_width: f32,
    pub main_maximized: bool,
    pub main_restored_size: (f32, f32),
    pub console_maximized: bool,
    pub console_restored_size: (f32, f32),
    pub titlebar_drag: Option<(window::Id, f32, f32)>,
    pub console_window_dragging: bool,
    pub console_snap_hover: bool,
    pub sections_open: bool,
    pub tools_open: bool,
    pub logs: Vec<LogLine>,
    pub console_editor: text_editor::Content,
    pub console_input: String,
    pub show_pane_borders: bool,
    pub settings_tab: SettingsTab,
    pub settings_query: String,
    pub rail_width: f32,
    pub sections_width: f32,
    pub console_height: f32,
    pub window_width: f32,
    pub window_height: f32,
    pub dragging: Option<DragPane>,
}

#[derive(Debug, Clone)]
pub enum Message {
    SelectPage(NavPage),
    SelectPlaylist(usize),
    SelectPlaylistSection(usize, usize),
    PlaylistPressDown(usize, String),
    PlaylistGapHover(Option<usize>),
    OpenPlaylistContextMenu(usize),
    ClosePlaylistContextMenu,
    OpenDeletePlaylistModal,
    CloseDeletePlaylistModal,
    ToggleDeletePlaylistMd(bool),
    ConfirmDeletePlaylist,
    SelectSection(Option<usize>),
    SelectStatusFilter(StatusFilter),
    NavBack,
    NavForward,
    FocusSearch,
    SetMode(ViewMode),
    SetTrackLayout(TrackLayout),
    SearchChanged(String),
    RawSearchStep(isize),
    HoverGap(Option<(Option<usize>, usize)>),
    HoverTrackStatus(Option<String>),
    GridCardEnter(String),
    GridCardExit(String),
    SidebarPlaylistEnter(usize),
    SidebarPlaylistExit(usize),
    TrackPressDown(Option<usize>, usize, String, String),
    OpenTrackContextMenu(Option<usize>, usize, usize, String, String, bool),
    CloseTrackContextMenu,
    StartChangePosition,
    CancelChangePosition,
    PlaceMovingTrack(Option<usize>, usize),
    RetryDownloadFromMenu,
    RetryDownloadFinished(Result<String, String>),
    DeleteTrackFromMenu,
    CancelInteractive,
    OpenAddSongModal(Option<usize>, usize, String),
    CloseAddSongModal,
    AddSongInputChanged(String),
    SubmitAddSong,
    AddSongFinished(
        Result<
            (
                usize,
                Option<usize>,
                usize,
                crate::markdown::RemoteTrack,
                Option<u64>,
                Option<Vec<u8>>,
            ),
            String,
        >,
    ),
    RawAction(text_editor::Action),
    PushDiffAction(text_editor::Action),
    RawUndo,
    RawRedo,
    RawEditCmd(raw_editor::RawEditCmd),
    SaveRawIfRaw,
    VisualUndo,
    VisualRedo,
    ConnectUrlChanged(String),
    PickConnectMdFile,
    ConnectMdFilePicked(Option<PathBuf>),
    SubmitConnect,
    ConnectFinished(Result<(config::PlaylistConfig, String), String>),
    RunSync,
    SyncFinished(Result<Vec<String>, String>),
    YtdlpUpdateFinished(Result<String, String>),
    ToggleDaemon,
    Tick,
    AiOrganizeNotice,
    PickPlaylistFile,
    PlaylistFilePicked(usize, Option<PathBuf>),
    OpenPath(PathBuf),
    OpenToolPath(String),
    OpenSectionM3u8(String),
    ToggleSections,
    ToggleTools,
    OpenPushModal,
    ClosePushModal,
    PreviewPush,
    PushPreviewFinished(Result<PushPreview, String>),
    ExecutePush,
    PushExecuteFinished(Result<String, String>),
    EditInterval(String),
    EditDownloadsDir(String),
    EditPlaylistsDir(String),
    EditYtdlp(String),
    EditFfmpeg(String),
    EditJsRuntime(String),
    SelectSettingsTab(SettingsTab),
    SettingsSearchChanged(String),
    ConsoleInputChanged(String),
    SubmitConsoleCommand,
    EditBrowser(String),
    ToggleArchiveMissing(bool),
    ToggleLightMode(bool),
    TogglePaneBorders(bool),
    EditConsoleMode(String),
    EditBgColor(String),
    EditSurfaceColor(String),
    EditAccentColor(String),
    ToggleColorPicker(ColorTarget),
    ColorWheelChanged(ColorTarget, f32, f32),
    ColorBrightnessChanged(ColorTarget, f32),
    ResetGuiColors,
    EditConcurrency(usize),
    InstallRequiredDeps,
    InstallDepsFinished(Result<String, String>),
    InstallFirefox,
    InstallFirefoxFinished(Result<String, String>),
    InstallJsRuntime,
    InstallJsRuntimeFinished(Result<String, String>),
    RecheckDeps,
    DismissDepsPrompt,
    NetStatusChecked(bool),
    OpenUrl(String),
    OpenConsoleSidebar,
    DockConsoleWindow,
    ConsoleAction(text_editor::Action),
    ClearLogs,
    StartDrag(DragPane),
    CursorMoved(f32, f32),
    WindowResized(window::Id, f32, f32),
    WindowMaximized(window::Id, bool),
    WindowMoved(window::Id, f32, f32),
    WindowPosReady(window::Id, Option<Point>),
    DragPollTick,
    WindowClosed(window::Id),
    FileHovered(window::Id, PathBuf),
    FileDropped(window::Id, PathBuf),
    FilesHoveredLeft(window::Id),
    ApplyWindowStyle(u64),
    Scrolled(ScrollTarget, f32),
    DragWindow(window::Id),
    MinimizeWindow(window::Id),
    MaximizeWindow(window::Id),
    CloseWindow(window::Id),
    StartWindowResize(window::Id, window::Direction),
    StopDrag,
    CachedThumbsReady {
        pl_idx: usize,
        items: Vec<(String, u32, u32, Vec<u8>)>,
        more: bool,
    },
    BootReady(BootPayload),
    ThumbsLoaded(Vec<(String, Vec<u8>)>),
    CoversRefreshed(bool),
}

pub fn run(home: &Path, cfg: &Config) -> Result<(), String> {
    let started_at = Instant::now();
    let home = home.to_path_buf();
    let cfg = cfg.clone();

    let (sf_bytes, default_font) = detect_san_francisco_font();
    let consolas_bytes = detect_consolas_font();

    let mut app = iced::daemon(
        move || boot(home.clone(), cfg.clone(), started_at),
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

    app.run().map_err(|e| format!("GUI error: {e}"))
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
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::CursorMoved(position.x, position.y))
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::StopDrag)
        }
        _ => None,
    });

    if state.console_window_dragging {
        // Only listen for window moves while dragging the detached console window to avoid
        // forcing full Iced view redraws on every pixel when dragging the main window.
        let move_events = iced::event::listen_with(|event, _, win_id| match event {
            Event::Window(window::Event::Moved(pos)) => {
                Some(Message::WindowMoved(win_id, pos.x, pos.y))
            }
            _ => None,
        });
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
        Subscription::batch([ticker, drag_poll, move_events, events])
    } else {
        Subscription::batch([ticker, events])
    }
}

fn boot(home: PathBuf, cfg: Config, started_at: Instant) -> (AppState, Task<Message>) {
    let logo_handle = image::Handle::from_bytes(include_bytes!("../../assets/ypm-logo.png").to_vec());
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
    let daemon_log = LogLine {
        text: format!("Background daemon started (sync interval: {interval_mins}m)"),
        kind: style::LogKind::Highlight,
        track_id: None,
    };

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
        ..Default::default()
    });
    let init_logs = vec![daemon_log];
    let init_console_text = logs_as_plain_text(&init_logs);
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
            let (playlists, downloaded_ids) = load_workspace_data(&boot_home, &boot_cfg);
            let report = tools::inspect_tools(&boot_home, &boot_cfg);
            BootPayload {
                cfg_playlists: boot_cfg.playlists,
                discovered,
                playlists,
                downloaded_ids,
                report,
            }
        },
        Message::BootReady,
    );

    let wheel_rgba = style::build_color_wheel_rgba(168);
    let color_wheel_handle = image::Handle::from_rgba(168, 168, wheel_rgba);

    let start_daemon_running = !daemon::is_paused(&home);
    let mut state = AppState {
        settings: SettingsForm::from_config(&home, &cfg, &gui_cfg),
        color_picker_target: None,
        color_wheel_handle,
        home,
        next_sync_at: Instant::now() + Duration::from_secs(interval_mins * 60),
        next_ytdlp_check_at: Instant::now() + tools::YTDLP_UPDATE_INTERVAL,
        cfg,
        gui_cfg,
        mono_font: console_font,
        console_font,
        console_id: Id::unique(),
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
        hovered_playlist: None,
        add_song_modal: None,
        push_modal: None,
        context_menu: None,
        playlist_context_menu: None,
        delete_playlist_modal: None,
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
        push_diff_match_idx: 0,
        connect_url: String::new(),
        connect_error: None,
        push_preview: None,
        busy: false,
        picking_file: false,
        file_drag_hovered: false,
        updating_ytdlp: false,
        pending_sync: None,
        daemon_running: start_daemon_running,
        live_log_rx: None,
        push_log_rx: None,
        deps_log_rx: None,
        push_executing: false,
        push_progress: None,
        sync_cancel: None,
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
        deps_prompt_dismissed: false,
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
        logs: init_logs,
        console_editor: text_editor::Content::with_text(&init_console_text),
        console_input: String::new(),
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

fn console_log_file_path(home: &Path) -> PathBuf {
    home.join("cache").join("console.log")
}

fn reset_console_log_file(state: &AppState) {
    let path = console_log_file_path(&state.home);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body: String = state.logs.iter().map(|l| format!("{}\n", l.text)).collect();
    let _ = fs::write(path, body);
}

fn push_log_entry(state: &mut AppState, entry: LogLine) -> Task<Message> {
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(console_log_file_path(&state.home))
    {
        let _ = std::io::Write::write_all(&mut f, format!("{}\n", entry.text).as_bytes());
    }
    state.logs.push(entry);
    if state.logs.len() > 250 {
        let excess = state.logs.len() - 250;
        state.logs.drain(0..excess);
    }
    sync_console_editor(state);
    if state.console_open || state.console_window.is_some() {
        operation::snap_to_end(state.console_id.clone())
    } else {
        Task::none()
    }
}

fn logs_as_plain_text(logs: &[LogLine]) -> String {
    logs.iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn sync_console_editor(state: &mut AppState) {
    let text = logs_as_plain_text(&state.logs);
    state.console_editor = text_editor::Content::with_text(&text);
}

/// Expands multi-line log entries so `ConsoleHighlighter` stays 1:1 with `text_editor` lines.
pub(super) fn console_line_kinds(logs: &[LogLine]) -> Vec<style::LogKind> {
    let mut kinds = Vec::with_capacity(logs.len());
    for entry in logs {
        for _ in entry.text.split('\n') {
            kinds.push(entry.kind);
        }
    }
    kinds
}

fn push_log(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Info)
}

fn push_log_kind(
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

fn push_err(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Error)
}

fn push_highlight(state: &mut AppState, line: impl Into<String>) -> Task<Message> {
    push_log_kind(state, line, style::LogKind::Highlight)
}

fn mark_track_downloaded(state: &mut AppState, video_id: &str) {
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

fn select_playlist_view(state: &mut AppState, idx: usize, sec: Option<usize>) -> Task<Message> {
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
    refresh_active_file_missing(state);
    sync_raw_editor_if_visible(state);
    Task::batch([spawn_cached_thumbs_decode(state), spawn_missing_thumbs(state)])
}

fn update(state: &mut AppState, msg: Message) -> Task<Message> {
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
        Message::SelectPlaylist(idx) => select_playlist_view(state, idx, None),
        Message::SelectPlaylistSection(idx, sec_idx) => {
            select_playlist_view(state, idx, Some(sec_idx))
        }
        Message::PlaylistPressDown(idx, name) => {
            if state.playlist_context_menu.is_some() || state.delete_playlist_modal.is_some() {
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
            let pl_dir = config::resolve_path(&state.home, &state.cfg.playlists_dir);
            let abs_md = fs::canonicalize(&md_path).unwrap_or_else(|_| md_path.clone());
            let abs_dir = fs::canonicalize(&pl_dir).unwrap_or(pl_dir);
            let inside = abs_md.parent() == Some(abs_dir.as_path());
            state.delete_playlist_modal = Some(DeletePlaylistModal {
                playlist_idx: menu.playlist_idx,
                name: cfg_pl.name.clone(),
                inside_playlists_dir: inside,
                delete_md: inside,
                error: None,
            });
            Task::none()
        }
        Message::CloseDeletePlaylistModal => {
            state.delete_playlist_modal = None;
            Task::none()
        }
        Message::ToggleDeletePlaylistMd(val) => {
            if let Some(m) = &mut state.delete_playlist_modal {
                m.delete_md = val;
            }
            Task::none()
        }
        Message::ConfirmDeletePlaylist => {
            let Some(modal) = state.delete_playlist_modal.take() else {
                return Task::none();
            };
            if state.busy {
                return push_log(state, "Wait for current background job before deleting a playlist.");
            }
            match sync::delete_playlist_data(
                &state.home,
                &mut state.cfg,
                modal.playlist_idx,
                modal.delete_md,
            ) {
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
        Message::SetMode(mode) => {
            if state.mode != mode {
                push_nav_history(state);
            }
            state.mode = mode;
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
            if state.query.trim().is_empty() {
                Task::none()
            } else if state.push_modal.is_some() {
                jump_push_diff_match(state, 0)
            } else if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
                jump_raw_match(state, 0)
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
            if let Some(menu) = state.context_menu.take() {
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
        Message::RetryDownloadFromMenu => {
            let Some(menu) = state.context_menu.take() else {
                return Task::none();
            };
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
                    Task::none()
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
            if let Some(target) = state.pending_sync.take().filter(|_| state.daemon_running && !state.updating_ytdlp) {
                Task::batch([res_task, start_sync_task(state, target)])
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
            state.context_menu = None;
            state.playlist_context_menu = None;
            state.delete_playlist_modal = None;
            state.drag_playlist = None;
            state.drag_playlist_target = None;
            state.moving_track = None;
            state.add_song_modal = None;
            state.push_modal = None;
            state.drag_track = None;
            state.drag_target = None;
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
                        archived: false,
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
                    if let Some(cnt) = tc.remote_count.as_mut() {
                        *cnt += 1;
                    }
                    pl.remote_count = tc.remote_count;
                    let _ = cache::save_track_cache(&state.home, &pl.name, &tc);
                    log_msg = format!("Added '{}' to '{}'", remote_track.title, pl.name);
                }
                if pl_idx == state.active_pl {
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
            }
            Task::none()
        }
        Message::RawRedo => {
            if state.raw_history.redo(&mut state.raw_editor) {
                let text = state.raw_editor.text();
                state.raw_dirty = state.raw_history.is_dirty(&text);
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
            }
            Task::none()
        }
        Message::SaveRawIfRaw => {
            if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw && !state.busy {
                save_raw_md(state)
            } else {
                Task::none()
            }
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
            if raw_input.is_empty() || state.busy {
                return Task::none();
            }
            state.connect_error = None;

            if sync::looks_like_local_md_input(&raw_input) {
                return match sync::register_existing_md(&state.home, &mut state.cfg, Path::new(&raw_input)) {
                    Ok((pl, added_msg)) => {
                        state.connect_url.clear();
                        reload_all(state);
                        let target_url = sync::normalize_playlist_url(&pl.url);
                        state.active_pl = state
                            .playlists
                            .iter()
                            .position(|p| sync::normalize_playlist_url(&p.url) == target_url)
                            .unwrap_or_else(|| state.playlists.len().saturating_sub(1));
                        state.page = NavPage::PlaylistDetail;
                        state.active_section = None;
                        sync_raw_editor_if_visible(state);

                        let log_task = push_highlight(state, added_msg);
                        let decode_task = spawn_cached_thumbs_decode(state);
                        let backfill_task = spawn_media_backfill(state);
                        let sync_task = if state.online && !state.missing_tools.contains(&"yt-dlp") {
                            start_sync_task(state, Some(pl.name))
                        } else {
                            Task::none()
                        };
                        Task::batch([log_task, decode_task, backfill_task, sync_task])
                    }
                    Err(err) => {
                        state.connect_error = Some(err.clone());
                        push_err(state, format!("Connect error: {err}"))
                    }
                };
            }

            if state.updating_ytdlp {
                state.connect_error = Some("Checking yt-dlp updates - please wait a moment and try again.".to_string());
                return Task::none();
            }
            if state.busy {
                state.connect_error = Some("A sync or download is already running - please wait a moment and try again.".to_string());
                return Task::none();
            }

            let url = raw_input;
            state.busy = true;
            let scroll = push_log(state, format!("Connecting {url}..."));
            let (tx, rx) = mpsc::channel();
            state.live_log_rx = Some(rx);
            let cancel = Arc::new(AtomicBool::new(false));
            state.sync_cancel = Some(cancel.clone());

            let home = state.home.clone();
            let mut cfg = state.cfg.clone();
            let work = bg_task(
                move || sync::connect_url_only(&home, &mut cfg, &url, Some(&tx), Some(&cancel)),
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
                    state.connect_error = None;
                    reload_all(state);
                    let target_url = sync::normalize_playlist_url(&pl.url);
                    state.active_pl = state
                        .playlists
                        .iter()
                        .position(|p| sync::normalize_playlist_url(&p.url) == target_url)
                        .unwrap_or_else(|| state.playlists.len().saturating_sub(1));
                    state.page = NavPage::PlaylistDetail;
                    state.active_section = None;
                    sync_raw_editor_if_visible(state);
                    let sync_task = if state.online && !state.missing_tools.contains(&"yt-dlp") {
                        start_sync_task(state, Some(pl.name))
                    } else {
                        Task::none()
                    };
                    Task::batch([
                        drain,
                        spawn_cached_thumbs_decode(state),
                        spawn_media_backfill(state),
                        sync_task,
                    ])
                }
                Err(err) => {
                    state.connect_error = Some(err.clone());
                    let e = push_err(state, format!("Connect error: {err}"));
                    Task::batch([drain, e])
                }
            }
        }
        Message::RunSync => {
            state.moving_track = None;
            start_sync_task(
                state,
                state.playlists.get(state.active_pl).map(|p| p.name.clone()),
            )
        }
        Message::SyncFinished(res) => {
            state.busy = false;
            let drain = drain_live_logs(state);
            state.live_log_rx = None;
            state.sync_cancel = None;
            let mins = state
                .cfg
                .sync_interval_minutes
                .max(config::MIN_SYNC_INTERVAL_MINUTES);
            state.next_sync_at = Instant::now() + Duration::from_secs(mins * 60);
            let done_task = match res {
                Ok(_) => {
                    reload_all(state);
                    sync_raw_editor_if_visible(state);
                    let finish_note = if state.daemon_running {
                        format!("Sync finished - next automatic sync in {mins}m")
                    } else {
                        "Sync finished - automatic sync paused".to_string()
                    };
                    let summary_log = push_highlight(state, finish_note);
                    Task::batch([
                        drain,
                        summary_log,
                        spawn_cached_thumbs_decode(state),
                        spawn_media_backfill(state),
                    ])
                }
                Err(err) => {
                    reload_all(state);
                    let e = push_err(state, format!("Sync error: {err}"));
                    Task::batch([drain, e])
                }
            };
            if let Some(target) = state
                .pending_sync
                .take()
                .filter(|_| state.daemon_running && !state.updating_ytdlp)
            {
                Task::batch([done_task, start_sync_task(state, target)])
            } else {
                done_task
            }
        }
        Message::YtdlpUpdateFinished(res) => {
            state.updating_ytdlp = false;
            state.next_ytdlp_check_at = Instant::now() + tools::YTDLP_UPDATE_INTERVAL;
            refresh_tool_state(state);
            let log_task = match res {
                Ok(msg) => push_highlight(state, msg),
                Err(err) => push_err(state, format!("yt-dlp update check failed: {err}")),
            };
            if let Some(target) = state.pending_sync.take() {
                Task::batch([log_task, start_sync_task(state, target)])
            } else {
                log_task
            }
        }
        Message::ToggleDaemon => {
            state.moving_track = None;
            state.daemon_running = !state.daemon_running;
            let _ = daemon::set_paused(&state.home, !state.daemon_running);
            if state.daemon_running {
                let mins = state
                    .cfg
                    .sync_interval_minutes
                    .max(config::MIN_SYNC_INTERVAL_MINUTES);
                state.next_sync_at = Instant::now() + Duration::from_secs(mins * 60);
                let msg = push_highlight(state, "Background daemon resumed");
                if !state.busy && !state.updating_ytdlp && !state.cfg.playlists.is_empty() {
                    Task::batch([msg, start_sync_task(state, None)])
                } else {
                    if !state.cfg.playlists.is_empty() {
                        state.pending_sync = Some(None);
                    }
                    msg
                }
            } else {
                state.pending_sync = None;
                if let Some(cancel) = &state.sync_cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                if state.busy {
                    push_log(state, "Pausing active download and background daemon...")
                } else {
                    push_log(state, "Background daemon paused")
                }
            }
        }
        Message::Tick => {
            refresh_active_file_missing(state);
            let mut task = drain_live_logs(state);
            let now = Instant::now();
            if state.pending_scroll_restore && !state.boot_loading {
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
            if !state.checking_net && now.duration_since(state.last_net_check_at) >= net_interval {
                state.checking_net = true;
                task = Task::batch([task, bg_task(sync::has_internet, Message::NetStatusChecked)]);
            }
            if !state.boot_loading
                && state.daemon_running
                && state.online
                && !state.busy
                && !state.updating_ytdlp
                && !state.installing_deps
                && state.missing_tools.is_empty()
            {
                if now >= state.next_ytdlp_check_at {
                    task = Task::batch([task, start_ytdlp_update(state)]);
                } else if !state.cfg.playlists.is_empty() && now >= state.next_sync_at {
                    task = Task::batch([task, start_sync_task(state, None)]);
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
            Task::batch([
                push_highlight(state, format!("Updated .md file location: {shown}")),
                spawn_cached_thumbs_decode(state),
            ])
        }
        Message::OpenPath(path) => {
            let resolved = config::resolve_path(&state.home, &path);
            let _ = fs::create_dir_all(&resolved);
            tools::reveal_in_explorer(&resolved);
            let shown = resolved.display().to_string();
            push_log(state, format!("Opened folder: {shown}"))
        }
        Message::OpenToolPath(configured) => {
            let target = tools::find_binary(&state.home, &configured)
                .unwrap_or_else(|| state.home.join("tools"));
            if target == state.home.join("tools") {
                let _ = fs::create_dir_all(&target);
            }
            tools::reveal_in_explorer(&target);
            let shown = target.display().to_string();
            push_log(state, format!("Opened tool location: {shown}"))
        }
        Message::OpenSectionM3u8(sec_name) => {
            let Some(pl) = state.playlists.get(state.active_pl) else {
                return Task::none();
            };
            let downloads_root = config::resolve_path(&state.home, &state.cfg.downloads_dir);
            let playlist_dl_dir = downloads_root.join(config::sanitize_name(&pl.name));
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
            if !action.is_edit() {
                state.push_diff_editor.perform(action);
            }
            Task::none()
        }
        Message::VisualUndo => {
            if state.page == NavPage::PlaylistDetail
                && state.mode == ViewMode::Visual
                && state.push_modal.is_none()
            {
                apply_visual_history(state, false)
            } else {
                Task::none()
            }
        }
        Message::VisualRedo => {
            if state.page == NavPage::PlaylistDetail
                && state.mode == ViewMode::Visual
                && state.push_modal.is_none()
            {
                apply_visual_history(state, true)
            } else {
                Task::none()
            }
        }
        Message::OpenPushModal => {
            if state.push_modal.is_some() {
                state.push_modal = None;
                return Task::none();
            }
            let Some(pl) = state.playlists.get(state.active_pl) else {
                return Task::none();
            };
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
                    if let Some(m) = &mut state.push_modal {
                        m.loading = false;
                        m.error = None;
                        m.preview = Some(plan);
                    }
                    sync_push_diff_editor(state);
                    push_highlight(state, msg)
                }
                Err(err) => {
                    if let Some(m) = &mut state.push_modal {
                        m.loading = false;
                        m.error = Some(err.clone());
                    }
                    push_err(state, format!("Push preview error: {err}"))
                }
            }
        }
        Message::ExecutePush => {
            if state.updating_ytdlp || state.push_executing {
                return Task::none();
            }
            let Some(target) = state.playlists.get(state.active_pl).map(|p| p.name.clone()) else {
                return Task::none();
            };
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
                    if let Some(m) = &mut state.push_modal {
                        m.executing = false;
                        m.progress = None;
                        m.error = Some(err.clone());
                    }
                    let err_task = push_err(state, format!("Push error: {err}"));
                    Task::batch([drained, err_task])
                }
            }
        }
        Message::EditInterval(v) => {
            state.settings.sync_interval = v;
            persist_settings(state, false)
        }
        Message::EditDownloadsDir(v) => {
            state.settings.downloads_dir = v;
            let reload = config::resolve_path(
                &state.home,
                &normalize_setting_dir(&state.home, &state.settings.downloads_dir, "downloads"),
            )
            .is_dir();
            persist_settings(state, reload)
        }
        Message::EditPlaylistsDir(v) => {
            state.settings.playlists_dir = v;
            let reload = config::resolve_path(
                &state.home,
                &normalize_setting_dir(&state.home, &state.settings.playlists_dir, "playlists"),
            )
            .is_dir();
            persist_settings(state, reload)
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
        Message::ConsoleInputChanged(v) => {
            state.console_input = v;
            Task::none()
        }
        Message::SubmitConsoleCommand => {
            let raw = std::mem::take(&mut state.console_input);
            run_console_command(state, &raw)
        }
        Message::EditBrowser(v) => {
            state.settings.cookies_browser = v;
            persist_settings(state, false)
        }
        Message::ToggleArchiveMissing(v) => {
            state.settings.archive_missing = v;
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
            persist_settings(state, false)
        }
        Message::EditSurfaceColor(v) => {
            state.settings.surface_color = v;
            persist_settings(state, false)
        }
        Message::EditAccentColor(v) => {
            state.settings.accent_color = v;
            persist_settings(state, false)
        }
        Message::ToggleColorPicker(target) => {
            state.color_picker_target = if state.color_picker_target == Some(target) {
                None
            } else {
                Some(target)
            };
            Task::none()
        }
        Message::ColorWheelChanged(target, h, s) => {
            let cur = color_target_current(state, target);
            let (_, _, v) = style::rgb_to_hsv(cur);
            let next = style::hsv_to_rgb(h, s, if v < 0.04 { 0.75 } else { v });
            set_color_target_hex(state, target, style::format_hex_color(next))
        }
        Message::ColorBrightnessChanged(target, v) => {
            let cur = color_target_current(state, target);
            let (h, s, _) = style::rgb_to_hsv(cur);
            let next = style::hsv_to_rgb(h, s, v.clamp(0.0, 1.0));
            set_color_target_hex(state, target, style::format_hex_color(next))
        }
        Message::ResetGuiColors => {
            state.settings.bg_color.clear();
            state.settings.surface_color.clear();
            state.settings.accent_color.clear();
            persist_settings(state, false)
        }
        Message::EditConcurrency(n) => {
            state.settings.download_concurrency = n.clamp(1, 4);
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
            } else {
                "Downloading ffmpeg..."
            };
            state.deps_status = Some(initial.to_string());
            let (tx, rx) = mpsc::channel();
            state.deps_log_rx = Some(rx);
            let scroll = push_highlight(state, initial);
            let home = state.home.clone();
            let cfg = state.cfg.clone();
            let work = bg_task(
                move || tools::install_required_tools(&home, &cfg, Some(&tx)),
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
            let work = bg_task(
                move || tools::install_js_runtime(&home, None),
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
                if state.daemon_running && !state.cfg.playlists.is_empty() {
                    if !state.busy && !state.updating_ytdlp {
                        Task::batch([msg, start_sync_task(state, None)])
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
                        operation::snap_to_end(state.console_id.clone())
                    }
                }
            }
        }
        Message::DockConsoleWindow => dock_console_window(state),
        Message::ConsoleAction(action) => {
            if !action.is_edit() {
                state.console_editor.perform(action);
            }
            Task::none()
        }
        Message::ClearLogs => {
            state.moving_track = None;
            state.logs.clear();
            sync_console_editor(state);
            reset_console_log_file(state);
            Task::none()
        }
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
                        let spawn = state.main_win_pos.map(|(mx, my)| {
                            Point::new(mx + (x - 180.0).max(0.0), my + (y - 16.0).max(0.0))
                        });
                        open_console_window_at(state, spawn)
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
        Message::WindowMoved(win_id, x, y) => {
            if Some(win_id) == state.main_window {
                state.main_win_pos = Some((x, y));
            } else if Some(win_id) == state.console_window {
                state.console_win_pos = Some((x, y));
                if state.console_window_dragging {
                    state.console_snap_hover = is_console_in_dock_zone(state, x, y);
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
                }
            }
            Task::none()
        }
        Message::DragPollTick => {
            if state.console_window_dragging && !tools::is_left_mouse_down() {
                state.console_window_dragging = false;
                if state.console_snap_hover {
                    state.console_snap_hover = false;
                    return dock_console_window(state);
                }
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
                let ms = state.started_at.elapsed().as_millis();
                return push_highlight(state, format!("GUI opened in {ms}ms"));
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
            }
            window::close(win_id)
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
                    return select_playlist_view(state, dp.playlist_idx, None);
                }
            }
            state.drag_target = None;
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
            logs.push(spawn_cached_thumbs_decode(state));
            logs.push(spawn_missing_covers(state));
            if state.page == NavPage::PlaylistDetail {
                logs.push(spawn_missing_thumbs(state));
            }
            if state.daemon_running && state.tool_report.ytdlp.is_some() {
                logs.push(start_ytdlp_update(state));
            }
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
            if more && state.page == NavPage::PlaylistDetail && state.active_pl == pl_idx {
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
    }
}

fn apply_move_track(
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

fn persist_doc_change(
    state: &mut AppState,
    pl_idx: usize,
    remote_delta: isize,
    log_msg: String,
) -> Task<Message> {
    let Some(pl) = state.playlists.get_mut(pl_idx) else {
        return Task::none();
    };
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

fn apply_visual_history(state: &mut AppState, redo: bool) -> Task<Message> {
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

fn start_ytdlp_update(state: &mut AppState) -> Task<Message> {
    if state.tool_report.ytdlp.is_none() || state.busy || state.updating_ytdlp {
        return Task::none();
    }
    state.updating_ytdlp = true;
    state.next_ytdlp_check_at = Instant::now() + tools::YTDLP_UPDATE_INTERVAL;
    let scroll = push_log(state, "Checking for yt-dlp updates...");
    let home = state.home.clone();
    let cfg = state.cfg.clone();
    let work = bg_task(
        move || tools::update_ytdlp(&home, &cfg),
        Message::YtdlpUpdateFinished,
    );
    Task::batch([scroll, work])
}

fn start_sync_task(state: &mut AppState, target: Option<String>) -> Task<Message> {
    if state.updating_ytdlp {
        state.pending_sync = Some(target);
        return Task::none();
    }
    if state.busy {
        return Task::none();
    }
    state.busy = true;
    let scroll = push_log(
        state,
        format!("Syncing {}...", target.as_deref().unwrap_or("all playlists")),
    );
    let (tx, rx) = mpsc::channel();
    state.live_log_rx = Some(rx);
    let cancel = Arc::new(AtomicBool::new(false));
    state.sync_cancel = Some(cancel.clone());

    let home = state.home.clone();
    let cfg = state.cfg.clone();
    let work = bg_task(
        move || sync::sync_all_with_logs(&home, &cfg, target.as_deref(), Some(&tx), Some(&cancel)),
        Message::SyncFinished,
    );
    Task::batch([scroll, work])
}

fn drain_live_logs(state: &mut AppState) -> Task<Message> {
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
        state.deps_status = Some(line.clone());
        scroll = push_log(state, line);
    }
    Task::batch([scroll, meta_task])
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

fn sync_push_diff_editor(state: &mut AppState) {
    let text = state
        .push_modal
        .as_ref()
        .and_then(|m| m.preview.as_ref())
        .map(|pr| {
            pr.diff_lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    state.push_diff_editor = text_editor::Content::with_text(&text);
    state.push_diff_match_idx = 0;
}

fn jump_editor_match(
    content: &mut text_editor::Content,
    scroll_id: &Id,
    match_idx: &mut usize,
    query: &str,
    step: isize,
) -> Task<Message> {
    let matches = collect_raw_matches(content, query);
    if matches.is_empty() {
        *match_idx = 0;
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

fn jump_raw_match(state: &mut AppState, step: isize) -> Task<Message> {
    jump_editor_match(
        &mut state.raw_editor,
        &state.raw_scroll_id,
        &mut state.raw_match_idx,
        &state.query,
        step,
    )
}

fn jump_push_diff_match(state: &mut AppState, step: isize) -> Task<Message> {
    jump_editor_match(
        &mut state.push_diff_editor,
        &state.push_diff_scroll_id,
        &mut state.push_diff_match_idx,
        &state.query,
        step,
    )
}

impl AppState {
    pub fn palette(&self) -> style::Palette {
        style::theme_palette(
            self.gui_cfg.light_mode,
            &self.gui_cfg.bg_color,
            &self.gui_cfg.surface_color,
            &self.gui_cfg.accent_color,
        )
    }

    pub fn clamped_pane_widths(&self) -> (f32, f32) {
        clamped_widths_for(self.window_width, self.rail_width, self.sections_width)
    }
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

impl SettingsForm {
    fn from_config(home: &Path, cfg: &Config, gui: &persist::GuiConfig) -> Self {
        let ytdlp_display = tools::find_binary(home, &cfg.ytdlp_path)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| cfg.ytdlp_path.clone());
        let ffmpeg_display = tools::find_binary(home, &cfg.ffmpeg_path)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| cfg.ffmpeg_path.clone());
        let js_display = tools::find_js_runtime(Some(home), &cfg.js_runtime_path)
            .map(|(_, p)| p.display().to_string())
            .unwrap_or_else(|| cfg.js_runtime_path.clone());

        Self {
            sync_interval: cfg.sync_interval_minutes.to_string(),
            downloads_dir: config::resolve_path(home, &cfg.downloads_dir)
                .display()
                .to_string(),
            playlists_dir: config::resolve_path(home, &cfg.playlists_dir)
                .display()
                .to_string(),
            ytdlp_path: ytdlp_display,
            ffmpeg_path: ffmpeg_display,
            js_runtime_path: js_display,
            cookies_browser: cfg.cookies_from_browser.clone(),
            archive_missing: cfg.archive_missing,
            light_mode: gui.light_mode,
            show_pane_borders: gui.show_pane_borders,
            console_mode: gui.console_mode.clone(),
            bg_color: gui.bg_color.clone(),
            surface_color: gui.surface_color.clone(),
            accent_color: gui.accent_color.clone(),
            download_concurrency: cfg.download_concurrency.clamp(1, 4),
        }
    }
}

fn refresh_active_file_missing(state: &mut AppState) {
    let Some(pl) = state.playlists.get_mut(state.active_pl) else {
        return;
    };
    let exists = pl.md_path.is_file();
    if !exists && !pl.file_missing {
        pl.file_missing = true;
        pl.doc = PlaylistDoc {
            title: pl.name.clone(),
            url: pl.url.clone(),
            root_tracks: Vec::new(),
            sections: Vec::new(),
        };
        pl.raw_md.clear();
    } else if exists && pl.file_missing {
        let raw_md = fs::read_to_string(&pl.md_path).unwrap_or_default();
        pl.doc = markdown::parse(&raw_md, &pl.name, &pl.url);
        pl.raw_md = raw_md;
        pl.file_missing = false;
    }
}

fn normalize_tool_setting(home: &Path, raw: &str, default_name: &str) -> String {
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

fn save_raw_md(state: &mut AppState) -> Task<Message> {
    let Some(pl) = state.playlists.get_mut(state.active_pl) else {
        return Task::none();
    };
    let text = state.raw_editor.text();
    if let Some(parent) = pl.md_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::write(&pl.md_path, &text) {
        let path_str = pl.md_path.display().to_string();
        return push_err(state, format!("Failed saving {path_str}: {err}"));
    }
    pl.doc = markdown::parse(&text, &pl.name, &pl.url);
    state.raw_history.set_baseline(&text);
    pl.raw_md = text;
    let saved_path = pl.md_path.display().to_string();
    state.raw_dirty = false;
    push_highlight(state, format!("Saved {saved_path}"))
}

fn normalize_setting_dir(home: &Path, raw: &str, default_rel: &str) -> PathBuf {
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

fn missing_tools_from_report(report: &tools::ToolReport) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if report.ytdlp.is_none() {
        missing.push("yt-dlp");
    }
    if report.ffmpeg.is_none() {
        missing.push("ffmpeg");
    }
    missing
}

fn refresh_tool_state(state: &mut AppState) {
    refresh_tool_state_with(state, true);
}

fn refresh_tool_state_with(state: &mut AppState, allow_auto_promote: bool) {
    state.tool_report = tools::inspect_tools(&state.home, &state.cfg);
    state.missing_tools = missing_tools_from_report(&state.tool_report);
    sync_cookie_browser_with_firefox(state, allow_auto_promote);
}

fn sync_cookie_browser_with_firefox(state: &mut AppState, allow_auto_promote: bool) {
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

fn open_console_window(state: &mut AppState) -> Task<Message> {
    open_console_window_at(state, None)
}

fn open_console_window_at(state: &mut AppState, pos: Option<Point>) -> Task<Message> {
    if let Some(id) = state.console_window {
        return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
    }
    let position = match pos {
        Some(pt) => window::Position::Specific(pt),
        None => window::Position::Centered,
    };
    let (id, open_task) = window::open(window::Settings {
        size: iced::Size::new(760.0, 420.0),
        min_size: Some(iced::Size::new(420.0, 220.0)),
        position,
        decorations: false,
        ..Default::default()
    });
    state.console_window = Some(id);
    state.console_win_width = 760.0;
    state.console_snap_hover = false;
    let style_task = open_task.then(move |_| window::raw_id::<u64>(id).map(Message::ApplyWindowStyle));
    Task::batch([style_task, operation::snap_to_end(state.console_id.clone())])
}

fn is_console_in_dock_zone(state: &AppState, cx: f32, cy: f32) -> bool {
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

fn dock_console_window(state: &mut AppState) -> Task<Message> {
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

fn snapshot_preview_for_active(state: &AppState) -> Option<push::PushPreview> {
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

fn start_push_preview(state: &mut AppState) -> Task<Message> {
    if state.updating_ytdlp || state.push_executing {
        return Task::none();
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

fn current_nav_snapshot(state: &AppState) -> NavSnapshot {
    NavSnapshot {
        page: state.page,
        active_pl: state.active_pl,
        active_section: state.active_section,
        active_status: state.active_status,
        mode: state.mode,
        track_layout: state.track_layout,
    }
}

fn push_nav_history(state: &mut AppState) {
    let snap = current_nav_snapshot(state);
    if state.nav_back.last() != Some(&snap) {
        if state.nav_back.len() >= 64 {
            state.nav_back.remove(0);
        }
        state.nav_back.push(snap);
    }
    state.nav_forward.clear();
}

fn apply_nav_snapshot(state: &mut AppState, snap: NavSnapshot) -> Task<Message> {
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
        refresh_active_file_missing(state);
        sync_raw_editor_if_visible(state);
        Task::batch([spawn_cached_thumbs_decode(state), spawn_missing_thumbs(state)])
    } else {
        if state.mode == ViewMode::Raw && !state.raw_dirty {
            sync_raw_editor_from_active(state);
        }
        restore_scroll_tasks(state)
    }
}

fn snapshot_gui_state(state: &AppState) -> SavedGuiState {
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
    }
}

fn flush_gui_state(state: &mut AppState) {
    let snap = snapshot_gui_state(state);
    let _ = persist::save(&state.home, &snap);
    state.gui_state_dirty = false;
    state.last_gui_save_at = Instant::now();
}

fn restore_scroll_tasks(state: &AppState) -> Task<Message> {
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

fn restore_tracks_scroll(state: &AppState) -> Task<Message> {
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

fn clean_failure_reason(raw: &str) -> String {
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

fn is_md_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

fn apply_connect_md_path(state: &mut AppState, chosen: &Path) {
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

fn color_target_current(state: &AppState, target: ColorTarget) -> iced::Color {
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

fn set_color_target_hex(state: &mut AppState, target: ColorTarget, hex: String) -> Task<Message> {
    match target {
        ColorTarget::Bg => state.settings.bg_color = hex,
        ColorTarget::Surface => state.settings.surface_color = hex,
        ColorTarget::Accent => state.settings.accent_color = hex,
    }
    persist_settings(state, false)
}

fn update_color_setting(raw: &str, dest: &mut String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        dest.clear();
    } else if style::parse_hex_color(trimmed).is_some() {
        let bare = trimmed.strip_prefix('#').unwrap_or(trimmed);
        *dest = format!("#{}", bare.to_ascii_uppercase());
    }
}

fn persist_settings(state: &mut AppState, reload_dirs: bool) -> Task<Message> {
    if let Ok(mins) = state.settings.sync_interval.trim().parse::<u64>() {
        let clamped = mins.max(config::MIN_SYNC_INTERVAL_MINUTES);
        state.settings.sync_interval = clamped.to_string();
        if state.cfg.sync_interval_minutes != clamped {
            state.cfg.sync_interval_minutes = clamped;
            state.next_sync_at = Instant::now() + Duration::from_secs(clamped * 60);
        }
    }
    if !state.settings.downloads_dir.trim().is_empty() {
        state.cfg.downloads_dir =
            normalize_setting_dir(&state.home, &state.settings.downloads_dir, "downloads");
    }
    if !state.settings.playlists_dir.trim().is_empty() {
        state.cfg.playlists_dir =
            normalize_setting_dir(&state.home, &state.settings.playlists_dir, "playlists");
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
    state.cfg.archive_missing = state.settings.archive_missing;
    state.cfg.download_concurrency = state.settings.download_concurrency.clamp(1, 4);

    state.gui_cfg.light_mode = state.settings.light_mode;
    state.gui_cfg.show_pane_borders = state.settings.show_pane_borders;
    state.gui_cfg.console_mode = state.settings.console_mode.clone();
    update_color_setting(&state.settings.bg_color, &mut state.gui_cfg.bg_color);
    update_color_setting(&state.settings.surface_color, &mut state.gui_cfg.surface_color);
    update_color_setting(&state.settings.accent_color, &mut state.gui_cfg.accent_color);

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

fn run_console_command(state: &mut AppState, raw: &str) -> Task<Message> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Task::none();
    }
    let echo = push_log(state, format!("> {trimmed}"));
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().map(|s| s.to_ascii_lowercase());

    let res_task = match cmd.as_str() {
        "help" | "?" => push_log(
            state,
            "Commands: help, check, sync, update, pause, resume, clear, open [data|downloads|playlists]",
        ),
        "check" => {
            refresh_tool_state(state);
            let r = &state.tool_report;
            let yt = r.ytdlp.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".to_string());
            let ff = r.ffmpeg.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".to_string());
            let fx = r.firefox.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".to_string());
            let js = r
                .js_runtime
                .as_ref()
                .map(|(rt, p)| format!("{rt} ({})", p.display()))
                .unwrap_or_else(|| "missing".to_string());
            push_log(
                state,
                format!("yt-dlp: {yt} | ffmpeg: {ff} | firefox: {fx} | js: {js}"),
            )
        }
        "sync" => {
            if state.busy || state.updating_ytdlp {
                push_log(state, "A background task is already running.")
            } else {
                let target = state.playlists.get(state.active_pl).map(|p| p.name.clone());
                start_sync_task(state, target)
            }
        }
        "update" => start_ytdlp_update(state),
        "pause" => {
            if state.daemon_running {
                update(state, Message::ToggleDaemon)
            } else {
                push_log(state, "Already paused.")
            }
        }
        "resume" => {
            if !state.daemon_running {
                update(state, Message::ToggleDaemon)
            } else {
                push_log(state, "Already running.")
            }
        }
        "clear" => {
            state.logs.clear();
            sync_console_editor(state);
            reset_console_log_file(state);
            Task::none()
        }
        "open" => {
            let target = match arg.as_deref() {
                Some("downloads") => config::resolve_path(&state.home, &state.cfg.downloads_dir),
                Some("playlists") => config::resolve_path(&state.home, &state.cfg.playlists_dir),
                _ => state.home.clone(),
            };
            tools::open_url(&target.to_string_lossy());
            push_log(state, format!("Opened {}", target.display()))
        }
        _ => push_err(
            state,
            format!("Unknown command '{cmd}'. Type 'help' for available commands."),
        ),
    };
    Task::batch([echo, res_task])
}

fn reload_all(state: &mut AppState) {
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

fn reload_playlist_meta(state: &mut AppState) {
    for pl in &mut state.playlists {
        let tc = cache::load_track_cache(&state.home, &pl.name);
        pl.owner_name = tc.owner_name;
        pl.owner_url = tc.owner_url;
        pl.remote_count = tc.remote_count;
        pl.avatar_handle = read_cached_image(&state.home, &tc.avatar_file, (48, 48)).0;
        let (cover_h, cover_sz) = read_cached_image(&state.home, &tc.cover_file, (320, 180));
        pl.cover_handle = cover_h;
        pl.cover_size = cover_sz;
    }
}

fn sync_raw_editor_from_active(state: &mut AppState) {
    let raw = state
        .playlists
        .get(state.active_pl)
        .map(|p| p.raw_md.as_str())
        .unwrap_or("");
    state.raw_editor = text_editor::Content::with_text(raw);
    state.raw_history.reset(raw);
    state.raw_dirty = false;
}

fn sync_raw_editor_if_visible(state: &mut AppState) {
    if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
        sync_raw_editor_from_active(state);
    } else {
        state.raw_editor = text_editor::Content::new();
        state.raw_history.reset("");
        state.raw_dirty = false;
    }
}

fn load_workspace_data(
    home: &Path,
    cfg: &Config,
) -> (Vec<LoadedPlaylist>, HashSet<String>) {
    let mut manifest = cache::load_manifest(home);
    let downloads_root = config::resolve_path(home, &cfg.downloads_dir);
    let mut downloaded_ids = HashSet::new();
    for (id, rel) in &manifest.tracks {
        if downloads_root.join(rel).is_file() {
            downloaded_ids.insert(id.clone());
        }
    }
    // Also scan downloads_root on disk so partially completed syncs still register all finished files.
    let scanned = sync::scan_downloaded_files(&downloads_root);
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
        let raw_md = if file_missing {
            String::new()
        } else {
            fs::read_to_string(&md_path).unwrap_or_default()
        };
        let doc = markdown::parse(&raw_md, &pl.name, &pl.url);
        let tc = cache::load_track_cache(home, &pl.name);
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
            avatar_handle: read_cached_image(home, &tc.avatar_file, (64, 64)).0,
            cover_handle,
            cover_size,
            remote_count: tc.remote_count,
            doc,
            raw_md,
            durations,
            uploaders,
            unavailable_ids,
            cached_titles,
            failed_reasons,
            cached_tracks: tc.tracks,
        });
    }

    (playlists, downloaded_ids)
}

fn spawn_cached_thumbs_decode(state: &mut AppState) -> Task<Message> {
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
                if let Ok(bytes) = fs::read(path) {
                    if let Some((w, h, rgba)) = decode_track_rgba(&bytes) {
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

/// Decodes and crops 4:3 letterbox bars while keeping native sharpness (up to 240x135).
fn decode_track_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut img = ::image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    if w >= 4 && h >= 4 && w * 3 == h * 4 {
        let crop_h = (h * 3) / 4;
        let y = (h - crop_h) / 2;
        img = img.crop_imm(0, y, w, crop_h);
    }
    if img.width() > 240 || img.height() > 135 {
        img = img.resize(240, 135, ::image::imageops::FilterType::CatmullRom);
    }
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

fn read_cached_image(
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

fn bg_task<T, M>(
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

fn spawn_media_backfill(state: &mut AppState) -> Task<Message> {
    let cover_task = spawn_missing_covers(state);
    let thumb_task = spawn_missing_thumbs(state);
    Task::batch([cover_task, thumb_task])
}

fn spawn_missing_covers(state: &mut AppState) -> Task<Message> {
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

fn spawn_missing_thumbs(state: &mut AppState) -> Task<Message> {
    let Some(pl) = state.playlists.get(state.active_pl) else {
        return Task::none();
    };
    let missing_ids: Vec<String> = pl
        .doc
        .all_tracks()
        .into_iter()
        .map(|t| t.id.clone())
        .filter(|id| {
            !state.track_thumbs.contains_key(id)
                && !state.attempted_thumbs.contains(id)
                && !pl.unavailable_ids.contains(id)
        })
        .take(16)
        .collect();

    if missing_ids.is_empty() {
        return Task::none();
    }
    for id in &missing_ids {
        state.attempted_thumbs.insert(id.clone());
    }

    let home = state.home.clone();
    bg_task(
        move || {
            let mut loaded = Vec::new();
            for id in missing_ids {
                if let Some(bytes) = sync::ensure_track_thumb(&home, &id) {
                    loaded.push((id, bytes));
                }
            }
            loaded
        },
        Message::ThumbsLoaded,
    )
}

fn detect_consolas_font() -> Vec<Vec<u8>> {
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

fn detect_san_francisco_font() -> (Option<Vec<u8>>, Font) {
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

#[cfg(test)]
mod tests {
    use super::{clamped_widths_for, clean_failure_reason, console_line_kinds, LogLine, style};

    #[test]
    fn expands_multiline_logs_for_highlighter_alignment() {
        let logs = vec![
            LogLine {
                text: "line 1\nline 2".to_string(),
                kind: style::LogKind::Error,
                track_id: None,
            },
            LogLine {
                text: "ok".to_string(),
                kind: style::LogKind::Success,
                track_id: None,
            },
        ];
        assert_eq!(
            console_line_kinds(&logs),
            vec![
                style::LogKind::Error,
                style::LogKind::Error,
                style::LogKind::Success,
            ]
        );
    }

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
}
