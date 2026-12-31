//! Centralized GUI texts

// Settings: Sync & Downloads
pub const DOWNLOAD_THREADS_DESC: &str =
    "Parallel yt-dlp workers during sync (1 = lowest usage, 4 = fast default).";
pub const DOWNLOAD_THREADS_HIGH_WARNING: &str =
    "Warning: Using more than 4 threads can cause issues (rate limits, failed downloads, or high RAM usage).";
pub const ARCHIVE_TRACKS_DESC: &str = "\
Choose how unavailable or missing remote tracks are handled on pull.
Disabled: Removes unavailable and missing tracks from your local copy.
Enabled: Archives confirmed unavailable videos, but removes tracks that disappeared from the playlist.
Enabled (Safe): Archives both confirmed unavailable videos and tracks that disappeared from the playlist.";
pub const COOKIE_BROWSER_DESC: &str =
    "Uses unauthenticated access first, switching to Firefox when installed.";

// Settings: Paths & Tools
pub const DOWNLOADS_DIR_DESC: &str =
    "Root library folder holding the shared downloads/ media pool and per-playlist .m3u8 folders.";
pub const PLAYLISTS_DIR_DESC: &str =
    "Default folder for Markdown playlist files. Playlists with a custom .md path ignore this.";
pub const PL_SOURCE_OF_TRUTH_DESC: &str = "\
Choose how this playlist syncs with YouTube.
Both: Pulls remote changes and lets you push local edits to the online playlist.
Remote: Downloads the latest tracks without pushing anything back - good for keeping local additions, deletions, or organization separate.
Local: Ignores online changes to keep the YouTube playlist in strict sync with your local copy.";
pub const PL_FOLLOW_REMOTE_ORDER_DESC: &str =
    "[Must use Read_Only] matches local playlist positions with remote positions on pull (skipped if the playlist uses sections).";
pub const ADD_MD_SOURCE_BOTH: &str =
    "Syncs remote changes into this .md file now and allows pushing local edits back.";
pub const ADD_MD_SOURCE_REMOTE: &str =
    "Syncs remote changes into this .md file now; blocks pushing local edits back.";
pub const ADD_MD_SOURCE_LOCAL: &str =
    "Keeps this .md file untouched on connect (downloads missing audio only); push edits when ready.";
pub const PL_MD_FILE_DESC: &str =
    "Custom .md file location for this playlist. Leave default to follow Global Settings.";
pub const YTDLP_PATH_DESC: &str = "Fetches playlist metadata and audio.";
pub const FFMPEG_PATH_DESC: &str = "Extracts audio and embeds metadata/artwork.";
pub const JS_RUNTIME_PATH_DESC: &str =
    "Solves YouTube formats (Supports Deno, Node, Bun, QuickJS).";

// Settings: Personalization
pub const APPEARANCE_DESC: &str = "Light or Dark theme for the desktop UI.";
pub const BG_COLOR_DESC: &str = "Main window background.";
pub const SURFACE_COLOR_DESC: &str = "Cards, console tray, headers, and button surface.";
pub const ACCENT_COLOR_DESC: &str = "Sidebar highlights and active accent color.";
pub const COLOR_WHEEL_HINT: &str = "Drag the wheel for hue & saturation; slider adjusts brightness.";
pub const PANE_BORDERS_DESC: &str = "Dividing lines between sidebar, sections, and main panes.";
pub const STATUS_CIRCLES_DESC: &str = "Colored status circles on track rows and cards.";
pub const PLAYLIST_OWNER_DESC: &str = "Channel avatar and owner name on playlists.";
pub const THUMB_QUALITY_DESC: &str = "\
Resolution for decoded track thumbnails (High/Max read embedded .opus art instead of caching thumbs, so artwork appears once a track is downloaded).
Standard (240x135): Lowest RAM usage (uses cached thumbs).
High (480x270): Sharp grid cards with balanced RAM.
Max (1280x720): Full source resolution (higher RAM on large playlists).";
pub const CLOSE_TO_TRAY_DESC: &str = "Hide ypm to the system tray instead of exiting when clicking Close.";
pub const CONSOLE_MODE_DESC: &str = "Where the Console opens (docked, separate window, or system terminal).";
pub const THEME_PRESETS_DESC: &str = "Save and switch between different color combinations.";

// Settings: Dependencies
pub const DEPS_MISSING_REQUIRED: &str =
    "Required tools are missing. Download them here or set custom paths in Paths & Tools";
pub const DEPS_MISSING_OPTIONAL: &str =
    "Required tools are ready. Firefox is recommended.";
pub const DEPS_ALL_READY: &str = "All required and recommended dependencies are installed.";
pub const DEP_YTDLP_DESC: &str = "Required · Fetch playlists & audio";
pub const DEP_FFMPEG_DESC: &str = "Required · Extract audio & embed metadata/artwork";
pub const DEP_FIREFOX_DESC: &str = "Recommended · Signed-in 18+ YouTube cookies & pushes";
pub const DEP_JS_DESC: &str = "Required · Solves YouTube formats (Deno, Node, Bun, QuickJS)";
pub const PLAYLIST_VISIBILITY_TIP: &str =
    "Tip: Use Public or Unlisted playlists. Private playlists require Firefox signed into the owning account.";

// Add Playlist
pub const ADD_PLAYLIST_SUBTITLE: &str =
    "Paste a remote playlist URL, browse files, or drag & drop a .md playlist file.";
pub const ADD_PLAYLIST_VISIBILITY_TIP: &str =
    "Use Public or Unlisted playlists. Private playlists require signing into the owning account in Firefox.";
pub const ADD_PLAYLIST_DROP_ACTIVE: &str = "Drop .md playlist file to load";
pub const PUSH_BOTH_HINT: &str =
    "Additions and deletions on remote playlist will be overridden if you push without pulling first.";
pub const PUSH_ONLY_HINT: &str =
    "Any remote changes that don't match your local copy will be overwritten when you push.";
pub const PULL_REVIEW_HINT: &str =
    "All additions and deletions are pulled from remote. Pushing is disabled.";
pub const DIFF_NEEDS_REFRESH: &str =
    "Diff is outdated or not checked yet. Click Refresh to compare with YouTube.";
