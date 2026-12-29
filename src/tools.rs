//! Locates yt-dlp, ffmpeg, and Firefox (in `~/.ypm/tools` or PATH) and spawns hidden subprocesses.

use crate::config::{self, Config};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;

use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// How often background loops check `yt-dlp` for updates.
pub const YTDLP_UPDATE_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolReport {
    pub ytdlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub firefox: Option<PathBuf>,
    pub js_runtime: Option<(&'static str, PathBuf)>,
}

pub fn inspect_tools(home: &Path, cfg: &Config) -> ToolReport {
    ToolReport {
        ytdlp: find_binary(home, &cfg.ytdlp_path),
        ffmpeg: find_binary(home, &cfg.ffmpeg_path),
        firefox: find_firefox(),
        js_runtime: find_js_runtime(Some(home), &cfg.js_runtime_path),
    }
}

/// Formats detected paths and version status for `ypm check`.
pub fn format_report(home: &Path, cfg: &Config) -> Vec<String> {
    let report = inspect_tools(home, cfg);
    let mut lines = vec![
        format!("Home directory : {}", home.display()),
        format!(
            "Playlists dir  : {}",
            config::resolve_path(home, &cfg.playlists_dir).display()
        ),
        format!(
            "Downloads dir  : {}",
            config::resolve_path(home, &cfg.downloads_dir).display()
        ),
        format_cli_line("yt-dlp", report.ytdlp.as_deref(), "--version"),
        format_cli_line("ffmpeg", report.ffmpeg.as_deref(), "-version"),
        format_line("firefox", report.firefox.as_deref()),
        match &report.js_runtime {
            Some((rt, path)) => format!("  [ok]      js       -> {} ({rt})", path.display()),
            None => "  [missing] js       -> (deno/node/bun/quickjs)".to_string(),
        },
    ];

    if report.ytdlp.is_none() || report.ffmpeg.is_none() || report.js_runtime.is_none() {
        lines.push(format!(
            "\nMissing CLI tools can be placed in {} or installed on your system PATH.",
            home.join("tools").display()
        ));
    }
    if report.firefox.is_none() {
        lines.push(
            "Firefox was not found. Install Firefox and sign in to your media provider if downloads require cookies."
                .to_string(),
        );
    }
    lines
}

fn format_cli_line(name: &str, found: Option<&Path>, version_arg: &str) -> String {
    let Some(path) = found else {
        return format!("  [missing] {name:<8}");
    };
    let runnable = hidden_command(&path.to_string_lossy())
        .arg(version_arg)
        .output()
        .is_ok_and(|o| o.status.success());
    let state = if runnable { "[ok]" } else { "[error]" };
    format!("  {state:<9} {name:<8} -> {}", path.display())
}

fn format_line(name: &str, found: Option<&Path>) -> String {
    match found {
        Some(path) => format!("  [ok]      {name:<8} -> {}", path.display()),
        None => format!("  [missing] {name:<8}"),
    }
}

/// Prevents flashing console windows on Windows when running CLI tools in the background.
pub fn hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub fn curl_bin() -> &'static str {
    if cfg!(windows) { "curl.exe" } else { "curl" }
}

/// Opens an http/https link in the user's default browser.
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut core::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show_cmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = std::ffi::OsStr::new(url)
            .encode_wide()
            .chain(Some(0))
            .collect();
        // Safe: both strings are valid null-terminated UTF-16 buffers outliving the call.
        unsafe {
            let _ = ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

/// Opens the OS file manager at `path` (selecting files or opening directories directly).
pub fn reveal_in_explorer(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            let _ = Command::new("explorer.exe").arg(path).spawn();
        } else if path.is_file() {
            // Pass unescaped `/select,"<path>"` so explorer selects filenames containing spaces or commas cleanly.
            let _ = Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{}\"", path.display()))
                .spawn();
        } else if let Some(parent) = path.parent() {
            if parent.is_dir() {
                let _ = Command::new("explorer.exe").arg(parent).spawn();
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if path.is_dir() {
            let _ = Command::new("open").arg(path).spawn();
        } else if path.is_file() {
            let _ = Command::new("open").args(["-R", &path.to_string_lossy()]).spawn();
        } else if let Some(parent) = path.parent() {
            let _ = Command::new("open").arg(parent).spawn();
        }
    }
    #[cfg(target_os = "linux")]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
}

/// Locates a sibling `ypm` / `ypm-gui` binary next to the current executable, or on `PATH`.
pub fn find_app_binary(name: &str) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        let candidate = dir.join(&bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_in_path(&bin_name)
}

