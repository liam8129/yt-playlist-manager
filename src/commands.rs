//! Shared command execution used by the CLI, `ypm console`, and the GUI console.

use crate::cache;
use crate::cli::{self, Command, InstallTarget, MigrateTarget};
use crate::config::{self, Config};
use crate::daemon;
use crate::markdown;
use crate::push;
use crate::sync;
use crate::tools;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Runs a parsed command and returns output lines (`interactive_stdin` enables y/N prompts).
pub fn run(
    home: &Path,
    cfg: &mut Config,
    command: Command,
    interactive_stdin: bool,
    color: bool,
) -> Result<Vec<String>, String> {
    match command {
        Command::Help(topic) => {
            let text = cli::format_help(topic.as_deref(), color);
            Ok(text.lines().map(str::to_string).collect())
        }
        Command::Check => Ok(tools::format_report(home, cfg)),
        Command::Licenses => Ok(cli::format_licenses().lines().map(str::to_string).collect()),
        Command::Open { target } => {
            let dir = match target.as_deref() {
                Some("library") => config::resolve_path(home, &cfg.library_dir),
                Some("playlists") => config::resolve_path(home, &cfg.playlists_dir),
                _ => home.to_path_buf(),
            };
            tools::reveal_in_explorer(&dir);
            Ok(vec![format!("Opened {}", dir.display())])
        }
        Command::Clear => Ok(Vec::new()),
        Command::Exit => Ok(Vec::new()),
        Command::Reload => Ok(vec![
            "Reload applies inside the GUI (CLI reads config.toml fresh on each command)."
                .to_string(),
        ]),
        Command::Gui => {
            let exe = tools::find_app_binary("ypm-gui").ok_or_else(|| {
                "Could not locate `ypm-gui` next to `ypm` or on PATH.".to_string()
            })?;
            let mut proc = std::process::Command::new(&exe);
            proc.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
                proc.creation_flags(0x0000_0008 | 0x0000_0200);
            }
            proc.spawn()
                .map_err(|e| format!("Failed launching {}: {e}", exe.display()))?;
            Ok(vec!["Launched ypm-gui.".to_string()])
        }
        Command::Console { .. } => Err("Launch the console directly with `ypm console`.".to_string()),
        Command::Daemon => {
            if std::env::var_os("YPM_DAEMON_DETACHED").is_some() {
                daemon::run(home, false)?;
                Ok(Vec::new())
            } else {
                Ok(vec![daemon::spawn_detached(home)?])
            }
        }
        Command::Pause => {
            match daemon::status(home) {
                None => return Err("Daemon is not running. Run `ypm daemon` first.".to_string()),
                Some(st) if st.paused => return Ok(vec!["Daemon is already paused.".to_string()]),
                Some(_) => {}
            }
            daemon::pause(home)?;
            Ok(vec!["Daemon paused.".to_string()])
        }
        Command::Resume => {
            match daemon::status(home) {
                None => return Err("Daemon is not running. Run `ypm daemon` first.".to_string()),
                Some(st) if !st.paused => {
                    return Ok(vec!["Daemon is already running.".to_string()]);
                }
                Some(_) => {}
            }
            daemon::set_paused(home, false)?;
            Ok(vec!["Daemon resumed.".to_string()])
        }
        Command::Stop { gui, all } => {
            let stop_daemon = all || !gui;
            let stop_gui = all || gui;
            let mut out = Vec::new();
            if stop_daemon {
                if daemon::stop(home)? {
                    out.push("Daemon stopped.".to_string());
                } else {
                    out.push("Daemon is not running.".to_string());
                }
                if all {
                    out.extend(daemon::stop_sandbox_daemons(home));
                }
            }
            if stop_gui {
                if daemon::stop_gui(home)? {
                    out.push("GUI stopped.".to_string());
                } else {
                    out.push("GUI is not running.".to_string());
                }
            }
            Ok(out)
        }
        Command::Status => {
            let daemon_line = match daemon::status(home) {
                Some(st) if st.paused => format!("Daemon is paused (pid {}).", st.pid),
                Some(st) => format!("Daemon is running (pid {}).", st.pid),
                None => "Daemon is not running.".to_string(),
            };
            let gui_line = match daemon::gui_status(home) {
                Some(pid) => format!("GUI is running (pid {pid})."),
                None => "GUI is not running.".to_string(),
            };
            let mut lines = vec![daemon_line, gui_line];
            lines.extend(daemon::sandbox_statuses(home));
            Ok(lines)
        }
        Command::List { playlist, filter } => match playlist {
            Some(name) => format_playlist_tracks(home, cfg, &name, filter.as_deref(), color),
            None => Ok(format_playlist_list(home, cfg, color)),
        },
        Command::Install {
            target,
            force_local,
        } => {
            let (tx, rx) = mpsc::channel::<String>();
            let collector = std::thread::spawn(move || rx.into_iter().collect::<Vec<String>>());
            let res = match target {
                InstallTarget::All => {
                    let req_msg = tools::install_required_tools(home, cfg, Some(&tx), force_local)?;
                    let fx_msg = match tools::find_firefox() {
                        Some(p) => format!("Firefox already installed ({})", p.display()),
                        None => "Firefox not found (optional; run `ypm install firefox` to install)."
                            .to_string(),
                    };
                    Ok(format!("{req_msg}\n{fx_msg}"))
                }
                InstallTarget::Required => {
                    tools::install_required_tools(home, cfg, Some(&tx), force_local)
                }
                InstallTarget::Js => tools::install_js_runtime(home, Some(&tx), force_local),
                InstallTarget::Firefox => tools::install_firefox(),
            };
            drop(tx);
            let mut lines = collector.join().unwrap_or_default();
            let final_msg = res?;
            lines.extend(final_msg.lines().map(str::to_string));
            Ok(lines)
        }
        Command::Connect { url, source } => {
            let (pl, msg) = sync::connect(home, cfg, &url, source, None, None)?;
            let mut out = Vec::new();
            let is_local_only_md = sync::looks_like_local_md_input(
                url.trim().trim_matches(|c| c == '"' || c == '\'').trim(),
            ) && source == Some(config::SourceOfTruth::Local);
            if !interactive_stdin || is_local_only_md {
                out.push(msg);
            }
            if daemon::status(home).is_some_and(|st| !st.paused) {
                let _ = daemon::trigger_sync_target(home, Some(&pl.name));
                out.push(format!("Syncing '{}'.", pl.name));
            } else {
                let arg = if pl.name.contains(' ') {
                    format!("\"{}\"", pl.name)
                } else {
                    pl.name.clone()
                };
                out.push(format!(
                    "Connected '{}'. Run `ypm daemon` and `ypm pull {arg} --wait` to download tracks.",
                    pl.name
                ));
            }
            Ok(out)
        }
        Command::Sync {
            target,
            wait,
            force,
        } => {
            let _ = sync::discover_folder_playlists(home, cfg);
            if force && wait {
                return Err("Cannot combine --force with --wait.".to_string());
            }
            if cfg.playlists.is_empty() {
                return Err("No playlists configured yet. Run `ypm connect <url>` first.".to_string());
            }
            if let Some(name) = target.as_deref() {
                config::resolve_playlist(cfg, name)?;
            }
            match daemon::status(home) {
                None => {
                    return Err("Daemon is not running. Run `ypm daemon` first to pull.".to_string());
                }
                Some(st) if st.paused => {
                    return Err("Daemon is paused. Run `ypm resume` first to pull.".to_string());
                }
                Some(_) => {}
            }
            if !force
                && let Some(pid) = sync::active_sync_pid(home)
            {
                return Err(format!(
                    "Another pull is already running (pid {pid}). Wait for it to finish or pass --force."
                ));
            }
            if wait {
                let lines = sync::sync_all(home, cfg, target.as_deref())?;
                return Ok(if interactive_stdin { Vec::new() } else { lines });
            }
            let ok = if force {
                daemon::force_sync_target(home, target.as_deref())
            } else {
                daemon::trigger_sync_target(home, target.as_deref())
            };
            if !ok {
                return Err("Could not reach daemon.".to_string());
            }
            let msg = if force {
                "Force pulling. Run `ypm console` to follow progress."
            } else {
                "Pull started. Run `ypm console` to follow progress."
            };
            Ok(vec![msg.to_string()])
        }
        Command::Push {
            target,
            dry_run,
            yes,
        } => {
            let with_hint = |err: String| match push::innertube_warning(&err) {
                Some(hint) => format!("{err}\nHint: {hint}"),
                None => err,
            };
            let _ = sync::discover_folder_playlists(home, cfg);
            if interactive_stdin {
                push::run(home, cfg, &target, dry_run, yes).map_err(with_hint)?;
                return Ok(Vec::new());
            }
            if dry_run {
                let plan = push::preview(home, cfg, &target).map_err(with_hint)?;
                return Ok(vec![
                    format!(
                        "Fetched {} remote item(s) (local .md has {} active track(s)).",
                        plan.remote_count, plan.local_count
                    ),
                    format!(
                        "Planned: -{} delete, +{} add, {} reorder move(s).",
                        plan.to_delete.len(),
                        plan.to_add.len(),
                        plan.reorder_moves
                    ),
                    "Dry run complete. No remote changes made.".to_string(),
                ]);
            }
            if !yes {
                return Err(
                    "Pass --dry-run or --yes when running `push` inside console.".to_string(),
                );
            }
            let summary = push::execute_with_logs(home, cfg, &target, None).map_err(with_hint)?;
            Ok(vec![format!(
                "Push complete: deleted {}, added {}, reordered {}.",
                summary.deleted, summary.added, summary.moves
            )])
        }
        Command::Delete {
            target,
            delete_md: delete_ext_flag,
            yes,
        } => {
            let idx = find_playlist_idx(cfg, &target)?;
            let info = sync::delete_playlist_info(home, cfg, idx)?;
            let delete_md = !info.external_md || delete_ext_flag;
            if !yes {
                let mut preview = format!(
                    "Deleting '{}' will remove the following:\n",
                    info.name
                );
                for line in info.summary_lines(delete_ext_flag) {
                    preview.push_str(&format!("  • {line}\n"));
                }
                if info.external_md && info.md_exists && !delete_ext_flag {
                    preview.push_str(&format!(
                        "Note: external .md file will be kept ({}). Pass --delete-md to also delete it.\n",
                        info.md_path.display()
                    ));
                }
                let hint = if info.external_md && info.md_exists && !delete_ext_flag {
                    "Run `delete <playlist> --yes` (or add `--delete-md`) to confirm."
                } else {
                    "Run `delete <playlist> --yes` to confirm."
                };
                return Err(format!("{preview}{hint}"));
            }
            Ok(vec![sync::delete_playlist_data(home, cfg, idx, delete_md)?])
        }
        Command::Migrate { target, path } => match target {
            MigrateTarget::Downloads => Ok(vec![sync::migrate_global_dir(
                home,
                cfg,
                sync::MigrateKind::Downloads,
                PathBuf::from(path),
                true,
            )?]),
            MigrateTarget::Playlists => Ok(vec![sync::migrate_global_dir(
                home,
                cfg,
                sync::MigrateKind::Playlists,
                PathBuf::from(path),
                true,
            )?]),
        },
        Command::Dev { sub, param } => match sub.as_deref() {
            Some("refresh-images") => {
                let _ = sync::discover_folder_playlists(home, cfg);
                let targets: Vec<config::PlaylistConfig> = match param.as_deref() {
                    Some(name) if !name.trim().is_empty() => {
                        let pl = config::resolve_playlist(cfg, name)?;
                        vec![pl.clone()]
                    }
                    _ => cfg.playlists.clone(),
                };
                if targets.is_empty() {
                    return Ok(vec!["No playlists configured.".to_string()]);
                }
                let thumbs_dir = home.join("cache").join("thumbs");
                let mut out = Vec::new();
                for pl in &targets {
                    let md_path = config::resolve_playlist_md_path(home, cfg, pl);
                    let mut removed_thumbs = 0usize;
                    if let Ok(raw) = std::fs::read_to_string(&md_path) {
                        let doc = markdown::parse(&raw, &pl.name, &pl.url);
                        for t in doc.all_tracks() {
                            let path = thumbs_dir.join(format!("{}.jpg", config::sanitize_name(&t.id)));
                            if std::fs::remove_file(&path).is_ok() {
                                removed_thumbs += 1;
                            }
                        }
                    }
                    match sync::refresh_playlist_images(home, cfg, pl) {
                        Ok(()) => out.push(format!(
                            "Refreshed images for '{}' (cleared {removed_thumbs} cached thumbnail(s)).",
                            pl.name
                        )),
                        Err(err) => out.push(format!("error ({}): {err}", pl.name)),
                    }
                }
                Ok(out)
            }
            Some("reset-downloads") => {
                let raw_arg = param
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Usage: /dev reset-downloads <playlist> [section|video_id]".to_string())?;
                let _ = sync::discover_folder_playlists(home, cfg);
                let (pl_name, scope) = split_playlist_and_scope(cfg, raw_arg)?;
                let msg = sync::reset_playlist_downloads(home, cfg, &pl_name, scope.as_deref())?;
                Ok(vec![msg])
            }
            Some("dump-ytdlp") => {
                let target = param
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Usage: /dev dump-ytdlp <playlist|url>".to_string())?;
                let (label, url) = resolve_dump_target(cfg, target)?;
                let path = sync::dump_ytdlp_playlist_json(home, cfg, &label, &url)?;
                Ok(vec![format!("Wrote yt-dlp JSON dump to {}", path.display())])
            }
            Some("dump-innertube") => {
                let target = param
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Usage: /dev dump-innertube <playlist|url>".to_string())?;
                let (label, url) = resolve_dump_target(cfg, target)?;
                let path = push::dump_innertube_playlist_json(home, cfg, &label, &url)?;
                Ok(vec![format!(
                    "Wrote InnerTube JSON dump to {}",
                    path.display()
                )])
            }
            Some("sandbox") => run_cli_sandbox(home, param.as_deref()),
            Some("innertube") => {
                let enabled = push::toggle_simulated_failure(home)?;
                let msg = if enabled {
                    "Simulated InnerTube failure ENABLED (/dev innertube to restore)"
                } else {
                    "Simulated InnerTube failure DISABLED"
                };
                Ok(vec![msg.to_string()])
            }
            _ => Ok(crate::cli::format_help(Some("/dev"), color)
                .lines()
                .map(str::to_string)
                .collect()),
        },
    }
}

