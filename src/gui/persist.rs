//! Persistent GUI layout/navigation state (`<home>/cache/gui_state.json`) and OS window styling.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePreset {
    pub name: String,
    pub light_mode: bool,
    pub bg_color: String,
    pub surface_color: String,
    pub accent_color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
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
    pub active_preset: Option<String>,
    pub theme_presets: Vec<ThemePreset>,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            light_mode: false,
            show_pane_borders: false,
            show_status_circles: true,
            show_playlist_owner: true,
            thumb_quality: "standard".to_string(),
            close_to_tray: true,
            console_mode: "in_app".to_string(),
            bg_color: String::new(),
            surface_color: String::new(),
            accent_color: String::new(),
            active_preset: None,
            theme_presets: Vec::new(),
        }
    }
}

/// Loads GUI-only settings from `<home>/gui.toml`, creating defaults if missing.
pub fn load_gui_config(home: &Path) -> GuiConfig {
    let gui_path = home.join("gui.toml");
    if gui_path.is_file() {
        return fs::read_to_string(&gui_path)
            .ok()
            .and_then(|raw| toml::from_str(&raw).ok())
            .unwrap_or_default();
    }

    let cfg = GuiConfig::default();
    let _ = save_gui_config(home, &cfg);
    cfg
}

pub fn save_gui_config(home: &Path, cfg: &GuiConfig) -> Result<(), String> {
    let text = toml::to_string_pretty(cfg)
        .map_err(|e| format!("Failed encoding gui.toml: {e}"))?;
    fs::write(home.join("gui.toml"), text)
        .map_err(|e| format!("Failed writing gui.toml: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusFilter {
    Downloaded,
    Deleted,
    Pending,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedGuiState {
    pub page: String,
    pub active_playlist: Option<String>,
    pub active_section: Option<usize>,
    pub active_status: Option<StatusFilter>,
    pub mode: String,
    pub track_layout: String,
    pub query: String,
    pub sections_open: bool,
    pub tools_open: bool,
    pub console_open: Option<bool>,
    pub console_window_open: bool,
    pub rail_width: f32,
    pub sections_width: f32,
    pub console_height: f32,
    pub window_width: f32,
    pub window_height: f32,
    pub tracks_scroll_y: f32,
    pub raw_scroll_y: f32,
    pub sections_scroll_y: f32,
    pub home_scroll_y: f32,
    pub settings_scroll_y: f32,
    pub deps_prompt_dismissed: bool,
}

impl Default for SavedGuiState {
    fn default() -> Self {
        Self {
            page: "PlaylistsHome".to_string(),
            active_playlist: None,
            active_section: None,
            active_status: None,
            mode: "Visual".to_string(),
            track_layout: "Grid".to_string(),
            query: String::new(),
            sections_open: true,
            tools_open: true,
            console_open: None,
            console_window_open: false,
            rail_width: 233.0,
            sections_width: 283.0,
            console_height: 162.0,
            window_width: 1260.0,
            window_height: 820.0,
            tracks_scroll_y: 0.0,
            raw_scroll_y: 0.0,
            sections_scroll_y: 0.0,
            home_scroll_y: 0.0,
            settings_scroll_y: 0.0,
            deps_prompt_dismissed: false,
        }
    }
}

pub fn load(home: &Path) -> SavedGuiState {
    let path = home.join("cache").join("gui_state.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save(home: &Path, state: &SavedGuiState) -> Result<(), String> {
    let path = home.join("cache").join("gui_state.json");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| format!("Failed serializing gui_state: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

/// Applies native Windows 11 rounded corners to borderless desktop windows.
#[cfg(target_os = "windows")]
pub fn apply_rounded_corners(raw_hwnd: u64) {
    if raw_hwnd == 0 {
        return;
    }
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: usize,
            dw_attribute: u32,
            pv_attribute: *const u32,
            cb_attribute: u32,
        ) -> i32;
    }
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    let pref = DWMWCP_ROUND;
    // Safe: `pref` is a 4-byte stack integer matching `cb_attribute = 4` on Windows.
    unsafe {
        let _ = DwmSetWindowAttribute(
            raw_hwnd as usize,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn apply_rounded_corners(_raw_hwnd: u64) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_saved_gui_state_json() {
        let dir = std::env::temp_dir().join(format!("ypm_gui_state_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let sample = SavedGuiState {
            page: "PlaylistDetail".to_string(),
            active_playlist: Some("Sample Mix".to_string()),
            active_section: None,
            active_status: Some(StatusFilter::Pending),
            mode: "Raw".to_string(),
            track_layout: "Grid".to_string(),
            query: "synth".to_string(),
            sections_open: false,
            tools_open: false,
            console_open: Some(false),
            console_window_open: true,
            rail_width: 220.0,
            sections_width: 340.0,
            console_height: 200.0,
            window_width: 1400.0,
            window_height: 900.0,
            tracks_scroll_y: 425.5,
            raw_scroll_y: 120.0,
            sections_scroll_y: 40.0,
            home_scroll_y: 15.0,
            settings_scroll_y: 80.0,
            deps_prompt_dismissed: true,
        };
        save(&dir, &sample).expect("save gui state");
        let loaded = load(&dir);
        assert_eq!(loaded.page, "PlaylistDetail");
        assert_eq!(loaded.active_playlist.as_deref(), Some("Sample Mix"));
        assert_eq!(loaded.active_status, Some(StatusFilter::Pending));
        assert_eq!(loaded.mode, "Raw");
        assert!(loaded.deps_prompt_dismissed);

        let mut gui_cfg = GuiConfig {
            light_mode: true,
            console_mode: "window".to_string(),
            thumb_quality: "max".to_string(),
            bg_color: "#112233".to_string(),
            ..Default::default()
        };
        save_gui_config(&dir, &gui_cfg).expect("save gui.toml");
        gui_cfg = load_gui_config(&dir);
        assert!(gui_cfg.light_mode);
        assert_eq!(gui_cfg.console_mode, "window");
        assert_eq!(gui_cfg.thumb_quality, "max");
        assert_eq!(gui_cfg.bg_color, "#112233");
        assert_eq!(loaded.track_layout, "Grid");
        assert!(!loaded.sections_open);
        assert!(!loaded.tools_open);
        assert!(loaded.console_window_open);
        assert_eq!(loaded.tracks_scroll_y, 425.5);

        let _ = fs::remove_dir_all(&dir);
    }
}
