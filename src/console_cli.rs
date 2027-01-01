//! Interactive terminal console (`ypm console`) with live log tailing that preserves the typed prompt.

use crate::cli::{self, Command};
use crate::commands;
use crate::config;
use crate::daemon;
use crate::sync;
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const TAIL_INIT_LINES: usize = 40;
const TAIL_POLL: Duration = Duration::from_millis(150);

struct TermState {
    input: String,
    cursor: usize,
    use_ansi: bool,
}

impl TermState {
    fn redraw_prompt(&self) {
        let mut out = io::stdout();
        if self.use_ansi {
            let _ = write!(out, "\r\x1b[2K> {}", self.input);
            let back = self.input.chars().count().saturating_sub(self.cursor);
            if back > 0 {
                let _ = write!(out, "\x1b[{back}D");
            }
        } else {
            let _ = write!(out, "> {}", self.input);
        }
        let _ = out.flush();
    }

    fn print_line(&self, line: &str) {
        let mut out = io::stdout();
        if self.use_ansi {
            let _ = write!(out, "\r\x1b[2K{line}\n> {}", self.input);
            let back = self.input.chars().count().saturating_sub(self.cursor);
            if back > 0 {
                let _ = write!(out, "\x1b[{back}D");
            }
        } else {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

enum KeyEvent {
    Char(char),
    Backspace,
    Delete,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Interrupt,
    Eof,
}

/// Runs the interactive console, tailing `override_log` or `<home>/cache/logs/daemon.log`.
pub fn run(home: &Path, override_log: Option<PathBuf>) -> Result<(), String> {
    let has_override_log = override_log.is_some();
    let log_path = override_log.unwrap_or_else(|| daemon::log_file_path(home));
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if !log_path.is_file() {
        let _ = fs::write(&log_path, "");
    }

    let term = Arc::new(Mutex::new(TermState {
        input: String::new(),
        cursor: 0,
        use_ansi: true,
    }));
    let stop = Arc::new(AtomicBool::new(false));

    // Print initial banner and daemon/sync state.
    let daemon_st = daemon::status(home);
    let sync_pid = sync::active_sync_pid(home);
    let status_line = match (&daemon_st, sync_pid) {
        (Some(st), _) if st.paused => format!("ypm console (daemon pid {} - paused)", st.pid),
        (Some(st), _) => format!("ypm console (daemon pid {} - running)", st.pid),
        (None, Some(pid)) => format!("ypm console (sync running, pid {pid})"),
        (None, None) => "ypm console (daemon not running)".to_string(),
    };
    println!("{status_line}");
    println!("Type 'help' for commands, 'exit' to quit.");
    let show_recent = has_override_log || daemon_st.is_some() || sync_pid.is_some();
    let initial_offset = print_initial_tail(&log_path, show_recent, !has_override_log);

    let stop_tail = Arc::clone(&stop);
    let term_tail = Arc::clone(&term);
    let tail_path = log_path.clone();
    let tail_handle = thread::spawn(move || {
        tail_loop(&tail_path, initial_offset, &stop_tail, &term_tail);
    });

    let _mode_guard = enter_raw_mode();
    let is_tty = _mode_guard.is_tty();
    if let Ok(mut st) = term.lock() {
        st.use_ansi = is_tty;
        st.redraw_prompt();
    }

    let mut active_home = home.to_path_buf();
    let mut history: Vec<String> = crate::cache::load_command_history(home);
    let mut hist_pos: Option<usize> = None;

    if !is_tty {
        let stdin = io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            let trimmed = line.trim().to_string();
            if !trimmed.is_empty()
                && !handle_command(home, &mut active_home, &term, &trimmed, !has_override_log)
            {
                break;
            }
        }
    } else {
        while !stop.load(Ordering::Relaxed) {
            let Some(ev) = read_key() else {
                break;
            };
            match ev {
                KeyEvent::Interrupt | KeyEvent::Eof => {
                    println!();
                    break;
                }
                KeyEvent::Char(ch) => {
                    if let Ok(mut st) = term.lock() {
                        let byte_i = char_to_byte_idx(&st.input, st.cursor);
                        st.input.insert(byte_i, ch);
                        st.cursor += 1;
                        st.redraw_prompt();
                    }
                }
                KeyEvent::Backspace => {
                    if let Ok(mut st) = term.lock()
                        && st.cursor > 0
                    {
                        let end = char_to_byte_idx(&st.input, st.cursor);
                        let start = char_to_byte_idx(&st.input, st.cursor - 1);
                        st.input.replace_range(start..end, "");
                        st.cursor -= 1;
                        st.redraw_prompt();
                    }
                }
                KeyEvent::Delete => {
                    if let Ok(mut st) = term.lock() {
                        let len = st.input.chars().count();
                        if st.cursor < len {
                            let start = char_to_byte_idx(&st.input, st.cursor);
                            let end = char_to_byte_idx(&st.input, st.cursor + 1);
                            st.input.replace_range(start..end, "");
                            st.redraw_prompt();
                        }
                    }
                }
                KeyEvent::Left => {
                    if let Ok(mut st) = term.lock()
                        && st.cursor > 0
                    {
                        st.cursor -= 1;
                        st.redraw_prompt();
                    }
                }
                KeyEvent::Right => {
                    if let Ok(mut st) = term.lock()
                        && st.cursor < st.input.chars().count()
                    {
                        st.cursor += 1;
                        st.redraw_prompt();
                    }
                }
                KeyEvent::Up => {
                    if !history.is_empty() {
                        let next = match hist_pos {
                            None => history.len() - 1,
                            Some(i) => i.saturating_sub(1),
                        };
                        hist_pos = Some(next);
                        if let Ok(mut st) = term.lock() {
                            st.input = history[next].clone();
                            st.cursor = st.input.chars().count();
                            st.redraw_prompt();
                        }
                    }
                }
                KeyEvent::Down => {
                    if let Some(i) = hist_pos {
                        if let Ok(mut st) = term.lock() {
                            if i + 1 < history.len() {
                                hist_pos = Some(i + 1);
                                st.input = history[i + 1].clone();
                            } else {
                                hist_pos = None;
                                st.input.clear();
                            }
                            st.cursor = st.input.chars().count();
                            st.redraw_prompt();
                        }
                    }
                }
                KeyEvent::Enter => {
                    let cmd = if let Ok(mut st) = term.lock() {
                        let taken = st.input.trim().to_string();
                        st.input.clear();
                        st.cursor = 0;
                        let mut out = io::stdout();
                        let _ = write!(out, "\r\x1b[2K> {taken}\n");
                        let _ = out.flush();
                        taken
                    } else {
                        String::new()
                    };
                    hist_pos = None;
                    if !cmd.is_empty() {
                        if history.last().is_none_or(|h| h != &cmd) {
                            crate::cache::push_command_history(home, &mut history, &cmd);
                        }
                        if !handle_command(home, &mut active_home, &term, &cmd, !has_override_log) {
                            break;
                        }
                    }
                    if let Ok(st) = term.lock() {
                        st.redraw_prompt();
                    }
                }
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
    let _ = tail_handle.join();
    Ok(())
}

fn print_initial_tail(path: &Path, show_recent: bool, current_daemon_only: bool) -> u64 {
    let Ok(mut f) = File::open(path) else {
        return 0;
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if !show_recent {
        return len;
    }
    let mut text = String::new();
    let _ = f.read_to_string(&mut text);
    let lines: Vec<&str> = text.lines().collect();
    let session_start = if current_daemon_only {
        lines
            .iter()
            .rposition(|l| l.starts_with("ypm daemon started"))
            .unwrap_or(lines.len())
    } else {
        0
    };
    let start = session_start.max(lines.len().saturating_sub(TAIL_INIT_LINES));
    for line in &lines[start..] {
        println!("{line}");
    }
    len
}

fn tail_loop(path: &Path, mut offset: u64, stop: &AtomicBool, term: &Mutex<TermState>) {
    let mut pending = Vec::<u8>::new();
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(TAIL_POLL);
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        let len = meta.len();
        if len < offset {
            offset = 0;
            pending.clear();
        }
        if len == offset {
            continue;
        }
        let Ok(mut f) = File::open(path) else {
            continue;
        };
        if f.seek(SeekFrom::Start(offset)).is_err() {
            continue;
        }
        let mut chunk = Vec::new();
        if f.read_to_end(&mut chunk).is_err() || chunk.is_empty() {
            continue;
        }
        offset += chunk.len() as u64;
        pending.extend_from_slice(&chunk);
        while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            if let Ok(st) = term.lock() {
                st.print_line(&line);
            }
        }
    }
}

fn emit_out(term: &Mutex<TermState>, msg: impl AsRef<str>) {
    if let Ok(st) = term.lock() {
        for line in msg.as_ref().lines() {
            st.print_line(line);
        }
    }
}

fn handle_command(
    real_home: &Path,
    active_home: &mut PathBuf,
    term: &Mutex<TermState>,
    raw: &str,
    tailing_daemon: bool,
) -> bool {
    let cmd = match cli::parse_line(raw) {
        Ok(c) => c,
        Err(err) => {
            emit_out(term, format!("error: {err}"));
            return true;
        }
    };
    match cmd {
        Command::Exit => return false,
        Command::Clear => {
            let mut out = io::stdout();
            // Clear the visible screen before `\x1b[3J` so ConPTY doesn't leave pushed viewport lines in scrollback.
            let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
            let _ = out.flush();
        }
        Command::Console { .. } => emit_out(term, "Already inside ypm console."),
        Command::Dev {
            sub: Some(ref s),
            ref param,
        } if s == "sandbox" => {
            handle_console_sandbox(real_home, active_home, term, param.as_deref());
        }
        other => {
            let exit_after = matches!(other, Command::Stop { all: true, .. });
            let is_lifecycle = matches!(other, Command::Stop { .. } | Command::Pause | Command::Resume);
            let daemon_was_alive =
                is_lifecycle && tailing_daemon && daemon::status(active_home).is_some();
            let Ok(mut cfg) = config::load_or_create(active_home) else {
                emit_out(term, "error: Failed loading config.toml.");
                return true;
            };
            match commands::run(active_home, &mut cfg, other, false, cli::use_color()) {
                Ok(lines) => {
                    for line in lines {
                        // The live daemon.log tailer already prints pause, resume, and stop events.
                        if daemon_was_alive
                            && matches!(
                                line.as_str(),
                                "Daemon stopped." | "Daemon paused." | "Daemon resumed."
                            )
                        {
                            continue;
                        }
                        emit_out(term, line);
                    }
                    if exit_after {
                        return false;
                    }
                }
                Err(err) => emit_out(term, format!("error: {err}")),
            }
        }
    }
    true
}

fn handle_console_sandbox(
    real_home: &Path,
    active_home: &mut PathBuf,
    term: &Mutex<TermState>,
    param: Option<&str>,
) {
    let arg = param.map(str::trim).unwrap_or("");
    let in_sandbox = active_home.as_path() != real_home;
    if arg.eq_ignore_ascii_case("list") {
        let profiles = config::list_sandbox_profiles(real_home);
        if profiles.is_empty() {
            emit_out(term, "No sandbox profiles yet. Run `/dev sandbox create <name> [deps]`.");
            return;
        }
        emit_out(term, "Sandbox profiles:");
        for name in profiles {
            let dir = config::sandbox_profile_home(real_home, &name);
            let mark = if in_sandbox && active_home.as_path() == dir.as_path() {
                "* "
            } else {
                "  "
            };
            emit_out(term, format!("{mark}{name}"));
        }
        return;
    }

    let (first, rest) = arg
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .unwrap_or((arg, ""));

    if first.eq_ignore_ascii_case("delete") || first.eq_ignore_ascii_case("rm") {
        if rest.is_empty() {
            emit_out(term, "error: Usage: /dev sandbox delete <name|--all>");
            return;
        }
        if rest.eq_ignore_ascii_case("--all") {
            if in_sandbox {
                *active_home = real_home.to_path_buf();
                emit_out(term, format!("Switched back to real user ({})", active_home.display()));
            }
            let root = config::sandboxes_root(real_home);
            match fs::remove_dir_all(&root) {
                Ok(()) => emit_out(term, format!("Deleted all sandbox profiles ({})", root.display())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    emit_out(term, "No sandbox profiles exist.");
                }
                Err(e) => emit_out(term, format!("error: Failed deleting sandboxes: {e}")),
            }
            return;
        }
        let safe = config::sanitize_name(rest);
        let target_dir = config::sandbox_profile_home(real_home, &safe);
        if in_sandbox && active_home.as_path() == target_dir.as_path() {
            *active_home = real_home.to_path_buf();
            emit_out(term, format!("Switched back to real user ({})", active_home.display()));
        }
        match fs::remove_dir_all(&target_dir) {
            Ok(()) => emit_out(term, format!("Deleted sandbox profile '{safe}' ({})", target_dir.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                emit_out(term, format!("Sandbox profile '{safe}' does not exist."));
            }
            Err(e) => emit_out(term, format!("error: Failed deleting sandbox '{safe}': {e}")),
        }
        return;
    }

    if first.eq_ignore_ascii_case("create") {
        let (name, _) = config::parse_sandbox_name_and_deps(rest);
        if name.is_empty() {
            emit_out(term, "error: Usage: /dev sandbox create <name> [deps]");
            return;
        }
        let dir = config::sandbox_profile_home(real_home, &name);
        if let Err(err) = config::load_or_create(&dir) {
            emit_out(term, format!("error: {err}"));
            return;
        }
        *active_home = dir;
        emit_out(term, format!("Switched to dev sandbox ({})", active_home.display()));
        return;
    }

    let (profile_name, _) = config::parse_sandbox_name_and_deps(arg);
    if profile_name.is_empty() {
        if in_sandbox {
            *active_home = real_home.to_path_buf();
            emit_out(term, format!("Switched back to real user ({})", active_home.display()));
        } else {
            let dir = config::sandbox_profile_home(real_home, "default");
            let _ = config::load_or_create(&dir);
            *active_home = dir;
            emit_out(term, format!("Switched to dev sandbox ({})", active_home.display()));
        }
        return;
    }

    let dir = config::sandbox_profile_home(real_home, &profile_name);
    if !dir.join("config.toml").is_file() {
        emit_out(
            term,
            format!("error: Sandbox profile '{profile_name}' not found. Run `/dev sandbox create {profile_name} [deps]`."),
        );
        return;
    }
    if in_sandbox && active_home.as_path() == dir.as_path() {
        *active_home = real_home.to_path_buf();
        emit_out(term, format!("Switched back to real user ({})", active_home.display()));
    } else {
        *active_home = dir;
        emit_out(term, format!("Switched to dev sandbox ({})", active_home.display()));
    }
}

#[cfg(target_os = "windows")]
mod raw_term {
    use super::KeyEvent;
    use std::ffi::c_void;

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const KEY_EVENT: u16 = 0x0001;
    const VK_BACK: u16 = 0x08;
    const VK_RETURN: u16 = 0x0D;
    const VK_LEFT: u16 = 0x25;
    const VK_UP: u16 = 0x26;
    const VK_RIGHT: u16 = 0x27;
    const VK_DOWN: u16 = 0x28;
    const VK_DELETE: u16 = 0x2E;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        key_down: i32,
        repeat_count: u16,
        virtual_key_code: u16,
        virtual_scan_code: u16,
        unicode_char: u16,
        control_key_state: u32,
    }

    #[repr(C)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        key: KeyEventRecord,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn ReadConsoleInputW(
            handle: *mut c_void,
            buf: *mut InputRecord,
            len: u32,
            read: *mut u32,
        ) -> i32;
    }

    pub struct RawGuard {
        in_handle: *mut c_void,
        old_in: u32,
        out_handle: *mut c_void,
        old_out: u32,
        tty: bool,
    }

    impl RawGuard {
        pub fn is_tty(&self) -> bool {
            self.tty
        }
    }

    impl Drop for RawGuard {
        fn drop(&mut self) {
            if self.tty {
                unsafe {
                    SetConsoleMode(self.in_handle, self.old_in);
                    SetConsoleMode(self.out_handle, self.old_out);
                }
            }
        }
    }

    pub fn enter_raw_mode() -> RawGuard {
        unsafe {
            let in_h = GetStdHandle(STD_INPUT_HANDLE);
            let out_h = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut old_in = 0u32;
            let mut old_out = 0u32;
            let is_tty = GetConsoleMode(in_h, &mut old_in) != 0
                && GetConsoleMode(out_h, &mut old_out) != 0;
            if is_tty {
                let new_in = old_in & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
                let _ = SetConsoleMode(in_h, new_in);
                let _ = SetConsoleMode(out_h, old_out | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
            RawGuard {
                in_handle: in_h,
                old_in,
                out_handle: out_h,
                old_out,
                tty: is_tty,
            }
        }
    }

    pub fn read_key() -> Option<KeyEvent> {
        let in_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut rec = InputRecord {
            event_type: 0,
            _pad: 0,
            key: KeyEventRecord {
                key_down: 0,
                repeat_count: 0,
                virtual_key_code: 0,
                virtual_scan_code: 0,
                unicode_char: 0,
                control_key_state: 0,
            },
        };
        let mut read = 0u32;
        loop {
            if unsafe { ReadConsoleInputW(in_h, &mut rec, 1, &mut read) } == 0 || read == 0 {
                return None;
            }
            if rec.event_type != KEY_EVENT || rec.key.key_down == 0 {
                continue;
            }
            let vk = rec.key.virtual_key_code;
            let ch = rec.key.unicode_char;
            if ch == 3 {
                return Some(KeyEvent::Interrupt);
            }
            if ch == 4 {
                return Some(KeyEvent::Eof);
            }
            match vk {
                VK_RETURN => return Some(KeyEvent::Enter),
                VK_BACK => return Some(KeyEvent::Backspace),
                VK_DELETE => return Some(KeyEvent::Delete),
                VK_LEFT => return Some(KeyEvent::Left),
                VK_RIGHT => return Some(KeyEvent::Right),
                VK_UP => return Some(KeyEvent::Up),
                VK_DOWN => return Some(KeyEvent::Down),
                _ if ch >= 0x20 => {
                    if let Some(c) = char::from_u32(ch as u32) {
                        return Some(KeyEvent::Char(c));
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod raw_term {
    use super::KeyEvent;
    use std::io::{self, IsTerminal, Read};
    use std::process::Command;

    pub struct RawGuard {
        tty: bool,
    }

    impl RawGuard {
        pub fn is_tty(&self) -> bool {
            self.tty
        }
    }

    impl Drop for RawGuard {
        fn drop(&mut self) {
            if self.tty {
                let _ = Command::new("stty").arg("sane").status();
            }
        }
    }

    pub fn enter_raw_mode() -> RawGuard {
        let tty = io::stdin().is_terminal() && io::stdout().is_terminal();
        if tty {
            let _ = Command::new("stty").args(["-echo", "-icanon"]).status();
        }
        RawGuard { tty }
    }

    pub fn read_key() -> Option<KeyEvent> {
        let mut stdin = io::stdin();
        let mut b = [0u8; 1];
        if stdin.read(&mut b).ok()? == 0 {
            return None;
        }
        match b[0] {
            3 => Some(KeyEvent::Interrupt),
            4 => Some(KeyEvent::Eof),
            b'\r' | b'\n' => Some(KeyEvent::Enter),
            0x7f | 0x08 => Some(KeyEvent::Backspace),
            0x1b => {
                let mut seq = [0u8; 2];
                if stdin.read(&mut seq).ok()? < 2 || seq[0] != b'[' {
                    return read_key();
                }
                match seq[1] {
                    b'A' => Some(KeyEvent::Up),
                    b'B' => Some(KeyEvent::Down),
                    b'C' => Some(KeyEvent::Right),
                    b'D' => Some(KeyEvent::Left),
                    _ => read_key(),
                }
            }
            byte if byte >= 0x20 => {
                let width = if byte & 0xE0 == 0xC0 {
                    2
                } else if byte & 0xF0 == 0xE0 {
                    3
                } else if byte & 0xF8 == 0xF0 {
                    4
                } else {
                    1
                };
                let mut buf = vec![byte];
                if width > 1 {
                    let mut rest = vec![0u8; width - 1];
                    let _ = stdin.read_exact(&mut rest);
                    buf.extend_from_slice(&rest);
                }
                let s = String::from_utf8_lossy(&buf);
                s.chars().next().map(KeyEvent::Char)
            }
            _ => read_key(),
        }
    }
}

use raw_term::{enter_raw_mode, read_key};