fn run_cli_sandbox(real_home: &Path, param: Option<&str>) -> Result<Vec<String>, String> {
    let arg = param.map(str::trim).unwrap_or("");
    if arg.eq_ignore_ascii_case("list") {
        let profiles = config::list_sandbox_profiles(real_home);
        if profiles.is_empty() {
            return Ok(vec![
                "No sandbox profiles yet. Run `/dev sandbox create <name> [deps]`.".to_string(),
            ]);
        }
        let mut lines = vec!["Sandbox profiles:".to_string()];
        for name in profiles {
            lines.push(format!("  {name}"));
        }
        return Ok(lines);
    }

    let (first, rest) = arg
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .unwrap_or((arg, ""));

    if first.eq_ignore_ascii_case("delete") || first.eq_ignore_ascii_case("rm") {
        if rest.is_empty() {
            return Err("Usage: /dev sandbox delete <name|--all>".to_string());
        }
        if rest.eq_ignore_ascii_case("--all") {
            let root = config::sandboxes_root(real_home);
            return match std::fs::remove_dir_all(&root) {
                Ok(()) => Ok(vec![format!(
                    "Deleted all sandbox profiles ({}).",
                    root.display()
                )]),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Ok(vec!["No sandbox profiles exist.".to_string()])
                }
                Err(e) => Err(format!("Failed deleting sandboxes: {e}")),
            };
        }
        let safe = config::sanitize_name(rest);
        let target_dir = config::sandbox_profile_home(real_home, &safe);
        return match std::fs::remove_dir_all(&target_dir) {
            Ok(()) => Ok(vec![format!(
                "Deleted sandbox profile '{safe}' ({}).",
                target_dir.display()
            )]),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(vec![format!("Sandbox profile '{safe}' does not exist.")])
            }
            Err(e) => Err(format!("Failed deleting sandbox '{safe}': {e}")),
        };
    }

    if first.eq_ignore_ascii_case("create") {
        let (name, _) = config::parse_sandbox_name_and_deps(rest);
        if name.is_empty() {
            return Err("Usage: /dev sandbox create <name> [deps]".to_string());
        }
        let dir = config::sandbox_profile_home(real_home, &name);
        config::load_or_create(&dir)?;
        return Ok(vec![
            format!("Created sandbox profile '{name}' ({}).", dir.display()),
            format!("Use it inside `ypm console` (`/dev sandbox {name}`) or set YPM_HOME=\"{}\".", dir.display()),
        ]);
    }

    let (profile_name, _) = config::parse_sandbox_name_and_deps(arg);
    let target = if profile_name.is_empty() {
        "default"
    } else {
        profile_name.as_str()
    };
    let dir = config::sandbox_profile_home(real_home, target);
    if !dir.join("config.toml").is_file() {
        return Err(format!(
            "Sandbox profile '{target}' not found. Run `/dev sandbox create {target} [deps]`."
        ));
    }
    Ok(vec![format!(
        "Switch interactively inside `ypm console` (`/dev sandbox {target}`) or set YPM_HOME=\"{}\".",
        dir.display()
    )])
}

