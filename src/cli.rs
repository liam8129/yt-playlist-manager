//! Parses CLI arguments into a `Command` enum.

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Connect {
        url: String,
    },
    Sync {
        target: Option<String>,
    },
    Daemon,
    Push {
        target: String,
        dry_run: bool,
        yes: bool,
    },
    Gui,
    Check,
    Help,
}

/// Reads args from the current process.
pub fn parse() -> Result<Command, String> {
    // collect into Vec<String> so parse_args can take a &[String] slice in tests
    let args: Vec<String> = std::env::args().collect();
    parse_args(&args)
}

/// Parses a slice of CLI strings (`args[0]` is the binary name).
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    // convert &String -> &str so match can compare against string literals
    let sub = args.get(1).map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 2 { &args[2..] } else { &[] };

    match sub {
        "help" | "-h" | "--help" => Ok(Command::Help),
        "check" | "doctor" => Ok(Command::Check),
        "daemon" => Ok(Command::Daemon),
        "gui" => Ok(Command::Gui),
        "connect" => {
            let Some(url) = rest.iter().find(|a| !a.starts_with('-')) else {
                return Err("Usage: ypm connect <playlist_url>".to_string());
            };
            Ok(Command::Connect { url: url.clone() })
        }
        "sync" => {
            let target = rest.iter().find(|a| !a.starts_with('-')).cloned();
            Ok(Command::Sync { target })
        }
        "push" => {
            let Some(target) = rest.iter().find(|a| !a.starts_with('-')) else {
                return Err("Usage: ypm push <playlist_name> [--dry-run] [--yes]".to_string());
            };
            let dry_run = rest.iter().any(|a| a == "--dry-run");
            let yes = rest.iter().any(|a| a == "--yes" || a == "-y");
            Ok(Command::Push {
                target: target.clone(),
                dry_run,
                yes,
            })
        }
        other => Err(format!("Unknown command '{other}'. Run `ypm help` for usage.")),
    }
}

pub fn print_help() {
    println!(
        "\
ypm - Lightweight Rust daemon and desktop app that syncs, downloads, and organizes your YouTube playlists

Usage:
  ypm connect <url>            Link a remote playlist and generate its .md file
  ypm sync [playlist]          Pull remote changes, update .md, download missing audio
  ypm push <playlist> [flags]  Push local .md additions/removals/order upstream
                               Flags: --dry-run, --yes (-y)
  ypm daemon                   Run headless background sync loop
  ypm gui                      Open the native desktop interface
  ypm check                    Verify yt-dlp, ffmpeg, and browser availability
  ypm help                     Show this help message"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_basic_commands() {
        assert_eq!(parse_args(&vec_args(&["ypm"])).unwrap(), Command::Help);
        assert_eq!(
            parse_args(&vec_args(&["ypm", "check"])).unwrap(),
            Command::Check
        );
        assert_eq!(parse_args(&vec_args(&["ypm", "gui"])).unwrap(), Command::Gui);
        assert_eq!(
            parse_args(&vec_args(&["ypm", "daemon"])).unwrap(),
            Command::Daemon
        );
    }

    #[test]
    fn parses_connect_sync_and_push_flags() {
        assert_eq!(
            parse_args(&vec_args(&[
                "ypm",
                "connect",
                "https://example.com/playlist?list=TEST_01"
            ]))
            .unwrap(),
            Command::Connect {
                url: "https://example.com/playlist?list=TEST_01".to_string()
            }
        );

        assert_eq!(
            parse_args(&vec_args(&["ypm", "sync"])).unwrap(),
            Command::Sync { target: None }
        );
        assert_eq!(
            parse_args(&vec_args(&["ypm", "sync", "Sample List"])).unwrap(),
            Command::Sync {
                target: Some("Sample List".to_string())
            }
        );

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
    fn rejects_missing_required_arguments() {
        assert!(parse_args(&vec_args(&["ypm", "connect"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "push"])).is_err());
        assert!(parse_args(&vec_args(&["ypm", "bogus"])).is_err());
    }
}