/// Opens the user's system terminal app running the interactive `ypm console` tailing `log_path`.
pub fn open_external_terminal(log_path: &Path) {
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if !log_path.is_file() {
        let _ = std::fs::write(log_path, "");
    }
    let exe = find_app_binary("ypm");

    #[cfg(target_os = "windows")]
    {
        let ps_cmd = if let Some(bin) = exe {
            let bin_s = bin.display().to_string().replace('\'', "''");
            let log_s = log_path.display().to_string().replace('\'', "''");
            format!("& '{bin_s}' console --log '{log_s}'")
        } else {
            let escaped = log_path.display().to_string().replace('\'', "''");
            format!("Get-Content -LiteralPath '{escaped}' -Wait -Tail 80")
        };
        if find_in_path("wt.exe").is_some() {
            let _ = Command::new("wt.exe")
                .args(["powershell.exe", "-NoLogo", "-NoExit", "-Command", &ps_cmd])
                .spawn();
        } else {
            let _ = Command::new("cmd.exe")
                .args([
                    "/C",
                    "start",
                    "ypm Console",
                    "powershell.exe",
                    "-NoLogo",
                    "-NoExit",
                    "-Command",
                    &ps_cmd,
                ])
                .spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let script = if let Some(bin) = exe {
            let bin_s = bin.display().to_string().replace('\'', "'\\''");
            let log_s = log_path.display().to_string().replace('\'', "'\\''");
            format!("tell application \"Terminal\" to do script \"'{bin_s}' console --log '{log_s}'\"")
        } else {
            let escaped = log_path.display().to_string().replace('\'', "'\\''");
            format!("tell application \"Terminal\" to do script \"tail -n 80 -f '{escaped}'\"")
        };
        let _ = Command::new("osascript").args(["-e", &script]).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let shell_cmd = if let Some(bin) = exe {
            let bin_s = bin.display().to_string().replace('\'', "'\\''");
            let log_s = log_path.display().to_string().replace('\'', "'\\''");
            format!("'{bin_s}' console --log '{log_s}'")
        } else {
            format!("tail -n 80 -f '{}'", log_path.display())
        };
        let _ = Command::new("x-terminal-emulator")
            .args(["-e", "sh", "-c", &shell_cmd])
            .spawn()
            .or_else(|_| Command::new("xterm").args(["-e", &shell_cmd]).spawn());
    }
}

#[cfg(target_os = "windows")]
mod win_dialog {
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    #[repr(C)]
    pub struct OpenFileNameW {
        pub l_struct_size: u32,
        pub hwnd_owner: isize,
        pub h_instance: isize,
        pub lpstr_filter: *const u16,
        pub lpstr_custom_filter: *mut u16,
        pub n_max_cust_filter: u32,
        pub n_filter_index: u32,
        pub lpstr_file: *mut u16,
        pub n_max_file: u32,
        pub lpstr_file_title: *mut u16,
        pub n_max_file_title: u32,
        pub lpstr_initial_dir: *const u16,
        pub lpstr_title: *const u16,
        pub flags: u32,
        pub n_file_offset: u16,
        pub n_file_extension: u16,
        pub lpstr_def_ext: *const u16,
        pub l_cust_data: isize,
        pub lpfn_hook: usize,
        pub lp_template_name: *const u16,
        pub pv_reserved: *mut core::ffi::c_void,
        pub dw_reserved: u32,
        pub flags_ex: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetForegroundWindow() -> isize;
    }

    pub fn is_left_mouse_down() -> bool {
        // High bit set while the physical primary mouse button is held, even inside Win32 drag loops.
        unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 }
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut core::ffi::c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(pv: *mut core::ffi::c_void);
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut core::ffi::c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut core::ffi::c_void,
        ) -> i32;
    }

    #[repr(C)]
    struct IUnknownVtbl {
        _query_interface: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    }

    #[repr(C)]
    struct IShellItemVtbl {
        base: IUnknownVtbl,
        _bind_to_handler: usize,
        _get_parent: usize,
        get_display_name: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            u32,
            *mut *mut u16,
        ) -> i32,
    }

    #[repr(C)]
    struct IFileOpenDialogVtbl {
        base: IUnknownVtbl,
        show: unsafe extern "system" fn(*mut core::ffi::c_void, isize) -> i32,
        _set_file_types: usize,
        _set_file_type_index: usize,
        _get_file_type_index: usize,
        _advise: usize,
        _unadvise: usize,
        set_options: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> i32,
        get_options: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> i32,
        _set_default_folder: usize,
        _set_folder: usize,
        _get_folder: usize,
        _get_current_selection: usize,
        _set_file_name: usize,
        _get_file_name: usize,
        set_title: unsafe extern "system" fn(*mut core::ffi::c_void, *const u16) -> i32,
        _set_ok_button_label: usize,
        _set_file_name_label: usize,
        get_result: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            *mut *mut core::ffi::c_void,
        ) -> i32,
    }

    const CLSID_FILE_OPEN_DIALOG: Guid = Guid {
        data1: 0xDC1C_5A9C,
        data2: 0xE88A,
        data3: 0x4DDE,
        data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
    };
    const IID_IFILE_OPEN_DIALOG: Guid = Guid {
        data1: 0xD57C_7288,
        data2: 0xD4AD,
        data3: 0x4768,
        data4: [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
    };
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const FOS_NOCHANGEDIR: u32 = 0x0000_0008;
    const FOS_PICKFOLDERS: u32 = 0x0000_0020;
    const FOS_FORCEFILESYSTEM: u32 = 0x0000_0040;
    const SIGDN_FILESYSPATH: u32 = 0x8005_8000;

    unsafe fn wide_ptr_to_path(ptr: *const u16) -> Option<PathBuf> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        if len == 0 {
            return None;
        }
        let slice = unsafe { core::slice::from_raw_parts(ptr, len) };
        Some(PathBuf::from(OsString::from_wide(slice)))
    }

    /// Opens the modern Windows `IFileOpenDialog` in folder mode, owned by the active `ypm` window.
    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        let title_w = to_wide_nul(OsStr::new(title));

        // Safety: COM vtable layouts match Windows `shobjidl_core.h`; every acquired interface
        // and `CoTaskMem` string is released before returning.
        unsafe {
            let owner = GetForegroundWindow();
            let hr_co = CoInitializeEx(core::ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let mut dialog: *mut core::ffi::c_void = core::ptr::null_mut();
            let hr_create = CoCreateInstance(
                &CLSID_FILE_OPEN_DIALOG,
                core::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IFILE_OPEN_DIALOG,
                &mut dialog,
            );
            let mut picked = None;
            if hr_create >= 0 && !dialog.is_null() {
                let vtbl = &*(*(dialog as *const *const IFileOpenDialogVtbl));
                let mut opts: u32 = 0;
                let _ = (vtbl.get_options)(dialog, &mut opts);
                let _ = (vtbl.set_options)(
                    dialog,
                    opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR,
                );
                let _ = (vtbl.set_title)(dialog, title_w.as_ptr());
                if (vtbl.show)(dialog, owner) >= 0 {
                    let mut item: *mut core::ffi::c_void = core::ptr::null_mut();
                    if (vtbl.get_result)(dialog, &mut item) >= 0 && !item.is_null() {
                        let item_vtbl = &*(*(item as *const *const IShellItemVtbl));
                        let mut name_ptr: *mut u16 = core::ptr::null_mut();
                        if (item_vtbl.get_display_name)(item, SIGDN_FILESYSPATH, &mut name_ptr) >= 0
                        {
                            picked = wide_ptr_to_path(name_ptr);
                            CoTaskMemFree(name_ptr as *mut core::ffi::c_void);
                        }
                        (item_vtbl.base.release)(item);
                    }
                }
                (vtbl.base.release)(dialog);
            }
            if hr_co >= 0 {
                CoUninitialize();
            }
            picked
        }
    }

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_HIDEREADONLY: u32 = 0x0000_0004;

    fn to_wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn pick_file(initial_dir: Option<&Path>, title: &str, filter_str: &str) -> Option<PathBuf> {
        let filter: Vec<u16> = filter_str.encode_utf16().collect();
        let title_w = to_wide_nul(OsStr::new(title));
        let init_w = initial_dir
            .filter(|p| p.is_dir())
            .map(|p| to_wide_nul(p.as_os_str()));
        let mut file_buf = vec![0u16; 4096];

        // Safety: all pointers point into live Rust slices/vecs for the duration of `GetOpenFileNameW`.
        unsafe {
            let owner = GetForegroundWindow();
            let hr = CoInitializeEx(core::ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let mut ofn = OpenFileNameW {
                l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
                hwnd_owner: owner,
                h_instance: 0,
                lpstr_filter: filter.as_ptr(),
                lpstr_custom_filter: core::ptr::null_mut(),
                n_max_cust_filter: 0,
                n_filter_index: 1,
                lpstr_file: file_buf.as_mut_ptr(),
                n_max_file: file_buf.len() as u32,
                lpstr_file_title: core::ptr::null_mut(),
                n_max_file_title: 0,
                lpstr_initial_dir: init_w.as_ref().map_or(core::ptr::null(), |v| v.as_ptr()),
                lpstr_title: title_w.as_ptr(),
                flags: OFN_EXPLORER
                    | OFN_FILEMUSTEXIST
                    | OFN_PATHMUSTEXIST
                    | OFN_NOCHANGEDIR
                    | OFN_HIDEREADONLY,
                n_file_offset: 0,
                n_file_extension: 0,
                lpstr_def_ext: core::ptr::null(),
                l_cust_data: 0,
                lpfn_hook: 0,
                lp_template_name: core::ptr::null(),
                pv_reserved: core::ptr::null_mut(),
                dw_reserved: 0,
                flags_ex: 0,
            };
            let ok = GetOpenFileNameW(&mut ofn) != 0;
            if hr >= 0 {
                CoUninitialize();
            }
            if !ok {
                return None;
            }
        }

        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        if len == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&file_buf[..len])))
    }
}

