//! Parses CLI arguments into a `Command` enum.

use crate::config::SourceOfTruth;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};

#[derive(Debug, PartialEq, Eq)]
pub enum InstallTarget {
    All,
    Required,
    Js,
    Firefox,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MigrateTarget {
    Downloads,
    Playlists,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Connect {
        url: String,
        source: Option<SourceOfTruth>,
    },
    Sync {
        target: Option<String>,
        wait: bool,
        force: bool,
    },
    Daemon,
    Pause,
    Resume,
    Stop {
        gui: bool,
        all: bool,
    },
    Status,
    Console {
        log_path: Option<String>,
    },
    List {
        playlist: Option<String>,
        filter: Option<String>,
    },
    Push {
        target: String,
        dry_run: bool,
        yes: bool,
    },
    Delete {
        target: String,
        delete_md: bool,
        yes: bool,
    },
    Migrate {
        target: MigrateTarget,
        path: String,
    },
    Install {
        target: InstallTarget,
        force_local: bool,
    },
    Gui,
    Check,
    Open {
        target: Option<String>,
    },
    Clear,
    Reload,
    Licenses,
    Exit,
    Dev {
        sub: Option<String>,
        param: Option<String>,
    },
    Help(Option<String>),
}

/// Returns true when stdout is an interactive terminal and `NO_COLOR` is unset.
pub fn use_color() -> bool {
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn style_hdr(s: &str, color: bool) -> String {
    if color {
        format!("\x1b[1;4m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

fn style_cmd(s: &str, color: bool) -> String {
    if color {
        format!("\x1b[1m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

fn style_desc(s: &str, _color: bool) -> String {
    // Match clap/rokit readability: plain terminal foreground instead of overly dark SGR dim (`\x1b[2m`).
    s.to_string()
}

/// Removes ANSI CSI SGR escape sequences (`\x1b[...m`) for plain-text logs and clipboard copy.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.as_str().starts_with('[') {
            chars.next();
            for code_ch in chars.by_ref() {
                if code_ch == 'm' {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Reads args from the current process.
pub fn parse() -> Result<Command, String> {
    // collect into Vec<String> so parse_args can take a &[String] slice in tests
    let args: Vec<String> = std::env::args().collect();
    parse_args(&args)
}

/// Parses one interactive console line (supporting single and double quotes).
pub fn parse_line(input: &str) -> Result<Command, String> {
    let mut tokens = vec!["ypm".to_string()];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if quote.is_some() {
        return Err("Unclosed quote in command.".to_string());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    if tokens.len() == 1 {
        return Err("Empty command.".to_string());
    }
    if tokens.get(1).is_some_and(|t| t == "ypm") {
        tokens.remove(1);
    }
    parse_args(&tokens)
}

fn parse_source(raw: &str) -> Result<SourceOfTruth, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "both" | "pull-push" => Ok(SourceOfTruth::Both),
        "remote" | "read-only" | "readonly" => Ok(SourceOfTruth::Remote),
        "local" | "push-only" | "pushonly" => Ok(SourceOfTruth::Local),
        other => Err(format!(
            "Invalid source mode '{other}'. Use one of: remote, both, local."
        )),
    }
}

/// Extracts positional args while skipping `--flag` tokens and value-taking flag pairs.
fn positional_args<'a>(rest: &'a [String]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut skip_next = false;
    for arg in rest {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--source" || arg == "--log" {
            skip_next = true;
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        out.push(arg.as_str());
    }
    out
}

fn flag_value<'a>(rest: &'a [String], name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    for (i, arg) in rest.iter().enumerate() {
        if arg == name {
            return rest.get(i + 1).map(String::as_str);
        }
        if let Some(val) = arg.strip_prefix(&prefix) {
            return Some(val);
        }
    }
    None
}

/// Parses a slice of CLI strings (`args[0]` is the binary name).
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let sub = args.get(1).map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 2 { &args[2..] } else { &[] };
    let pos = positional_args(rest);

    if sub == "help" || sub == "?" || sub == "-h" || sub == "--help" {
        return Ok(Command::Help(pos.first().map(|s| (*s).to_string())));
    }
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Command::Help(Some(sub.to_string())));
    }

    match sub {
        "check" | "doctor" => Ok(Command::Check),
        "daemon" => Ok(Command::Daemon),
        "pause" => Ok(Command::Pause),
        "resume" => Ok(Command::Resume),
        "stop" => {
            let mut gui = false;
            let mut all = false;
            for arg in rest {
                match arg.as_str() {
                    "--gui" => gui = true,
                    "--all" => all = true,
                    other => {
                        return Err(format!(
                            "Unknown flag '{other}' for `ypm stop`. Usage: ypm stop [--gui] [--all]"
                        ));
                    }
                }
            }
            Ok(Command::Stop { gui, all })
        }
        "status" => Ok(Command::Status),
        "clear" => Ok(Command::Clear),
        "reload" => Ok(Command::Reload),
        "licenses" | "license" => Ok(Command::Licenses),
        "exit" | "quit" => Ok(Command::Exit),
        "open" => {
            let target = match pos.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                None => None,
                Some("library") => Some("library".to_string()),
                Some("playlists") => Some("playlists".to_string()),
                Some(other) => {
                    return Err(format!(
                        "Unknown open target '{other}'. Use `ypm open`, `ypm open library`, or `ypm open playlists`."
                    ));
                }
            };
            Ok(Command::Open { target })
        }
        "/dev" => Ok(Command::Dev {
            sub: rest.first().map(|s| s.to_ascii_lowercase()),
            param: if rest.len() > 1 {
                Some(rest[1..].join(" "))
            } else {
                None
            },
        }),
        "console" => Ok(Command::Console {
            log_path: flag_value(rest, "--log").map(str::to_string),
        }),
        "list" | "ls" => Ok(Command::List {
            playlist: pos.first().map(|s| (*s).to_string()),
            filter: pos.get(1).map(|s| (*s).to_string()),
        }),
        "gui" => Ok(Command::Gui),
        "connect" => {
            let Some(&url) = pos.first() else {
                return Err(
                    "Usage: ypm connect <url|md> [--source remote|both|local]".to_string(),
                );
            };
            let source = match flag_value(rest, "--source") {
                Some(raw) => Some(parse_source(raw)?),
                None => None,
            };
            Ok(Command::Connect {
                url: url.to_string(),
                source,
            })
        }
        "pull" => Ok(Command::Sync {
            target: pos.first().map(|s| (*s).to_string()),
            wait: rest.iter().any(|a| a == "--wait"),
            force: rest.iter().any(|a| a == "--force" || a == "-f"),
        }),
        "push" => {
            let Some(&target) = pos.first() else {
                return Err("Usage: ypm push <playlist> [--dry-run] [--yes]".to_string());
            };
            let dry_run = rest.iter().any(|a| a == "--dry-run");
            let yes = rest.iter().any(|a| a == "--yes" || a == "-y");
            Ok(Command::Push {
                target: target.to_string(),
                dry_run,
                yes,
            })
        }
        "delete" | "rm" => {
            let Some(&target) = pos.first() else {
                return Err("Usage: ypm delete <playlist> [--delete-md] [--yes]".to_string());
            };
            let delete_md = rest.iter().any(|a| a == "--delete-md");
            let yes = rest.iter().any(|a| a == "--yes" || a == "-y");
            Ok(Command::Delete {
                target: target.to_string(),
                delete_md,
                yes,
            })
        }
        "migrate" => {
            let Some(&what) = pos.first() else {
                return Err("Usage: ypm migrate <library|playlists> <path>".to_string());
            };
            match what.to_ascii_lowercase().as_str() {
                "library" => {
                    let Some(&path) = pos.get(1) else {
                        return Err("Usage: ypm migrate library <path>".to_string());
                    };
                    Ok(Command::Migrate {
                        target: MigrateTarget::Downloads,
                        path: path.to_string(),
                    })
                }
                "playlists" | "md" => {
                    let Some(&path) = pos.get(1) else {
                        return Err("Usage: ypm migrate playlists <path>".to_string());
                    };
                    Ok(Command::Migrate {
                        target: MigrateTarget::Playlists,
                        path: path.to_string(),
                    })
                }
                other => Err(format!(
                    "Unknown migrate target '{other}'. Use: library or playlists."
                )),
            }
        }
        "install" => {
            let target = match pos.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                None | Some("all") => InstallTarget::All,
                Some("required") => InstallTarget::Required,
                Some("js") => InstallTarget::Js,
                Some("firefox") => InstallTarget::Firefox,
                Some(other) => {
                    return Err(format!(
                        "Unknown install target '{other}'. Use: all, required, js, firefox."
                    ));
                }
            };
            let force_local = rest.iter().any(|a| a == "--force-local");
            Ok(Command::Install {
                target,
                force_local,
            })
        }
        other => Err(format!(
            "Unknown command '{other}'. Run `ypm help` for usage."
        )),
    }
}

fn write_entries(out: &mut String, rows: &[(&str, &str)], width: usize, color: bool) {
    let col = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0).max(width);
    for (name, desc) in rows {
        let pad = " ".repeat(col - name.len());
        let _ = writeln!(out, "  {}{pad}  {}", style_cmd(name, color), style_desc(desc, color));
    }
}

pub fn print_help(topic: Option<&str>) {
    print!("{}", format_help(topic, use_color()));
}

/// Renders global or per-command help text (shared across CLI, `ypm console`, and GUI console).
pub fn format_help(topic: Option<&str>, color: bool) -> String {
    let mut out = String::new();
    if let Some(cmd) = topic {
        match cmd {
            "connect" => {
                let _ = writeln!(out, "Link a remote playlist URL or an existing local .md file\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm connect <url|md> [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--source <mode>", "Set source of truth (remote, both, or local)"),
                        ("-h, --help", "Print help"),
                    ],
                    16,
                    color,
                );
            }
            "pull" => {
                let _ = writeln!(out, "Pull remote changes, update .md, and download missing audio\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm pull [playlist] [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("-f, --force", "Cancel any running pull and start immediately"),
                        ("--wait", "Run in foreground and wait until pull finishes"),
                        ("-h, --help", "Print help"),
                    ],
                    13,
                    color,
                );
            }
            "push" => {
                let _ = writeln!(out, "Push local .md additions, deletions, and order changes to YouTube\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm push <playlist> [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--dry-run", "Preview planned changes without editing YouTube"),
                        ("-y, --yes", "Skip confirmation prompt"),
                        ("-h, --help", "Print help"),
                    ],
                    11,
                    color,
                );
            }
            "delete" | "rm" => {
                let _ = writeln!(out, "Delete a playlist's config entry, downloads, cache, and thumbnails\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm delete <playlist> [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--delete-md", "Also delete an external .md file (managed .md files are always deleted)"),
                        ("-y, --yes", "Skip confirmation prompt"),
                        ("-h, --help", "Print help"),
                    ],
                    12,
                    color,
                );
            }
            "migrate" => {
                let _ = writeln!(out, "Safely move global or per-playlist folders and update config.toml\n");
                let _ = writeln!(out, "{}", style_hdr("Usage:", color));
                let _ = writeln!(out, "  {}", style_cmd("ypm migrate library <path>", color));
                let _ = writeln!(out, "  {}", style_cmd("ypm migrate playlists <path>", color));
                let _ = writeln!(
                    out,
                    "\n{}",
                    style_desc("Note: To change a path without moving existing files, edit config.toml directly.", color)
                );
            }
            "console" => {
                let _ = writeln!(out, "Open the interactive console with live daemon output\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm console [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--log <path>", "Tail a custom log file instead of cache/logs/daemon.log"),
                        ("-h, --help", "Print help"),
                    ],
                    13,
                    color,
                );
                let _ = writeln!(
                    out,
                    "\n{}",
                    style_desc("Console extras: clear, exit, reload (GUI only). All CLI commands work without the `ypm` prefix.", color)
                );
            }
            "install" => {
                let _ = writeln!(out, "Install missing dependencies into ~/.ypm/tools (or Firefox via OS installer)\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm install [all|required|js|firefox] [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--force-local", "Download into ~/.ypm/tools even if already on PATH"),
                        ("-h, --help", "Print help"),
                    ],
                    14,
                    color,
                );
            }
            "open" => {
                let _ = writeln!(out, "Open the data folder (or library/playlists) in the file explorer\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm open [library|playlists]", color));
            }
            "daemon" => {
                let _ = writeln!(out, "Start the background sync daemon (survives closing the terminal)\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm daemon", color));
            }
            "pause" => {
                let _ = writeln!(out, "Pause background syncing\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm pause", color));
            }
            "resume" => {
                let _ = writeln!(out, "Resume background syncing\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm resume", color));
            }
            "stop" => {
                let _ = writeln!(out, "Stop the daemon (or GUI/tray)\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm stop [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
                write_entries(
                    &mut out,
                    &[
                        ("--gui", "Stop only the GUI/tray (leave daemon running)"),
                        ("--all", "Stop both the daemon and the GUI/tray"),
                        ("-h, --help", "Print help"),
                    ],
                    12,
                    color,
                );
            }
            "status" => {
                let _ = writeln!(out, "Show daemon and GUI status\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm status", color));
            }
            "list" | "ls" => {
                let _ = writeln!(out, "List configured playlists, or list tracks for one playlist\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm list [playlist] [section|status]", color));
                let _ = writeln!(
                    out,
                    "\n{}",
                    style_desc("Status filters: all, downloaded, pending, unavailable, archived", color)
                );
            }
            "check" | "doctor" => {
                let _ = writeln!(out, "Verify yt-dlp, ffmpeg, Firefox, and JS runtime\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm check", color));
            }
            "clear" => {
                let _ = writeln!(out, "Clear the console buffer or terminal screen\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("clear", color));
            }
            "licenses" | "license" => {
                let _ = writeln!(out, "Print embedded license and third-party notices\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm licenses", color));
            }
            "reload" => {
                let _ = writeln!(out, "Reload config.toml and playlists in the GUI\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("reload", color));
            }
            "exit" | "quit" => {
                let _ = writeln!(out, "Close the interactive console or GUI console dock\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("exit", color));
            }
            "gui" => {
                let _ = writeln!(out, "Open the native desktop interface\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("ypm gui", color));
            }
            "/dev" | "dev" => {
                let _ = writeln!(out, "Utilities to make testing easier\n");
                let _ = writeln!(out, "{} {}", style_hdr("Usage:", color), style_cmd("/dev <SUBCOMMAND> [OPTIONS]", color));
                let _ = writeln!(out, "\n{}", style_hdr("Commands:", color));
                write_entries(
                    &mut out,
                    &[
                        ("refresh-images [playlist]", "Refresh covers, avatars, and track thumbnails"),
                        ("reset-downloads <playlist> [section|id]", "Clear unshared downloads & reset status to Pending"),
                        ("dump-ytdlp <playlist|url>", "Save raw yt-dlp playlist JSON to cache/logs"),
                        ("dump-innertube <playlist|url>", "Save raw InnerTube playlist JSON to cache/logs"),
                        ("sandbox", "Toggle default sandbox / exit current"),
                        ("sandbox list", "List sandbox profiles"),
                        ("sandbox create <name> [deps]", "Create & enter profile (deps = use system tools)"),
                        ("sandbox <name> [deps]", "Switch to existing profile (deps = use system tools)"),
                        ("sandbox delete <name|--all>", "Delete a profile or all profiles"),
                        ("innertube", "Toggle fake Push failure"),
                    ],
                    34,
                    color,
                );
            }
            other => {
                let _ = writeln!(out, "Unknown command '{other}'. Run `ypm help` for commands.");
            }
        }
        return out;
    }

    let _ = writeln!(out, "{}\n", env!("CARGO_PKG_DESCRIPTION"));
    let _ = writeln!(
        out,
        "{} {} [COMMAND] [OPTIONS]",
        style_hdr("Usage:", color),
        style_cmd("ypm", color)
    );
    let _ = writeln!(out, "\n{}", style_hdr("Commands:", color));
    write_entries(
        &mut out,
        &[
            ("connect", "Link a remote playlist or local .md file"),
            ("pull", "Pull remote changes and download missing audio"),
            ("push", "Push local .md edits upstream"),
            ("delete", "Delete a playlist and its local data"),
            ("migrate", "Move global or playlist folders safely"),
            ("list", "List configured playlists and modes"),
            ("open", "Open data, library, or playlists folder"),
            ("daemon", "Start the background sync daemon"),
            ("pause", "Pause background syncing"),
            ("resume", "Resume background syncing"),
            ("stop", "Stop the daemon"),
            ("status", "Show daemon and GUI status"),
            ("console", "Open interactive console with live output"),
            ("install", "Install missing dependencies"),
            ("check", "Verify yt-dlp, ffmpeg, Firefox, and JS runtime"),
            ("licenses", "Print license and third-party notices"),
            ("gui", "Open the native desktop interface"),
            ("help", "Show this help (or `ypm help <command>`)"),
        ],
        12,
        color,
    );
    let _ = writeln!(out, "\n{}", style_hdr("Options:", color));
    write_entries(&mut out, &[("-h, --help", "Print help")], 12, color);
    out
}