fn split_playlist_and_scope(
    cfg: &config::Config,
    raw: &str,
) -> Result<(String, Option<String>), String> {
    if let Ok(pl) = config::resolve_playlist(cfg, raw) {
        return Ok((pl.name.clone(), None));
    }
    let lower = raw.to_ascii_lowercase();
    let mut best: Option<&config::PlaylistConfig> = None;
    for pl in &cfg.playlists {
        let name_lower = pl.name.to_ascii_lowercase();
        if let Some(after) = lower.strip_prefix(&name_lower)
            && after.starts_with(char::is_whitespace)
            && best.is_none_or(|b| pl.name.len() > b.name.len())
        {
            best = Some(pl);
        }
    }
    if let Some(pl) = best {
        let byte_idx = raw
            .char_indices()
            .nth(pl.name.chars().count())
            .map(|(i, _)| i)
            .unwrap_or(raw.len());
        let rest = raw[byte_idx..].trim();
        let scope = (!rest.is_empty()).then(|| rest.to_string());
        return Ok((pl.name.clone(), scope));
    }
    // Fall back to first whitespace-separated token so prefix resolution errors stay clear.
    let (head, tail) = raw
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a.trim(), b.trim()))
        .unwrap_or((raw, ""));
    let pl = config::resolve_playlist(cfg, head)?;
    let scope = (!tail.is_empty()).then(|| tail.to_string());
    Ok((pl.name.clone(), scope))
}

