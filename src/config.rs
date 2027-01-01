//! Reads/writes `~/.ypm/config.toml` and ensures data directories exist.

use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const MIN_SYNC_INTERVAL_MINUTES: u64 = 10;

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct Config {
    #[serde(default = "default_sync_interval_minutes")]
    pub sync_interval_minutes: u64,
    #[serde(default = "default_library_dir")]
    pub library_dir: PathBuf,
    #[serde(default = "default_playlists_dir")]
    pub playlists_dir: PathBuf,
    #[serde(default = "default_ytdlp")]
    pub ytdlp_path: String,
    #[serde(default = "default_ffmpeg")]
    pub ffmpeg_path: String,
    #[serde(default)]
    pub js_runtime_path: String,
    #[serde(default = "default_cookies_browser")]
    pub cookies_from_browser: String,
    #[serde(default)]
    pub archive_mode: ArchiveMode,
    #[serde(default = "default_download_concurrency")]
    pub download_concurrency: usize,
    #[serde(default)]
    pub playlists: Vec<PlaylistConfig>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SourceOfTruth {
    Both,
    #[default]
    Remote,
    Local,
}

impl SourceOfTruth {
    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Both (Pull & Push)",
            Self::Remote => "Remote (Read-only)",
            Self::Local => "Local (Push-only)",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "Both (Pull & Push)" => Self::Both,
            "Local (Push-only)" => Self::Local,
            _ => Self::Remote,
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveMode {
    Disabled,
    Enabled,
    #[default]
    Safe,
}

impl ArchiveMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Enabled => "Enabled",
            Self::Safe => "Enabled (Safe)",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "Disabled" => Self::Disabled,
            "Enabled" => Self::Enabled,
            _ => Self::Safe,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct PlaylistConfig {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub md_file: String,
    #[serde(default)]
    pub source_of_truth: SourceOfTruth,
    #[serde(default)]
    pub follow_remote_order: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sync_interval_minutes: default_sync_interval_minutes(),
            library_dir: default_library_dir(),
            playlists_dir: default_playlists_dir(),
            ytdlp_path: default_ytdlp(),
            ffmpeg_path: default_ffmpeg(),
            js_runtime_path: String::new(),
            cookies_from_browser: default_cookies_browser(),
            archive_mode: ArchiveMode::default(),
            download_concurrency: default_download_concurrency(),
            playlists: Vec::new(),
        }
    }
}

fn default_sync_interval_minutes() -> u64 {
    30
}
fn default_library_dir() -> PathBuf {
    PathBuf::from("library")
}
fn default_playlists_dir() -> PathBuf {
    PathBuf::from("playlists")
}
fn default_ytdlp() -> String {
    "yt-dlp".to_string()
}
fn default_ffmpeg() -> String {
    "ffmpeg".to_string()
}
fn default_cookies_browser() -> String {
    "auto".to_string()
}
fn default_download_concurrency() -> usize {
    4
}

/// Uses `YPM_HOME` if set, otherwise `~/.ypm`.
pub fn default_home_dir() -> PathBuf {
    if let Ok(custom) = env::var("YPM_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    // USERPROFILE on Windows, HOME on macOS/Linux
    let user_home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    user_home.join(".ypm")
}

/// Creates `<home>` subfolders and loads `config.toml` (writing defaults if missing).
pub fn load_or_create(home: &Path) -> Result<Config, String> {
    fs::create_dir_all(home)
        .map_err(|e| format!("Failed to create home directory {}: {e}", home.display()))?;

    for sub in ["cache", "tools"] {
        let dir = home.join(sub);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))?;
    }

    let cfg_path = home.join("config.toml");
    let cfg = if !cfg_path.is_file() {
        let cfg = Config::default();
        save(home, &cfg)?;
        cfg
    } else {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("Failed reading {}: {e}", cfg_path.display()))?;
        let mut cfg: Config = toml::from_str(&raw)
            .map_err(|e| format!("Failed parsing {}: {e}", cfg_path.display()))?;
        cfg.sync_interval_minutes = cfg.sync_interval_minutes.max(MIN_SYNC_INTERVAL_MINUTES);
        cfg
    };

    for dir in [
        resolve_path(home, &cfg.playlists_dir),
        resolve_media_downloads_dir(home, &cfg),
    ] {
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))?;
    }
    Ok(cfg)
}