/// Returns bundled license and third-party notice texts compiled directly into the binary.
pub fn format_licenses() -> String {
    let sections = [
        ("LICENSE", include_str!("../LICENSE")),
        ("THIRD-PARTY-NOTICES.md", include_str!("../THIRD-PARTY-NOTICES.md")),
        ("assets/icons/LICENSE-TABLER", include_str!("../assets/icons/LICENSE-TABLER")),
        ("assets/icons/LICENSE-LUCIDE", include_str!("../assets/icons/LICENSE-LUCIDE")),
        ("assets/icons/LICENSE-BOOTSTRAP", include_str!("../assets/icons/LICENSE-BOOTSTRAP")),
    ];
    let mut out = String::new();
    for (i, (title, body)) in sections.iter().enumerate() {
        if i > 0 {
            out.push_str("\n---\n\n");
        }
        let _ = writeln!(out, "=== {title} ===\n");
        out.push_str(body.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_basic_commands_and_help() {
        assert_eq!(parse_args(&vec_args(&["ypm"])).unwrap(), Command::Help(None));
        assert_eq!(
            parse_args(&vec_args(&["ypm", "help", "push"])).unwrap(),
            Command::Help(Some("push".to_string()))
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "push", "--help"])).unwrap(),
            Command::Help(Some("push".to_string()))
        );
        assert_eq!(parse_args(&vec_args(&["ypm", "check"])).unwrap(), Command::Check);
        assert_eq!(parse_args(&vec_args(&["ypm", "licenses"])).unwrap(), Command::Licenses);
        assert!(format_licenses().contains("Paweł Kuna"));
        assert!(format_licenses().contains("Lucide Icons"));
        assert!(format_licenses().contains("The Bootstrap Authors"));
        assert_eq!(parse_args(&vec_args(&["ypm", "gui"])).unwrap(), Command::Gui);
        assert_eq!(parse_args(&vec_args(&["ypm", "daemon"])).unwrap(), Command::Daemon);
        assert_eq!(parse_args(&vec_args(&["ypm", "pause"])).unwrap(), Command::Pause);
        assert_eq!(parse_args(&vec_args(&["ypm", "resume"])).unwrap(), Command::Resume);
        assert_eq!(
            parse_args(&vec_args(&["ypm", "stop"])).unwrap(),
            Command::Stop {
                gui: false,
                all: false,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "stop", "--gui"])).unwrap(),
            Command::Stop {
                gui: true,
                all: false,
            }
        );
        assert!(parse_args(&vec_args(&["ypm", "stop", "-all"])).is_err());
        assert_eq!(
            parse_args(&vec_args(&["ypm", "stop", "--all"])).unwrap(),
            Command::Stop {
                gui: false,
                all: true,
            }
        );
        assert_eq!(parse_args(&vec_args(&["ypm", "status"])).unwrap(), Command::Status);
        assert_eq!(
            parse_args(&vec_args(&["ypm", "console", "--log", "test.log"])).unwrap(),
            Command::Console {
                log_path: Some("test.log".to_string())
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "list"])).unwrap(),
            Command::List {
                playlist: None,
                filter: None,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "list", "Sample List", "pending"])).unwrap(),
            Command::List {
                playlist: Some("Sample List".to_string()),
                filter: Some("pending".to_string()),
            }
        );
    }

    #[test]
    fn parses_connect_sync_and_push_flags() {
        assert_eq!(
            parse_args(&vec_args(&[
                "ypm",
                "connect",
                "--source",
                "local",
                "https://example.com/playlist?list=TEST_01"
            ]))
            .unwrap(),
            Command::Connect {
                url: "https://example.com/playlist?list=TEST_01".to_string(),
                source: Some(SourceOfTruth::Local),
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "connect", "sample.md", "--source=both"])).unwrap(),
            Command::Connect {
                url: "sample.md".to_string(),
                source: Some(SourceOfTruth::Both),
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "pull"])).unwrap(),
            Command::Sync {
                target: None,
                wait: false,
                force: false,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "pull", "Sample List", "--wait"])).unwrap(),
            Command::Sync {
                target: Some("Sample List".to_string()),
                wait: true,
                force: false,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "pull", "Sample List", "--force"])).unwrap(),
            Command::Sync {
                target: Some("Sample List".to_string()),
                wait: false,
                force: true,
            }
        );
        assert!(parse_args(&vec_args(&["ypm", "sync"])).is_err());
        assert_eq!(
            parse_args(&vec_args(&["ypm", "push", "Sample List", "--dry-run", "-y"])).unwrap(),
            Command::Push {
                target: "Sample List".to_string(),
                dry_run: true,
                yes: true,
            }
        );
    }

    #[test]
    fn parses_migrate_delete_and_install() {
        assert_eq!(
            parse_args(&vec_args(&["ypm", "delete", "Sample List", "--delete-md", "-y"])).unwrap(),
            Command::Delete {
                target: "Sample List".to_string(),
                delete_md: true,
                yes: true,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "migrate", "library", "D:/Music"])).unwrap(),
            Command::Migrate {
                target: MigrateTarget::Downloads,
                path: "D:/Music".to_string(),
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "migrate", "playlists", "D:/MD"])).unwrap(),
            Command::Migrate {
                target: MigrateTarget::Playlists,
                path: "D:/MD".to_string(),
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "install", "js", "--force-local"])).unwrap(),
            Command::Install {
                target: InstallTarget::Js,
                force_local: true,
            }
        );
    }

    #[test]
    fn parses_console_lines_and_dev_commands() {
        assert_eq!(parse_line("open library").unwrap(), Command::Open { target: Some("library".to_string()) });
        assert_eq!(parse_line("clear").unwrap(), Command::Clear);
        assert_eq!(parse_line("reload").unwrap(), Command::Reload);
        assert_eq!(parse_line("quit").unwrap(), Command::Exit);
        assert_eq!(parse_line("ypm").unwrap(), Command::Help(None));
        assert_eq!(
            parse_line("ypm list").unwrap(),
            Command::List {
                playlist: None,
                filter: None,
            }
        );
        assert_eq!(
            parse_line("/dev refresh-images \"Sample Mix\"").unwrap(),
            Command::Dev {
                sub: Some("refresh-images".to_string()),
                param: Some("Sample Mix".to_string()),
            }
        );
        assert!(parse_line("pull \"unclosed").is_err());
    }

    #[test]
    fn rejects_missing_and_dropped_commands() {
        assert!(parse_args(&vec_args(&["ypm", "connect"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "push"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "delete"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "migrate", "library"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "migrate", "other", "D:/Music"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "update"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "retry", "Sample List", "test_vid_001"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "mode", "Sample List", "both"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "info", "test_vid_001"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "refresh-images"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "move", "downloads", "D:/Music"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "install", "bogus"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "bogus"])).is_err());
    }
}