/// Opens a native file dialog starting at `initial_dir` so the user can choose a `.md` playlist file.
pub fn pick_markdown_file(initial_dir: Option<&Path>, title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return win_dialog::pick_file(
            initial_dir,
            title,
            "Markdown files (*.md)\0*.md\0All files (*.*)\0*.*\0\0",
        );
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("osascript");
        cmd.arg("-e")
            .arg(format!(
                "POSIX path of (choose file with prompt \"{}\" of type {{\"md\"}})",
                title.replace('"', "\\\"")
            ));
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(target_os = "linux")]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--title", title, "--file-filter=*.md"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (initial_dir, title);
        None
    }
}

/// Opens a native file dialog so the user can pick a tool executable.
pub fn pick_executable_file(initial_dir: Option<&Path>, title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return win_dialog::pick_file(
            initial_dir,
            title,
            "Executables (*.exe;*.cmd;*.bat)\0*.exe;*.cmd;*.bat\0All files (*.*)\0*.*\0\0",
        );
    }

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .arg("-e")
            .arg(format!(
                "POSIX path of (choose file with prompt \"{}\")",
                title.replace('"', "\\\"")
            ))
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(target_os = "linux")]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--title", title])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (initial_dir, title);
        None
    }
}

/// Opens a native folder picker dialog so the user can choose a directory.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return win_dialog::pick_folder(title);
    }

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .arg("-e")
            .arg(format!(
                "POSIX path of (choose folder with prompt \"{}\")",
                title.replace('"', "\\\"")
            ))
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(target_os = "linux")]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--directory", "--title", title])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (!chosen.is_empty()).then(|| PathBuf::from(chosen));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = title;
        None
    }
}