pub fn save(home: &Path, cfg: &Config) -> Result<(), String> {
    let text =
        toml::to_string_pretty(cfg).map_err(|e| format!("Failed encoding config.toml: {e}"))?;
    let cfg_path = home.join("config.toml");
    fs::write(&cfg_path, text)
        .map_err(|e| format!("Failed writing {}: {e}", cfg_path.display()))
}

/// Joins relative config paths onto `home`, leaving absolute paths as-is.
pub fn resolve_path(home: &Path, configured: &Path) -> PathBuf {
    if configured.is_relative() {
        home.join(configured)
    } else {
        configured.to_path_buf()
    }
}

/// Uses `pl.md_file` if configured, otherwise `<playlists_dir>/<safe_name>.md`.
pub fn resolve_playlist_md_path(home: &Path, cfg: &Config, pl: &PlaylistConfig) -> PathBuf {
    let custom = pl.md_file.trim();
    if !custom.is_empty() {
        let custom_path = Path::new(custom);
        if custom_path.is_relative() && !custom.contains('/') && !custom.contains('\\') {
            return resolve_path(home, &cfg.playlists_dir).join(custom_path);
        }
        return resolve_path(home, custom_path);
    }
    let dir = resolve_path(home, &cfg.playlists_dir);
    dir.join(format!("{}.md", sanitize_name(&pl.name)))
}

/// Returns the shared media pool folder (`<library_dir>/downloads`).
pub fn resolve_media_downloads_dir(home: &Path, cfg: &Config) -> PathBuf {
    resolve_path(home, &cfg.library_dir).join("downloads")
}

/// Returns `<library_dir>/<safe_name>` for that playlist's `.m3u8` files.
pub fn resolve_playlist_library_dir(
    home: &Path,
    cfg: &Config,
    pl: &PlaylistConfig,
) -> PathBuf {
    resolve_path(home, &cfg.library_dir).join(sanitize_name(&pl.name))
}

/// Resolves a playlist by exact case-insensitive name or unique prefix match.
/// Returns an error listing all matches when a prefix is ambiguous.
pub fn resolve_playlist<'a>(cfg: &'a Config, target: &str) -> Result<&'a PlaylistConfig, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Playlist name cannot be empty.".to_string());
    }
    if let Some(exact) = cfg
        .playlists
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(trimmed))
    {
        return Ok(exact);
    }
    let needle = trimmed.to_lowercase();
    let matches: Vec<&PlaylistConfig> = cfg
        .playlists
        .iter()
        .filter(|p| p.name.to_lowercase().starts_with(&needle))
        .collect();
    match matches.as_slice() {
        [] => Err(format!("Playlist '{target}' not found in config.toml.")),
        [one] => Ok(*one),
        many => {
            let names: Vec<&str> = many.iter().map(|p| p.name.as_str()).collect();
            Err(format!(
                "Multiple playlists start with '{target}': {}. Please specify the full name.",
                names.join(", ")
            ))
        }
    }
}

/// Finds a playlist by exact case-insensitive name or unique prefix match.
pub fn find_playlist<'a>(cfg: &'a Config, target: &str) -> Option<&'a PlaylistConfig> {
    resolve_playlist(cfg, target).ok()
}

/// Replaces characters that are illegal in OS filenames with underscores.
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return "playlist".to_string();
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let is_reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

/// Root folder for named dev sandboxes (`<parent>/.ypm-dev-sandbox`), sibling to the real `~/.ypm` dir.
pub fn sandboxes_root(real_home: &Path) -> PathBuf {
    real_home.with_file_name(".ypm-dev-sandbox")
}

/// Home directory for a named dev sandbox profile.
pub fn sandbox_profile_home(real_home: &Path, name: &str) -> PathBuf {
    sandboxes_root(real_home).join(sanitize_name(name))
}