fn resolve_dump_target(cfg: &config::Config, target: &str) -> Result<(String, String), String> {
    if target.contains("list=") || target.starts_with("http://") || target.starts_with("https://") {
        let url = sync::normalize_playlist_url(target);
        let label = markdown::extract_playlist_id(&url).unwrap_or_else(|| "playlist".to_string());
        return Ok((label, url));
    }
    let pl = config::resolve_playlist(cfg, target)?;
    Ok((pl.name.clone(), pl.url.clone()))
}

fn track_status_for_cli(
    t: &markdown::Track,
    manifest: &cache::Manifest,
    downloads_root: &Path,
    archived_ids: &std::collections::HashSet<&str>,
    unavail_ids: &std::collections::HashSet<&str>,
) -> sync::TrackStatus {
    let is_dl = manifest
        .tracks
        .get(&t.id)
        .is_some_and(|rel| downloads_root.join(rel).is_file());
    let is_archived = archived_ids.contains(t.id.as_str());
    let is_unavail = unavail_ids.contains(t.id.as_str())
        || sync::is_unavailable_title(&t.title)
        || manifest
            .failed
            .get(&t.id)
            .is_some_and(|err| sync::is_unavailable_error(err));
    sync::classify_track_status(is_dl, is_archived, is_unavail)
}

