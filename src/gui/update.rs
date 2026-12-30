//! Top-level GUI message router delegating to focused `update_*` modules.

use super::state::{AppState, Message};
use super::{update_playlists, update_settings, update_sync_push, update_window};
use iced::Task;

pub(super) fn update(state: &mut AppState, msg: Message) -> Task<Message> {
    match msg {
        Message::SelectPage(..)
        | Message::SelectPlaylist(..)
        | Message::SelectPlaylistSection(..)
        | Message::PlaylistPressDown(..)
        | Message::PlaylistGapHover(..)
        | Message::OpenPlaylistContextMenu(..)
        | Message::ClosePlaylistContextMenu
        | Message::OpenDeletePlaylistModal
        | Message::CloseDeletePlaylistModal
        | Message::ToggleDeleteExternalMd(..)
        | Message::ConfirmDeletePlaylist
        | Message::OpenRebuildPlaylistModal
        | Message::CloseRebuildPlaylistModal
        | Message::ConfirmRebuildPlaylist
        | Message::RebuildPlaylistFinished(..)
        | Message::SelectSection(..)
        | Message::SelectStatusFilter(..)
        | Message::TogglePlaylistSettings
        | Message::NavBack
        | Message::NavForward
        | Message::FocusSearch
        | Message::SetMode(..)
        | Message::SetTrackLayout(..)
        | Message::SearchChanged(..)
        | Message::RawSearchStep(..)
        | Message::HoverGap(..)
        | Message::HoverTrackStatus(..)
        | Message::GridCardEnter(..)
        | Message::GridCardExit(..)
        | Message::SidebarPlaylistEnter(..)
        | Message::SidebarPlaylistExit(..)
        | Message::TrackPressDown(..)
        | Message::OpenTrackContextMenu(..)
        | Message::CloseTrackContextMenu
        | Message::StartChangePosition
        | Message::CancelChangePosition
        | Message::PlaceMovingTrack(..)
        | Message::RetryDownloadFromMenu
        | Message::RetryDownloadFinished(..)
        | Message::QueueTrackForPushFromMenu
        | Message::DeleteTrackFromMenu
        | Message::CancelInteractive
        | Message::OpenAddSongModal(..)
        | Message::CloseAddSongModal
        | Message::AddSongInputChanged(..)
        | Message::SubmitAddSong
        | Message::AddSongFinished(..)
        | Message::RawAction(..)
        | Message::RawUndo
        | Message::RawRedo
        | Message::RawEditCmd(..)
        | Message::SaveRawIfRaw
        | Message::RawMetadataFinished { .. }
        | Message::ConnectUrlChanged(..)
        | Message::SetConnectSourceOfTruth(..)
        | Message::PickConnectMdFile
        | Message::ConnectMdFilePicked(..)
        | Message::SubmitConnect
        | Message::ConnectFinished(..) => update_playlists::handle_playlists(state, msg),
        Message::RunSync
        | Message::YtdlpUpdateFinished(..)
        | Message::OpenDaemonMenu
        | Message::CloseDaemonMenu
        | Message::DaemonAction(..)
        | Message::DaemonStarted(..)
        | Message::DaemonStopped(..)
        | Message::DaemonStatusChecked(..)
        | Message::Tick
        | Message::AiOrganizeNotice
        | Message::PickPlaylistFile
        | Message::PlaylistFilePicked(..)
        | Message::PickPlaylistDownloadsDir
        | Message::PlaylistDownloadsDirPicked(..)
        | Message::EditPlaylistDownloadsDir(..)
        | Message::EditPlaylistMdFile(..)
        | Message::ResetPlaylistDownloadsDir
        | Message::ResetPlaylistMdFile
        | Message::SetPlaylistSourceOfTruth(..)
        | Message::OpenPath(..)
        | Message::OpenConfigFile
        | Message::OpenSectionM3u8(..)
        | Message::ToggleSections
        | Message::ToggleTools
        | Message::PushDiffAction(..)
        | Message::VisualUndo
        | Message::VisualRedo
        | Message::OpenPushModal
        | Message::ClosePushModal
        | Message::PreviewPush
        | Message::PushPreviewFinished(..)
        | Message::ExecutePush
        | Message::PushExecuteFinished(..) => update_sync_push::handle_sync_push(state, msg),
        Message::EditInterval(..)
        | Message::EditDownloadsDir(..)
        | Message::EditPlaylistsDir(..)
        | Message::ApplyDownloadsDir
        | Message::ApplyPlaylistsDir
        | Message::ResetGlobalDir(..)
        | Message::ConfirmMigratePaths
        | Message::CancelMigratePaths
        | Message::PickGlobalPath(..)
        | Message::GlobalPathPicked(..)
        | Message::EditYtdlp(..)
        | Message::EditFfmpeg(..)
        | Message::EditJsRuntime(..)
        | Message::SelectSettingsTab(..)
        | Message::SettingsSearchChanged(..)
        | Message::ScrollSettingsBy(..)
        | Message::ConsoleInputChanged(..)
        | Message::PasteConsoleClipboard
        | Message::ConsoleClipboardRead(..)
        | Message::SubmitConsoleCommand
        | Message::ConsoleHistoryStep(..)
        | Message::ConsoleHistoryApply(..)
        | Message::EditBrowser(..)
        | Message::ToggleArchiveMissing(..)
        | Message::ToggleLightMode(..)
        | Message::TogglePaneBorders(..)
        | Message::ToggleStatusCircles(..)
        | Message::TogglePlaylistOwner(..)
        | Message::ToggleCloseToTray(..)
        | Message::EditConsoleMode(..)
        | Message::EditBgColor(..)
        | Message::EditSurfaceColor(..)
        | Message::EditAccentColor(..)
        | Message::ToggleColorPicker(..)
        | Message::ColorWheelChanged(..)
        | Message::ColorBrightnessChanged(..)
        | Message::ResetGuiColors
        | Message::PresetNameChanged(..)
        | Message::TogglePresetDropdown
        | Message::TogglePresetUpdateMenu
        | Message::PresetMenuHover(..)
        | Message::ClosePresetMenusIfOutside
        | Message::SaveThemePreset
        | Message::ApplyThemePreset(..)
        | Message::UpdateThemePreset(..)
        | Message::StartRenamePreset(..)
        | Message::PresetRenameChanged(..)
        | Message::CommitRenamePreset
        | Message::DeleteThemePreset(..)
        | Message::EditConcurrency(..)
        | Message::InstallRequiredDeps
        | Message::InstallDepsFinished(..)
        | Message::InstallFirefox
        | Message::InstallFirefoxFinished(..)
        | Message::InstallJsRuntime
        | Message::InstallJsRuntimeFinished(..)
        | Message::RecheckDeps
        | Message::DismissDepsPrompt
        | Message::NetStatusChecked(..)
        | Message::OpenUrl(..)
        | Message::SelectFailureText(..)
        | Message::Ignore => update_settings::handle_settings(state, msg),
        Message::OpenConsoleSidebar
        | Message::DockConsoleWindow
        | Message::MaximizeConsoleToWindow
        | Message::CloseDockedConsole
        | Message::CopyText(..)
        | Message::ConsoleScrolled(..)
        | Message::FocusConsoleInput
        | Message::StartDrag(..)
        | Message::CursorMoved(..)
        | Message::WindowResized(..)
        | Message::WindowMaximized(..)
        | Message::WindowPosReady(..)
        | Message::DragPollTick
        | Message::WindowClosed(..)
        | Message::FileHovered(..)
        | Message::FilesHoveredLeft(..)
        | Message::FileDropped(..)
        | Message::ApplyWindowStyle(..)
        | Message::Scrolled(..)
        | Message::DragWindow(..)
        | Message::MinimizeWindow(..)
        | Message::MaximizeWindow(..)
        | Message::CloseWindow(..)
        | Message::TrayAction(..)
        | Message::TrayShown(..)
        | Message::ConsoleCmdFinished { .. }
        | Message::StartWindowResize(..)
        | Message::StopDrag
        | Message::BootReady(..)
        | Message::CachedThumbsReady { .. }
        | Message::ThumbsLoaded(..)
        | Message::CoversRefreshed(..) => update_window::handle_window(state, msg),
    }
}