/// Lists existing dev sandbox profile names (folders containing `config.toml`), sorted alphabetically.
pub fn list_sandbox_profiles(real_home: &Path) -> Vec<String> {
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

/// Splits `<name> [deps]` sandbox args into `(name, use_system_deps)`.
pub fn parse_sandbox_name_and_deps(raw: &str) -> (String, bool) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("ypm_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn creates_default_config_and_reloads_cleanly() {
        let dir = temp_test_dir("cfg_roundtrip");
        let mut cfg = load_or_create(&dir).expect("load_or_create should succeed");
        assert_eq!(cfg.sync_interval_minutes, 30);
        assert!(dir.join("playlists").is_dir());
        assert!(dir.join("library").join("downloads").is_dir());
        assert!(dir.join("tools").is_dir());

        cfg.playlists.push(PlaylistConfig {
            name: "Sample Playlist".to_string(),
            url: "https://example.com/playlist?list=TEST_01".to_string(),
            md_file: String::new(),
            source_of_truth: SourceOfTruth::Both,
            follow_remote_order: false,
        });
        save(&dir, &cfg).expect("save should succeed");

        let reloaded = load_or_create(&dir).expect("reload should succeed");
        assert_eq!(reloaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_relative_and_absolute_paths() {
        let home = Path::new("test_home");
        assert_eq!(
            resolve_path(home, Path::new("library")),
            Path::new("test_home").join("library")
        );
        let cfg = Config::default();
        assert_eq!(
            resolve_media_downloads_dir(home, &cfg),
            home.join("library").join("downloads")
        );
        let bare = PlaylistConfig {
            name: "Sample Mix".to_string(),
            url: "https://example.com/playlist?list=TEST_01".to_string(),
            md_file: "Sample Mix.md".to_string(),
            source_of_truth: SourceOfTruth::Both,
            follow_remote_order: false,
        };
        assert_eq!(
            resolve_playlist_library_dir(home, &Config::default(), &bare),
            home.join("library").join("Sample Mix")
        );
        assert_eq!(
            resolve_playlist_md_path(home, &cfg, &bare),
            home.join("playlists").join("Sample Mix.md")
        );
    }

    #[test]
    fn sanitizes_unsafe_filename_characters() {
        assert_eq!(sanitize_name("My: Best/Mix?"), "My_ Best_Mix_");
        assert_eq!(sanitize_name("   "), "playlist");
        assert_eq!(sanitize_name("..."), "playlist");
        assert_eq!(sanitize_name("Mix..."), "Mix");
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_name("a\nb\tc"), "a_b_c");
    }

    #[test]
    fn clamps_tiny_sync_interval_on_load() {
        let dir = temp_test_dir("cfg_min_interval");
        let mut cfg = load_or_create(&dir).expect("load_or_create should succeed");
        cfg.sync_interval_minutes = 1;
        save(&dir, &cfg).expect("save should succeed");

        let reloaded = load_or_create(&dir).expect("reload should succeed");
        assert_eq!(reloaded.sync_interval_minutes, MIN_SYNC_INTERVAL_MINUTES);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_playlist_rejects_ambiguous_prefix() {
        let cfg = Config {
            playlists: vec![
                PlaylistConfig {
                    name: "Sample Alpha".to_string(),
                    url: "https://example.com/playlist?list=TEST_01".to_string(),
                    md_file: String::new(),
                    source_of_truth: SourceOfTruth::Remote,
                    follow_remote_order: false,
                },
                PlaylistConfig {
                    name: "Sample Beta".to_string(),
                    url: "https://example.com/playlist?list=TEST_02".to_string(),
                    md_file: String::new(),
                    source_of_truth: SourceOfTruth::Remote,
                    follow_remote_order: false,
                },
                PlaylistConfig {
                    name: "Other Mix".to_string(),
                    url: "https://example.com/playlist?list=TEST_03".to_string(),
                    md_file: String::new(),
                    source_of_truth: SourceOfTruth::Remote,
                    follow_remote_order: false,
                },
            ],
            ..Default::default()
        };

        assert_eq!(
            resolve_playlist(&cfg, "sample alpha").unwrap().name,
            "Sample Alpha"
        );
        assert_eq!(resolve_playlist(&cfg, "oth").unwrap().name, "Other Mix");
        let err = resolve_playlist(&cfg, "Sample").unwrap_err();
        assert!(err.contains("Sample Alpha"));
        assert!(err.contains("Sample Beta"));
        assert!(find_playlist(&cfg, "Sample").is_none());
        assert!(resolve_playlist(&cfg, "   ").is_err());
        assert!(resolve_playlist(&cfg, "Missing").is_err());
    }

    #[test]
    fn parses_sandbox_args() {
        assert_eq!(parse_sandbox_name_and_deps("main"), ("main".to_string(), false));
        assert_eq!(parse_sandbox_name_and_deps("main deps"), ("main".to_string(), true));
        assert_eq!(parse_sandbox_name_and_deps("deps test mix"), ("test mix".to_string(), true));
        assert_eq!(parse_sandbox_name_and_deps("   "), (String::new(), false));
    }
}