fn format_playlist_tracks(
    home: &Path,
    cfg: &mut Config,
    playlist_name: &str,
    filter: Option<&str>,
    color: bool,
) -> Result<Vec<String>, String> {
    let _ = sync::discover_folder_playlists(home, cfg);
    let pl = config::resolve_playlist(cfg, playlist_name)?;
    let md = config::resolve_playlist_md_path(home, cfg, pl);
    let raw = std::fs::read_to_string(&md).map_err(|_| {
        format!(
            "Playlist file not found for '{}' at {}.",
            pl.name,
            md.display()
        )
    })?;
    let doc = markdown::parse(&raw, &pl.name, &pl.url);
    let tc = cache::load_track_cache(home, &pl.name);
    let manifest = cache::load_manifest(home);
    let downloads_root = config::resolve_media_downloads_dir(home, cfg);
    let archived_ids: std::collections::HashSet<&str> = tc
        .tracks
        .iter()
        .filter(|t| t.archived)
        .map(|t| t.id.as_str())
        .collect();
    let unavail_ids: std::collections::HashSet<&str> = tc
        .tracks
        .iter()
        .filter(|t| t.unavailable)
        .map(|t| t.id.as_str())
        .collect();

    let all = doc.all_tracks();
    let raw_filter = filter.map(str::trim).filter(|s| !s.is_empty());
    let (label, rows): (String, Vec<(&markdown::Track, sync::TrackStatus)>) = match raw_filter {
        None => (
            "All".to_string(),
            all.into_iter()
                .map(|t| (t, track_status_for_cli(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
                .collect(),
        ),
        Some(f) if f.eq_ignore_ascii_case("all") => (
            "All".to_string(),
            all.into_iter()
                .map(|t| (t, track_status_for_cli(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
                .collect(),
        ),
        Some(f)
            if matches!(
                f.to_ascii_lowercase().as_str(),
                "downloaded" | "pending" | "unavailable" | "archived"
            ) =>
        {
            let (pretty, want) = match f.to_ascii_lowercase().as_str() {
                "downloaded" => ("Downloaded", sync::TrackStatus::Downloaded),
                "pending" => ("Pending", sync::TrackStatus::Pending),
                "unavailable" => ("Unavailable", sync::TrackStatus::Unavailable),
                _ => ("Archived", sync::TrackStatus::Archived),
            };
            let matched = all
                .into_iter()
                .filter_map(|t| {
                    let st = track_status_for_cli(t, &manifest, &downloads_root, &archived_ids, &unavail_ids);
                    (st == want).then_some((t, st))
                })
                .collect();
            (pretty.to_string(), matched)
        }
        Some(f) => {
            let Some(sec) = markdown::resolve_section(&doc.sections, f)? else {
                let mut avail = vec!["all", "downloaded", "pending", "unavailable", "archived"]
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                for s in &doc.sections {
                    avail.push(s.title.clone());
                }
                return Err(format!(
                    "No section or status '{f}' in '{}'. Available: {}",
                    pl.name,
                    avail.join(", ")
                ));
            };
            let matched = sec
                .tracks
                .iter()
                .map(|t| (t, track_status_for_cli(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
                .collect();
            (sec.title.clone(), matched)
        }
    };

    let paint = |text: &str, code: &str| {
        if color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    };
    let count = rows.len();
    let track_word = if count == 1 { "track" } else { "tracks" };
    let legend = format!(
        "  {} downloaded · {} unavailable · {} pending · {} archived",
        paint("[D]", "32"),
        paint("[U]", "31"),
        paint("[P]", "33"),
        paint("[A]", "90"),
    );
    let mut lines = vec![
        String::new(),
        format!("{}  [{label}] · {count} {track_word}", paint(&pl.name, "1")),
        legend,
    ];
    if rows.is_empty() {
        lines.push("  (no matching tracks)".to_string());
    } else {
        let num_w = count.to_string().len();
        for (i, (t, st)) in rows.iter().enumerate() {
            let cached = tc.find(&t.id);
            let shown_title = sync::display_track_title(
                &t.title,
                &t.id,
                cached.map(|c| c.title.as_str()),
            );
            let shown_uploader = sync::display_track_uploader(
                &t.uploader,
                cached.map(|c| c.uploader.as_str()),
            );
            let title = if shown_uploader.is_empty() {
                shown_title.to_string()
            } else {
                format!("{shown_title} {}", paint(&format!("- {shown_uploader}"), "90"))
            };
            let badge = match *st {
                sync::TrackStatus::Downloaded => paint("[D]", "32"),
                sync::TrackStatus::Unavailable => paint("[U]", "31"),
                sync::TrackStatus::Pending => paint("[P]", "33"),
                sync::TrackStatus::Archived => paint("[A]", "90"),
            };
            lines.push(format!("  {:>num_w$}. {title} {badge}", i + 1));
        }
    }
    lines.push(String::new());
    Ok(lines)
}

fn format_playlist_list(home: &Path, cfg: &mut Config, color: bool) -> Vec<String> {
    let _ = sync::discover_folder_playlists(home, cfg);
    if cfg.playlists.is_empty() {
        return vec!["No playlists configured.".to_string()];
    }
    let paint = |text: &str, code: &str| {
        if color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    };
    let manifest = cache::load_manifest(home);
    let downloads_root = config::resolve_media_downloads_dir(home, cfg);
    let mut lines = vec![String::new()];
    for (i, pl) in cfg.playlists.iter().enumerate() {
        if i > 0 {
            lines.push(String::new());
        }
        let md = config::resolve_playlist_md_path(home, cfg, pl);
        let dl = config::resolve_playlist_library_dir(home, cfg, pl);
        let tc = cache::load_track_cache(home, &pl.name);
        let doc = std::fs::read_to_string(&md)
            .ok()
            .map(|raw| markdown::parse(&raw, &pl.name, &pl.url));
        let tracks = doc.as_ref().map(|d| d.all_tracks()).unwrap_or_default();
        let total = if doc.is_some() {
            tracks.len()
        } else {
            tc.remote_count.unwrap_or(0)
        };
        let sec_count = doc.as_ref().map(|d| d.sections.len()).unwrap_or(0);
        let sec_word = if sec_count == 1 { "section" } else { "sections" };
        let track_word = if total == 1 { "track" } else { "tracks" };
        let badge = format!("[{}]", pl.source_of_truth.label());
        let counts = format!("· {total} {track_word} · {sec_count} {sec_word}");
        lines.push(format!("{}  {badge} {counts}", paint(&pl.name, "1")));
        if let Some(d) = &doc {
            let archived_ids: std::collections::HashSet<&str> = tc
                .tracks
                .iter()
                .filter(|t| t.archived)
                .map(|t| t.id.as_str())
                .collect();
            let unavail_ids: std::collections::HashSet<&str> = tc
                .tracks
                .iter()
                .filter(|t| t.unavailable)
                .map(|t| t.id.as_str())
                .collect();
            let (mut downloaded, mut unavailable, mut pending, mut archived) =
                (0usize, 0usize, 0usize, 0usize);
            for t in tracks {
                match track_status_for_cli(t, &manifest, &downloads_root, &archived_ids, &unavail_ids) {
                    sync::TrackStatus::Archived => archived += 1,
                    sync::TrackStatus::Downloaded => downloaded += 1,
                    sync::TrackStatus::Unavailable => unavailable += 1,
                    sync::TrackStatus::Pending => pending += 1,
                }
            }
            lines.push(format!(
                "  {}    Downloaded[{downloaded}], Unavailable[{unavailable}], Pending[{pending}], Archived[{archived}]",
                paint("status:", "1"),
            ));
            if !d.sections.is_empty() {
                let secs: Vec<String> = d
                    .sections
                    .iter()
                    .map(|s| format!("{}[{}]", s.title, s.tracks.len()))
                    .collect();
                lines.push(format!("  {}  {}", paint("sections:", "1"), secs.join(", ")));
            }
        }
        lines.push(format!("  {}        {}", paint("md:", "1"), md.display()));
        lines.push(format!("  {} {}", paint("library:", "1"), dl.display()));
    }
    lines.push(String::new());
    lines
}

fn find_playlist_idx(cfg: &Config, target: &str) -> Result<usize, String> {
    let found = config::resolve_playlist(cfg, target)?;
    let name = found.name.clone();
    cfg.playlists
        .iter()
        .position(|p| p.name == name)
        .ok_or_else(|| format!("Playlist '{target}' not found in config.toml."))
}