/// Checks whether the physical left mouse button is currently held down.
pub fn is_left_mouse_down() -> bool {
    #[cfg(target_os = "windows")]
    {
        return win_dialog::is_left_mouse_down();
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Runs `yt-dlp -U` cleanly in the background and returns a short status line.
pub fn update_ytdlp(home: &Path, cfg: &Config) -> Result<String, String> {
    let Some(ytdlp) = find_binary(home, &cfg.ytdlp_path) else {
        return Err("yt-dlp not found; skipping update check".to_string());
    };

    let out = hidden_command(&ytdlp.to_string_lossy())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .arg("-U")
        .output()
        .map_err(|e| format!("Failed running yt-dlp -U: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let summary = summarize_ytdlp_update(out.status.success(), &stdout, &stderr)?;

    // On Windows self-update finishes replacing the .exe shortly after yt-dlp exits.
    if cfg!(windows) && summary.to_ascii_lowercase().contains("updated yt-dlp") {
        std::thread::sleep(Duration::from_millis(1500));
    }

    Ok(summary)
}

fn summarize_ytdlp_update(success: bool, stdout: &str, stderr: &str) -> Result<String, String> {
    let pick_line = |text: &str| -> Option<String> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        lines
            .iter()
            .rev()
            .find(|l| {
                let lower = l.to_ascii_lowercase();
                lower.contains("up to date") || lower.contains("updated yt-dlp")
            })
            .or_else(|| lines.last())
            .map(|s| (*s).to_string())
    };

    if success {
        return Ok(pick_line(stdout)
            .or_else(|| pick_line(stderr))
            .unwrap_or_else(|| "yt-dlp update check completed".to_string()));
    }

    let raw_err = pick_line(stderr)
        .or_else(|| pick_line(stdout))
        .unwrap_or_else(|| "unknown error".to_string());
    let clean_err = raw_err
        .strip_prefix("ERROR:")
        .map(str::trim)
        .unwrap_or(&raw_err)
        .to_string();
    Err(clean_err)
}

/// Checks explicit path, `<home>/tools`, then `PATH`.
pub fn find_binary(home: &Path, configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        return None;
    }

    let direct = Path::new(trimmed);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }

    let bin_name = with_exe_suffix(trimmed);
    let local_tool = home.join("tools").join(&bin_name);
    if local_tool.is_file() {
        return Some(local_tool);
    }

    if test_hides_system_tool(trimmed) {
        return None;
    }

    find_in_path(&bin_name)
}

/// Checks PATH and OS install dirs for Firefox binary (avoids AppData since uninstall leaves profiles behind).
pub fn find_firefox() -> Option<PathBuf> {
    if test_hides_system_tool("firefox") {
        return None;
    }
    let bin = if cfg!(windows) {
        "firefox.exe"
    } else {
        "firefox"
    };
    if let Some(found) = find_in_path(bin) {
        return Some(found);
    }

    for candidate in os_firefox_candidates() {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn infer_js_runtime_name(path: &Path) -> &'static str {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem.starts_with("node") {
        "node"
    } else if stem.starts_with("bun") {
        "bun"
    } else if stem.starts_with("qjs") || stem.starts_with("quickjs") {
        "quickjs"
    } else {
        "deno"
    }
}

/// Finds an installed JavaScript runtime (checks explicit setting, `<home>/tools/deno`, then PATH)
/// so `yt-dlp` can solve YouTube EJS challenges.
pub fn find_js_runtime(home: Option<&Path>, configured: &str) -> Option<(&'static str, PathBuf)> {
    let trimmed = configured.trim().trim_matches('"');
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
        let explicit = PathBuf::from(trimmed);
        if explicit.is_file() {
            return Some((infer_js_runtime_name(&explicit), explicit));
        }
        if let Some(found) = find_in_path(trimmed) {
            return Some((infer_js_runtime_name(&found), found));
        }
    }
    if let Some(h) = home {
        let deno_bin = if cfg!(windows) { "deno.exe" } else { "deno" };
        let local = h.join("tools").join(deno_bin);
        if local.is_file() {
            return Some(("deno", local));
        }
    }
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[
            ("deno", &["deno.exe"]),
            ("node", &["node.exe"]),
            ("bun", &["bun.exe"]),
            ("quickjs", &["qjs.exe", "quickjs.exe"]),
        ]
    } else {
        &[
            ("deno", &["deno"]),
            ("node", &["node"]),
            ("bun", &["bun"]),
            ("quickjs", &["qjs", "quickjs"]),
        ]
    };
    for &(runtime, bins) in candidates {
        for &bin in bins {
            if let Some(path) = find_in_path(bin) {
                return Some((runtime, path));
            }
        }
    }
    None
}

