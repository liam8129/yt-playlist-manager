//! Shared GUI state structs, enums, messages, and bundled icon handles.

use super::actions::clamped_widths_for;
use super::persist::{self, StatusFilter};
use super::raw_editor;
use super::style;
use crate::cache;
use crate::config::{self, Config};
use crate::markdown::PlaylistDoc;
use crate::push::PushPreview;
use crate::sync;
use crate::tools;
use iced::widget::{Id, image, svg, text_editor};
use iced::{Font, Point, window};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonAction {
    Start,
    Pause,
    Resume,
    Stop,
}

#[derive(Debug, Clone)]
pub struct PlaylistContextMenu {
    pub playlist_idx: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalPathTarget {
    Downloads,
    Playlists,
    Ytdlp,
    Ffmpeg,
    JsRuntime,
}

#[derive(Debug, Clone)]
pub struct MigratePathsModal {
    pub kind: crate::sync::MigrateKind,
    pub old_dir: String,
    pub new_dir_raw: PathBuf,
    pub new_dir_display: String,
    pub item_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeletePlaylistModal {
    pub playlist_idx: usize,
    pub name: String,
    pub md_path: String,
    pub md_exists: bool,
    pub downloads_dir: String,
    pub external_md: bool,
    pub delete_external_md: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RebuildPlaylistModal {
    pub playlist_idx: usize,
    pub name: String,
    pub target_md_path: String,
    pub rebuilding: bool,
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
pub struct LoadedEditor {
    pub name: String,
    pub url: String,
    pub avatar_handle: Option<image::Handle>,
}

#[derive(Debug, Clone)]
pub struct LoadedPlaylist {
    pub name: String,
    pub display_title: String,
    pub url: String,
    pub md_path: PathBuf,
    pub file_missing: bool,
    pub owner_name: String,
    pub owner_url: String,
    pub avatar_handle: Option<image::Handle>,
    pub editors: Vec<LoadedEditor>,
    pub cover_handle: Option<image::Handle>,
    #[allow(dead_code)]
    pub cover_size: Option<(u32, u32)>,
    pub remote_count: Option<usize>,
    pub last_synced_at_epoch: u64,
    pub doc: PlaylistDoc,
    pub raw_md: String,
    pub durations: HashMap<String, Option<u64>>,
    pub uploaders: HashMap<String, String>,
    pub archived_ids: HashSet<String>,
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
    pub daemon_status: Option<crate::daemon::DaemonStatus>,
}

impl LoadedPlaylist {
    pub fn title(&self) -> &str {
        if self.display_title.trim().is_empty() {
            &self.name
        } else {
            &self.display_title
        }
    }

    /// Returns the owner name without `yt-dlp`'s leading `"by "` prefix on collaborative playlists.
    pub fn clean_owner_name(&self) -> &str {
        let trimmed = self.owner_name.trim();
        trimmed
            .strip_prefix("by ")
            .or_else(|| trimmed.strip_prefix("By "))
            .map(str::trim)
            .unwrap_or(trimmed)
    }

    /// Comma-separated editor names, falling back to `clean_owner_name()` before InnerTube editors are cached.
    pub fn editors_label(&self) -> String {
        if !self.editors.is_empty() {
            self.editors
                .iter()
                .map(|e| e.name.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            self.clean_owner_name().to_string()
        }
    }

    pub fn total_count(&self) -> usize {
        if self.file_missing {
            self.remote_count.unwrap_or_else(|| self.doc.all_tracks().len())
        } else {
            self.doc.all_tracks().len()
        }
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
    pub archive_mode: config::ArchiveMode,
    pub light_mode: bool,
    pub show_pane_borders: bool,
    pub show_status_circles: bool,
    pub show_playlist_owner: bool,
    pub thumb_quality: String,
    pub close_to_tray: bool,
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
    pub download: svg::Handle,
    pub folder: svg::Handle,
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
    pub chevron_left: svg::Handle,
    pub chevron_right: svg::Handle,
    pub sections: svg::Handle,
    pub wrench: svg::Handle,
    pub ytdlp: svg::Handle,
    pub ffmpeg: svg::Handle,
    pub firefox: svg::Handle,
    pub javascript: svg::Handle,
    pub deno: svg::Handle,
    pub nodejs: svg::Handle,
    pub bun: svg::Handle,
    pub quickjs: svg::Handle,
    pub git_compare: svg::Handle,
    pub git_pr: svg::Handle,
    pub git_pr_closed: svg::Handle,
    pub git_branch_check: svg::Handle,
    pub git_branch_x: svg::Handle,
    pub settings_home: svg::Handle,
    pub dependencies: svg::Handle,
    pub cloud_download: svg::Handle,
    pub customization: svg::Handle,
    pub keybinds: svg::Handle,
    pub save: svg::Handle,
    pub update: svg::Handle,
    pub edit: svg::Handle,
    pub bolt: svg::Handle,
    pub error_icon: svg::Handle,
}

impl Icons {
    pub(super) fn load() -> Self {
        Self {
            playlists: svg::Handle::from_memory(include_bytes!("../../assets/icons/playlists.svg").as_slice()),
            settings: svg::Handle::from_memory(include_bytes!("../../assets/icons/settings.svg").as_slice()),
            play: svg::Handle::from_memory(include_bytes!("../../assets/icons/play.svg").as_slice()),
            pause: svg::Handle::from_memory(include_bytes!("../../assets/icons/pause.svg").as_slice()),
            sync: svg::Handle::from_memory(include_bytes!("../../assets/icons/pull.svg").as_slice()),
            ai: svg::Handle::from_memory(include_bytes!("../../assets/icons/ai.svg").as_slice()),
            trash: svg::Handle::from_memory(include_bytes!("../../assets/icons/delete.svg").as_slice()),
            reload: svg::Handle::from_memory(include_bytes!("../../assets/icons/reload.svg").as_slice()),
            download: svg::Handle::from_memory(include_bytes!("../../assets/icons/download.svg").as_slice()),
            folder: svg::Handle::from_memory(include_bytes!("../../assets/icons/folder.svg").as_slice()),
            checkmark: svg::Handle::from_memory(include_bytes!("../../assets/icons/checkmark.svg").as_slice()),
            archive: svg::Handle::from_memory(include_bytes!("../../assets/icons/archive.svg").as_slice()),
            x: svg::Handle::from_memory(include_bytes!("../../assets/icons/x.svg").as_slice()),
            plus: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M11 4h2v7h7v2h-7v7h-2v-7H4v-2h7z'/></svg>".as_slice(),
            ),
            search: svg::Handle::from_memory(include_bytes!("../../assets/icons/magnifying-glass.svg").as_slice()),
            grid: svg::Handle::from_memory(include_bytes!("../../assets/icons/grid.svg").as_slice()),
            list: svg::Handle::from_memory(include_bytes!("../../assets/icons/list.svg").as_slice()),
            console: svg::Handle::from_memory(include_bytes!("../../assets/icons/console.svg").as_slice()),
            chevron_up: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M5.293 14.293l6-6a1 1 0 0 1 1.414 0l6 6a1 1 0 0 1-1.414 1.414L12 10.414l-5.293 5.293a1 1 0 0 1-1.414-1.414z'/></svg>".as_slice(),
            ),
            chevron_down: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M5.293 9.707l6 6a1 1 0 0 0 1.414 0l6-6a1 1 0 0 0-1.414-1.414L12 13.586 6.707 8.293a1 1 0 0 0-1.414 1.414z'/></svg>".as_slice(),
            ),
            chevron_left: svg::Handle::from_memory(
                b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path fill='#000' d='M14.293 5.293l-6 6a1 1 0 0 0 0 1.414l6 6a1 1 0 0 0 1.414-1.414L10.414 12l5.293-5.293a1 1 0 0 0-1.414-1.414z'/></svg>".as_slice(),
            ),
            chevron_right: svg::Handle::from_memory(include_bytes!("../../assets/icons/chevron-right.svg").as_slice()),
            sections: svg::Handle::from_memory(include_bytes!("../../assets/icons/folders.svg").as_slice()),
            wrench: svg::Handle::from_memory(include_bytes!("../../assets/icons/wrench.svg").as_slice()),
            ytdlp: svg::Handle::from_memory(include_bytes!("../../assets/logos/yt-dlp.svg").as_slice()),
            ffmpeg: svg::Handle::from_memory(include_bytes!("../../assets/logos/ffmpeg.svg").as_slice()),
            firefox: svg::Handle::from_memory(include_bytes!("../../assets/logos/firefox.svg").as_slice()),
            javascript: svg::Handle::from_memory(include_bytes!("../../assets/logos/javascript.svg").as_slice()),
            deno: svg::Handle::from_memory(include_bytes!("../../assets/logos/deno.svg").as_slice()),
            nodejs: svg::Handle::from_memory(include_bytes!("../../assets/logos/nodejs.svg").as_slice()),
            bun: svg::Handle::from_memory(include_bytes!("../../assets/logos/bun.svg").as_slice()),
            quickjs: svg::Handle::from_memory(include_bytes!("../../assets/logos/quickjs.svg").as_slice()),
            git_compare: svg::Handle::from_memory(include_bytes!("../../assets/icons/git-compare.svg").as_slice()),
            git_pr: svg::Handle::from_memory(include_bytes!("../../assets/icons/git-pull-request.svg").as_slice()),
            git_pr_closed: svg::Handle::from_memory(include_bytes!("../../assets/icons/git-pull-request-closed.svg").as_slice()),
            git_branch_check: svg::Handle::from_memory(include_bytes!("../../assets/icons/git-branch-check.svg").as_slice()),
            git_branch_x: svg::Handle::from_memory(include_bytes!("../../assets/icons/git-branch-x.svg").as_slice()),
            settings_home: svg::Handle::from_memory(include_bytes!("../../assets/icons/settings-home.svg").as_slice()),
            dependencies: svg::Handle::from_memory(include_bytes!("../../assets/icons/dependencies.svg").as_slice()),
            cloud_download: svg::Handle::from_memory(include_bytes!("../../assets/icons/cloud-download.svg").as_slice()),
            customization: svg::Handle::from_memory(include_bytes!("../../assets/icons/customization.svg").as_slice()),
            keybinds: svg::Handle::from_memory(include_bytes!("../../assets/icons/keybinds.svg").as_slice()),
            save: svg::Handle::from_memory(include_bytes!("../../assets/icons/save.svg").as_slice()),
            update: svg::Handle::from_memory(include_bytes!("../../assets/icons/update.svg").as_slice()),
            edit: svg::Handle::from_memory(include_bytes!("../../assets/icons/edit.svg").as_slice()),
            bolt: svg::Handle::from_memory(include_bytes!("../../assets/icons/bolt.svg").as_slice()),
            error_icon: svg::Handle::from_memory(include_bytes!("../../assets/icons/error.svg").as_slice()),
        }
    }
}


pub struct AppState {
    pub home: PathBuf,
    pub real_home: PathBuf,
    pub dev_sandbox: bool,
    pub dev_sandbox_hide_tools: bool,
    pub cfg: Config,
    pub gui_cfg: persist::GuiConfig,
    pub mono_font: Font,
    pub console_font: Font,
    pub console_id: Id,
    pub console_input_id: Id,
    pub console_at_bottom: bool,
    pub console_rev: u64,
    pub logo_handle: svg::Handle,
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
    pub selected_failure_id: Option<String>,
    pub failure_input_id: Id,
    pub hovered_playlist: Option<usize>,
    pub hovered_pl_settings: bool,
    pub add_song_modal: Option<AddSongModal>,
    pub push_modal: Option<PushModal>,
    pub context_menu: Option<TrackContextMenu>,
    pub playlist_context_menu: Option<PlaylistContextMenu>,
    pub daemon_menu: Option<(f32, f32)>,
    pub delete_playlist_modal: Option<DeletePlaylistModal>,
    pub rebuild_playlist_modal: Option<RebuildPlaylistModal>,
    pub migrate_paths_modal: Option<MigratePathsModal>,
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
    pub active_md_stamp: Option<(PathBuf, u64, Option<std::time::SystemTime>)>,
    pub last_gui_save_at: Instant,
    pub started_at: Instant,
    pub startup_logged: bool,
    pub boot_loading: bool,
    pub boot_saved_playlist: Option<String>,
    pub boot_saved_section: Option<usize>,
    pub pending_scroll_restore: bool,
    pub raw_match_idx: usize,
    pub raw_match_count: usize,
    pub raw_active_match_line: Option<usize>,
    pub raw_text_rev: u64,
    pub raw_max_units: usize,
    pub raw_dragging: bool,
    pub push_diff_rev: u64,
    pub push_diff_dragging: bool,
    pub push_diff_match_idx: usize,
    pub connect_url: String,
    pub connect_source_of_truth: config::SourceOfTruth,
    pub connect_error: Option<String>,
    pub push_preview: Option<PushPreview>,
    pub settings: SettingsForm,
    pub color_picker_target: Option<ColorTarget>,
    pub color_picker_hsv: Option<(f32, f32, f32)>,
    pub preset_name_input: String,
    pub selected_preset: Option<String>,
    pub preset_dropdown_open: bool,
    pub preset_update_open: bool,
    pub preset_menu_hovered: bool,
    pub editing_preset: Option<String>,
    pub editing_preset_name: String,
    pub preset_rename_input_id: Id,
    pub preset_undo: Vec<(Vec<persist::ThemePreset>, Option<String>)>,
    pub preset_redo: Vec<(Vec<persist::ThemePreset>, Option<String>)>,
    pub color_wheel_handle: image::Handle,
    pub busy: bool,
    pub picking_file: bool,
    pub file_drag_hovered: bool,
    pub updating_ytdlp: bool,
    pub pending_sync: Option<Option<String>>,
    pub daemon_alive: bool,
    pub daemon_starting: bool,
    pub daemon_running: bool,
    pub daemon_next_sync_epoch: Option<u64>,
    pub daemon_log_pos: u64,
    pub last_daemon_check_at: Instant,
    pub next_sync_at: Instant,
    pub next_ytdlp_check_at: Instant,
    pub live_log_rx: Option<Receiver<sync::SyncEvent>>,
    pub push_log_rx: Option<Receiver<String>>,
    pub deps_log_rx: Option<Receiver<String>>,
    pub push_executing: bool,
    pub push_progress: Option<String>,
    pub push_warning: Option<String>,
    pub sync_cancel: Option<Arc<AtomicBool>>,
    pub focus_requested: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
    pub hidden_to_tray: bool,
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
    pub pl_settings_open_for: HashSet<String>,
    pub pl_tabs: HashMap<String, (Option<usize>, Option<StatusFilter>)>,
    pub pl_settings_scroll_id: Id,
    pub logs: Vec<LogLine>,
    pub console_input: String,
    pub console_history: Vec<String>,
    pub console_history_idx: Option<usize>,
    pub console_history_draft: String,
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


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteTarget {
    Console,
    ConnectUrl,
    AddSong,
    Search,
    RawEditor,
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
    ToggleDeleteExternalMd(bool),
    ConfirmDeletePlaylist,
    OpenRebuildPlaylistModal,
    CloseRebuildPlaylistModal,
    ConfirmRebuildPlaylist,
    RebuildPlaylistFinished(Result<(config::PlaylistConfig, String), String>),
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
    QueueTrackForPushFromMenu,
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
    RawMetadataFinished {
        pl_idx: usize,
        md_path: PathBuf,
        fetched: Vec<(crate::markdown::RemoteTrack, Option<u64>, Option<Vec<u8>>)>,
        errors: Vec<(String, String)>,
    },
    VisualUndo,
    VisualRedo,
    ConnectUrlChanged(String),
    PickConnectMdFile,
    ConnectMdFilePicked(Option<PathBuf>),
    SubmitConnect,
    ConnectFinished(Result<(config::PlaylistConfig, String), String>),
    RunSync,
    YtdlpUpdateFinished(Result<String, String>),
    OpenDaemonMenu,
    CloseDaemonMenu,
    DaemonAction(DaemonAction),
    DaemonStarted(Result<String, String>),
    DaemonStopped(Result<bool, String>),
    DaemonStatusChecked(Option<crate::daemon::DaemonStatus>),
    Tick,
    AiOrganizeNotice,
    PickPlaylistFile,
    PlaylistFilePicked(usize, Option<PathBuf>),
    EditPlaylistMdFile(String),
    ResetPlaylistMdFile,
    SetPlaylistSourceOfTruth(config::SourceOfTruth),
    SetPlaylistFollowRemoteOrder(bool),
    SetConnectSourceOfTruth(config::SourceOfTruth),
    OpenPath(PathBuf),
    OpenConfigFile,
    OpenSectionM3u8(String),
    ToggleSections,
    ToggleTools,
    TogglePlaylistSettings,
    HoverPlaylistSettings(bool),
    OpenPushModal,
    ClosePushModal,
    PreviewPush,
    PushPreviewFinished(Result<PushPreview, String>),
    ExecutePush,
    PushExecuteFinished(Result<String, String>),
    EditInterval(String),
    EditDownloadsDir(String),
    EditPlaylistsDir(String),
    ApplyDownloadsDir,
    ApplyPlaylistsDir,
    ResetGlobalDir(crate::sync::MigrateKind),
    ConfirmMigratePaths,
    CancelMigratePaths,
    PickGlobalPath(GlobalPathTarget),
    GlobalPathPicked(GlobalPathTarget, Option<PathBuf>),
    EditYtdlp(String),
    EditFfmpeg(String),
    EditJsRuntime(String),
    SelectSettingsTab(SettingsTab),
    SettingsSearchChanged(String),
    ScrollSettingsBy(f32),
    ConsoleInputChanged(String),
    PasteInto(PasteTarget),
    PasteRead(PasteTarget, Option<String>),
    SubmitConsoleCommand,
    ConsoleCmdFinished {
        result: Result<Vec<String>, String>,
        reload_after: bool,
        is_check: bool,
        quit_after: bool,
    },
    RefreshImagesFinished(Result<Vec<String>, String>),
    ConsoleHistoryStep(isize),
    ConsoleHistoryApply(isize, bool),
    EditBrowser(String),
    ToggleArchiveMode(config::ArchiveMode),
    ToggleLightMode(bool),
    TogglePaneBorders(bool),
    ToggleStatusCircles(bool),
    TogglePlaylistOwner(bool),
    EditThumbQuality(String),
    ToggleCloseToTray(bool),
    TrayAction(super::tray::TrayAction, std::time::Instant),
    TrayShown(std::time::Instant),
    EditConsoleMode(String),
    EditBgColor(String),
    EditSurfaceColor(String),
    EditAccentColor(String),
    ToggleColorPicker(ColorTarget),
    ColorWheelChanged(ColorTarget, f32, f32),
    ColorBrightnessChanged(ColorTarget, f32),
    ResetGuiColors,
    PresetNameChanged(String),
    TogglePresetDropdown,
    TogglePresetUpdateMenu,
    PresetMenuHover(bool),
    ClosePresetMenusIfOutside,
    SaveThemePreset,
    ApplyThemePreset(String),
    UpdateThemePreset(String),
    StartRenamePreset(String),
    PresetRenameChanged(String),
    CommitRenamePreset,
    DeleteThemePreset(String),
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
    SelectFailureText(Option<String>),
    Ignore,
    OpenConsoleSidebar,
    DockConsoleWindow,
    MaximizeConsoleToWindow,
    CloseDockedConsole,
    CopyText(String),
    ConsoleScrolled(bool),
    FocusConsoleInput,
    StartDrag(DragPane),
    CursorMoved(f32, f32),
    WindowResized(window::Id, f32, f32),
    WindowMaximized(window::Id, bool),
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

impl AppState {
    pub fn palette(&self) -> style::Palette {
        style::theme_palette(
            self.gui_cfg.light_mode,
            &self.gui_cfg.bg_color,
            &self.gui_cfg.surface_color,
            &self.gui_cfg.accent_color,
        )
    }

    pub fn is_active_pl_settings_open(&self) -> bool {
        self.playlists
            .get(self.active_pl)
            .is_some_and(|pl| self.pl_settings_open_for.contains(&pl.name))
    }

    pub fn set_active_pl_settings_open(&mut self, open: bool) {
        let Some(name) = self.playlists.get(self.active_pl).map(|pl| pl.name.clone()) else {
            return;
        };
        if open {
            self.pl_settings_open_for.insert(name);
        } else {
            self.pl_settings_open_for.remove(&name);
        }
    }

    pub fn clamped_pane_widths(&self) -> (f32, f32) {
        clamped_widths_for(self.window_width, self.rail_width, self.sections_width)
    }
}


impl SettingsForm {
    pub(super) fn from_config(home: &Path, cfg: &Config, gui: &persist::GuiConfig) -> Self {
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
            downloads_dir: config::resolve_path(home, &cfg.library_dir)
                .display()
                .to_string(),
            playlists_dir: config::resolve_path(home, &cfg.playlists_dir)
                .display()
                .to_string(),
            ytdlp_path: ytdlp_display,
            ffmpeg_path: ffmpeg_display,
            js_runtime_path: js_display,
            cookies_browser: cfg.cookies_from_browser.clone(),
            archive_mode: cfg.archive_mode,
            light_mode: gui.light_mode,
            show_pane_borders: gui.show_pane_borders,
            show_status_circles: gui.show_status_circles,
            show_playlist_owner: gui.show_playlist_owner,
            thumb_quality: gui.thumb_quality.clone(),
            close_to_tray: gui.close_to_tray,
            console_mode: gui.console_mode.clone(),
            bg_color: gui.bg_color.clone(),
            surface_color: gui.surface_color.clone(),
            accent_color: gui.accent_color.clone(),
            download_concurrency: cfg.download_concurrency.max(1),
        }
    }
}