/// Downloads Deno into `<home>/tools` if no supported JS runtime is currently installed.
pub fn install_js_runtime(
    home: &Path,
    log: Option<&Sender<String>>,
    force_local: bool,
) -> Result<String, String> {
    if !force_local {
        if let Some((rt, path)) = find_js_runtime(Some(home), "") {
            return Ok(format!("JS runtime already installed ({rt}: {})", path.display()));
        }
    } else {
        let local = home
            .join("tools")
            .join(if cfg!(windows) { "deno.exe" } else { "deno" });
        if local.is_file() {
            return Ok(format!("JS runtime already installed (deno: {})", local.display()));
        }
    }
    let emit = |msg: String| {
        if let Some(tx) = log {
            let _ = tx.send(msg);
        }
    };
    let tools_dir = home.join("tools");
    fs::create_dir_all(&tools_dir)
        .map_err(|e| format!("Failed to create {}: {e}", tools_dir.display()))?;

    emit("Downloading Deno...".to_string());
    let (url, archive_name, bin_name) = deno_release_asset();
    let stage = home.join("cache").join("deno_install_tmp");
    let _ = fs::remove_dir_all(&stage);
    let extract_dir = stage.join("extracted");
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Failed creating staging dir {}: {e}", extract_dir.display()))?;

    let archive_path = stage.join(archive_name);
    if let Err(err) = download_file_to(url, &archive_path) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let extract_out = hidden_command("tar")
        .arg("-xf")
        .arg(&archive_path)
        .arg("-C")
        .arg(&extract_dir)
        .output()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&stage);
            format!("Failed running tar to extract Deno: {e}")
        })?;
    if !extract_out.status.success() {
        let err = String::from_utf8_lossy(&extract_out.stderr).trim().to_string();
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("Failed extracting Deno archive: {err}"));
    }

    let Some(found_bin) = find_file_named(&extract_dir, bin_name) else {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("Could not locate {bin_name} inside downloaded archive"));
    };

    let dest = tools_dir.join(bin_name);
    let tmp_dest = tools_dir.join(format!("{bin_name}.download"));
    let _ = fs::remove_file(&tmp_dest);
    if let Err(err) = fs::copy(&found_bin, &tmp_dest) {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("Failed copying {bin_name}: {err}"));
    }
    let _ = fs::remove_dir_all(&stage);
    make_executable_if_unix(&tmp_dest)?;
    fs::rename(&tmp_dest, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp_dest);
        format!("Failed finalizing {}: {e}", dest.display())
    })?;
    emit(format!("Installed Deno -> {}", dest.display()));
    Ok(format!("Installed Deno -> {}", dest.display()))
}

fn deno_release_asset() -> (&'static str, &'static str, &'static str) {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "aarch64") => (
            "https://github.com/denoland/deno/releases/latest/download/deno-aarch64-pc-windows-msvc.zip",
            "deno.zip",
            "deno.exe",
        ),
        ("windows", _) => (
            "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip",
            "deno.zip",
            "deno.exe",
        ),
        ("macos", "aarch64") => (
            "https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip",
            "deno.zip",
            "deno",
        ),
        ("macos", _) => (
            "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-apple-darwin.zip",
            "deno.zip",
            "deno",
        ),
        (_, "aarch64") => (
            "https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip",
            "deno.zip",
            "deno",
        ),
        _ => (
            "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip",
            "deno.zip",
            "deno",
        ),
    }
}

// Debug builds can hide system PATH/OS installs via YPM_TEST_HIDE_SYSTEM_TOOLS without touching release code.
#[cfg(debug_assertions)]
fn test_hides_system_tool(tool: &str) -> bool {
    let base = Path::new(tool)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(tool);
    env::var("YPM_TEST_HIDE_SYSTEM_TOOLS")
        .ok()
        .is_some_and(|raw| {
            raw.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(base))
        })
}

#[cfg(not(debug_assertions))]
fn test_hides_system_tool(_tool: &str) -> bool {
    false
}

/// Downloads missing required CLI tools (`yt-dlp`, `ffmpeg`, `deno`) into `<home>/tools`.
pub fn install_required_tools(
    home: &Path,
    cfg: &Config,
    log: Option<&Sender<String>>,
    force_local: bool,
) -> Result<String, String> {
    let tools_dir = home.join("tools");
    fs::create_dir_all(&tools_dir)
        .map_err(|e| format!("Failed to create {}: {e}", tools_dir.display()))?;

    let emit = |msg: String| {
        if let Some(tx) = log {
            let _ = tx.send(msg);
        }
    };

    let has_local = |names: &[&str]| names.iter().any(|n| tools_dir.join(n).is_file());
    let need_ytdlp = if force_local {
        !has_local(&["yt-dlp.exe", "yt-dlp"])
    } else {
        find_binary(home, &cfg.ytdlp_path).is_none()
    };
    let need_ffmpeg = if force_local {
        !has_local(&["ffmpeg.exe", "ffmpeg"])
    } else {
        find_binary(home, &cfg.ffmpeg_path).is_none()
    };
    let need_js = if force_local {
        !has_local(&["deno.exe", "deno"])
    } else {
        find_js_runtime(Some(home), &cfg.js_runtime_path).is_none()
    };

    let mut installed = Vec::new();
    if need_ytdlp {
        emit("Downloading yt-dlp...".to_string());
        let path = install_ytdlp(home)?;
        emit(format!("Installed yt-dlp -> {}", path.display()));
        installed.push("yt-dlp");
    }
    if need_ffmpeg {
        emit("Downloading ffmpeg...".to_string());
        let path = install_ffmpeg(home)?;
        emit(format!("Installed ffmpeg -> {}", path.display()));
        installed.push("ffmpeg");
    }
    if need_js {
        install_js_runtime(home, log, force_local)?;
        installed.push("deno");
    }

    if installed.is_empty() {
        Ok("Required tools already installed (yt-dlp, ffmpeg, js runtime)".to_string())
    } else {
        Ok(format!("Installed {}", installed.join(", ")))
    }
}

/// Launches Firefox installation via the OS package manager or opens Mozilla's download page.
pub fn install_firefox() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        if find_in_path("winget.exe").is_some() {
            let out = hidden_command("winget.exe")
                .args([
                    "install",
                    "-e",
                    "--id",
                    "Mozilla.Firefox",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                ])
                .output()
                .map_err(|e| format!("Failed launching winget: {e}"))?;
            if out.status.success() {
                return Ok("Firefox installation finished".to_string());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if find_in_path("brew").is_some() {
            let out = Command::new("brew")
                .args(["install", "--cask", "firefox"])
                .output()
                .map_err(|e| format!("Failed launching Homebrew: {e}"))?;
            if out.status.success() {
                return Ok("Firefox installation finished".to_string());
            }
        }
    }

    open_url("https://www.mozilla.org/firefox/new/");
    Ok("Opened Firefox download page in browser".to_string())
}

fn install_ytdlp(home: &Path) -> Result<PathBuf, String> {
    let (url, bin_name) = ytdlp_release_asset();
    let tools_dir = home.join("tools");
    let dest = tools_dir.join(bin_name);
    let tmp = tools_dir.join(format!("{bin_name}.download"));
    let _ = fs::remove_file(&tmp);

    download_file_to(url, &tmp)?;
    make_executable_if_unix(&tmp)?;
    fs::rename(&tmp, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed finalizing {}: {e}", dest.display())
    })?;
    Ok(dest)
}

fn install_ffmpeg(home: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        if find_in_path("brew").is_some() {
            let out = Command::new("brew")
                .args(["install", "ffmpeg"])
                .output()
                .map_err(|e| format!("Failed running Homebrew: {e}"))?;
            if out.status.success() {
                if let Some(found) = find_in_path("ffmpeg") {
                    return Ok(found);
                }
            }
        }
        open_url("https://ffmpeg.org/download.html#build-mac");
        return Err("Automatic ffmpeg download is not bundled for macOS; install via Homebrew (`brew install ffmpeg`) and click Refresh.".to_string());
    }

    #[cfg(not(target_os = "macos"))]
    {
        let (url, archive_name, bin_name) = ffmpeg_release_asset();
        let stage = home.join("cache").join("ffmpeg_install_tmp");
        let _ = fs::remove_dir_all(&stage);
        let extract_dir = stage.join("extracted");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("Failed creating staging dir {}: {e}", extract_dir.display()))?;

        let archive_path = stage.join(archive_name);
        if let Err(err) = download_file_to(url, &archive_path) {
            let _ = fs::remove_dir_all(&stage);
            return Err(err);
        }

        let extract_out = hidden_command("tar")
            .arg("-xf")
            .arg(&archive_path)
            .arg("-C")
            .arg(&extract_dir)
            .output()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&stage);
                format!("Failed running tar to extract ffmpeg: {e}")
            })?;
        if !extract_out.status.success() {
            let err = String::from_utf8_lossy(&extract_out.stderr).trim().to_string();
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("Failed extracting ffmpeg archive: {err}"));
        }

        let Some(found_bin) = find_file_named(&extract_dir, bin_name) else {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("Could not locate {bin_name} inside downloaded archive"));
        };

        let dest = home.join("tools").join(bin_name);
        let tmp_dest = home.join("tools").join(format!("{bin_name}.download"));
        let _ = fs::remove_file(&tmp_dest);
        if let Err(err) = fs::copy(&found_bin, &tmp_dest) {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("Failed copying {bin_name}: {err}"));
        }
        let _ = fs::remove_dir_all(&stage);
        make_executable_if_unix(&tmp_dest)?;
        fs::rename(&tmp_dest, &dest).map_err(|e| {
            let _ = fs::remove_file(&tmp_dest);
            format!("Failed finalizing {}: {e}", dest.display())
        })?;
        Ok(dest)
    }
}

fn download_file_to(url: &str, dest: &Path) -> Result<(), String> {
    let out = hidden_command(curl_bin())
        .args(["-fL", "--retry", "2", "--connect-timeout", "15", "-o"])
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| format!("Failed invoking {}: {e}", curl_bin()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("Download failed ({url})")
        } else {
            stderr
        });
    }
    let meta = fs::metadata(dest).map_err(|e| format!("Downloaded file missing: {e}"))?;
    if meta.len() == 0 {
        return Err(format!("Downloaded file from {url} was empty"));
    }
    Ok(())
}

fn ytdlp_release_asset() -> (&'static str, &'static str) {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "aarch64") => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_arm64.exe",
            "yt-dlp.exe",
        ),
        ("windows", "x86") => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_x86.exe",
            "yt-dlp.exe",
        ),
        ("windows", _) => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            "yt-dlp.exe",
        ),
        ("macos", _) => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos",
            "yt-dlp",
        ),
        (_, "aarch64") => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64",
            "yt-dlp",
        ),
        _ => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux",
            "yt-dlp",
        ),
    }
}

#[cfg(not(target_os = "macos"))]
fn ffmpeg_release_asset() -> (&'static str, &'static str, &'static str) {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "aarch64") => (
            "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-winarm64-gpl.zip",
            "ffmpeg.zip",
            "ffmpeg.exe",
        ),
        ("windows", _) => (
            "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
            "ffmpeg.zip",
            "ffmpeg.exe",
        ),
        (_, "aarch64") => (
            "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz",
            "ffmpeg.tar.xz",
            "ffmpeg",
        ),
        _ => (
            "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz",
            "ffmpeg.tar.xz",
            "ffmpeg",
        ),
    }
}

#[cfg(not(target_os = "macos"))]
fn find_file_named(dir: &Path, target: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().and_then(|n| n.to_str()) == Some(target) {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = find_file_named(&p, target) {
                return Some(found);
            }
        }
    }
    None
}

fn make_executable_if_unix(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| format!("Failed reading permissions: {e}"))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("Failed setting executable bit: {e}"))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    env::split_paths(&path_var)
        .map(|dir| dir.join(binary_name))
        .find(|full| full.is_file())
}

fn with_exe_suffix(name: &str) -> String {
    if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn os_firefox_candidates() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut out = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Some(root) = env::var_os(env_key) {
                out.push(
                    PathBuf::from(root)
                        .join("Mozilla Firefox")
                        .join("firefox.exe"),
                );
            }
        }
        out
    }

    #[cfg(target_os = "macos")]
    {
        let mut out = vec![PathBuf::from(
            "/Applications/Firefox.app/Contents/MacOS/firefox",
        )];
        if let Some(home) = env::var_os("HOME") {
            out.push(
                PathBuf::from(home).join("Applications/Firefox.app/Contents/MacOS/firefox"),
            );
        }
        out
    }

    #[cfg(target_os = "linux")]
    {
        let mut out = vec![
            PathBuf::from("/usr/bin/firefox"),
            PathBuf::from("/usr/bin/firefox-esr"),
            PathBuf::from("/snap/bin/firefox"),
            PathBuf::from("/var/lib/flatpak/exports/bin/org.mozilla.firefox"),
            PathBuf::from("/usr/local/bin/firefox"),
            PathBuf::from("/opt/firefox/firefox"),
        ];
        if let Some(home) = env::var_os("HOME") {
            out.push(PathBuf::from(home).join("firefox/firefox"));
        }
        out
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_release_asset_urls() {
        let (yt_url, yt_bin) = ytdlp_release_asset();
        assert!(yt_url.starts_with("https://github.com/yt-dlp/yt-dlp/"));
        assert!(yt_bin.starts_with("yt-dlp"));
    }

    #[test]
    fn finds_binary_inside_home_tools_folder() {
        let dir = env::temp_dir().join(format!("ypm_tools_test_{}", std::process::id()));
        let tools_dir = dir.join("tools");
        let _ = fs::create_dir_all(&tools_dir);

        let exe_name = with_exe_suffix("sample-tool");
        let fake_bin = tools_dir.join(&exe_name);
        fs::write(&fake_bin, b"").expect("write dummy tool");

        assert_eq!(find_binary(&dir, "sample-tool"), Some(fake_bin));
        assert_eq!(find_binary(&dir, "nonexistent_tool_xyz_123"), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarizes_ytdlp_update_outputs() {
        let current = summarize_ytdlp_update(
            true,
            "Current version: stable@2026.01.01\nyt-dlp is up to date (stable@2026.01.01)\n",
            "",
        );
        assert_eq!(current.unwrap(), "yt-dlp is up to date (stable@2026.01.01)");

        let upgraded = summarize_ytdlp_update(
            true,
            "Current version: stable@2026.01.01\nLatest version: stable@2026.02.01\nUpdated yt-dlp to stable@2026.02.01\n",
            "",
        );
        assert_eq!(upgraded.unwrap(), "Updated yt-dlp to stable@2026.02.01");

        let err = summarize_ytdlp_update(false, "", "ERROR: Installed via package manager");
        assert_eq!(err.unwrap_err(), "Installed via package manager");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_openfilename_struct_matches_win64_abi() {
        assert_eq!(std::mem::size_of::<win_dialog::OpenFileNameW>(), 152);
    }
}
