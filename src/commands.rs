//! Shared command execution used by the CLI, `ypm console`, and the GUI console.

use crate::cache;
use crate::cli::{self, Command, InstallTarget, MigrateTarget};
use crate::config::{self, Config};
use crate::daemon;
use crate::markdown;
use crate::push;
use crate::sync;
use crate::tools;
use std::io::{self, Write};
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
            if daemon::is_paused(home) {
                return Ok(vec!["Daemon is already paused.".to_string()]);
            }
            daemon::pause(home)?;
            Ok(vec!["Daemon paused.".to_string()])
        }
        Command::Resume => {
            if !daemon::is_paused(home) {
                return Ok(vec!["Daemon is already running.".to_string()]);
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
            let cleaned = url.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            let path = PathBuf::from(cleaned);
            let mut out = Vec::new();
            let pl = if sync::looks_like_local_md_input(cleaned) && path.is_file() {
                let effective_mode = source.unwrap_or(config::SourceOfTruth::Remote);
                if effective_mode == config::SourceOfTruth::Local {
                    let (mut pl, msg) = sync::register_existing_md(home, cfg, &path)?;
                    out.push(msg);
                    if let Some(entry) = cfg.playlists.iter_mut().find(|p| p.name == pl.name) {
                        entry.source_of_truth = effective_mode;
                        pl.source_of_truth = effective_mode;
                        config::save(home, cfg)?;
                    }
                    pl
                } else {
                    let (pl, msg) =
                        sync::connect_local_md(home, cfg, &path, effective_mode, None, None)?;
                    if !interactive_stdin {
                        out.push(msg);
                    }
                    pl
                }
            } else {
                let (mut pl, msg) = sync::connect_url_only(home, cfg, &url, None, None)?;
                if !interactive_stdin {
                    out.push(msg);
                }
                if let Some(mode) = source
                    && let Some(entry) = cfg.playlists.iter_mut().find(|p| p.name == pl.name)
                {
                    entry.source_of_truth = mode;
                    pl.source_of_truth = mode;
                    config::save(home, cfg)?;
                }
                pl
            };
            if daemon::status(home).is_some_and(|st| !st.paused) {
                let _ = daemon::trigger_sync(home);
                out.push(format!("Syncing '{}'.", pl.name));
            } else {
                out.push(format!(
                    "Connected '{}'. Run `ypm daemon` to download tracks.",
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
            let name = cfg.playlists[idx].name.clone();
            let md_path = config::resolve_playlist_md_path(home, cfg, &cfg.playlists[idx]);
            let is_external = sync::is_external_md(home, cfg, &md_path);
            let delete_md = !is_external || delete_ext_flag;
            if !yes {
                if !interactive_stdin {
                    return Err("Pass --yes when running `delete` inside console.".to_string());
                }
                print!("Delete '{name}' and its cached/downloaded data");
                if delete_md {
                    print!(" (including .md file)");
                } else {
                    print!(" (keeping external .md file)");
                }
                print!("? [y/N]: ");
                io::stdout()
                    .flush()
                    .map_err(|e| format!("stdout error: {e}"))?;
                let mut answer = String::new();
                io::stdin()
                    .read_line(&mut answer)
                    .map_err(|e| format!("stdin error: {e}"))?;
                if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                    return Ok(vec!["Cancelled.".to_string()]);
                }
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
            Some("sandbox" | "innertube") => {
                Err("This /dev subcommand is only available in the GUI console.".to_string())
            }
            _ => Ok(crate::cli::format_help(Some("/dev"), false)
                .lines()
                .map(str::to_string)
                .collect()),
        },
    }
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

fn classify_track_status(
    t: &markdown::Track,
    manifest: &cache::Manifest,
    downloads_root: &Path,
    archived_ids: &std::collections::HashSet<&str>,
    unavail_ids: &std::collections::HashSet<&str>,
) -> &'static str {
    let is_dl = manifest
        .tracks
        .get(&t.id)
        .is_some_and(|rel| downloads_root.join(rel).is_file());
    let is_unavail = archived_ids.contains(t.id.as_str())
        || unavail_ids.contains(t.id.as_str())
        || sync::is_unavailable_title(&t.title)
        || manifest
            .failed
            .get(&t.id)
            .is_some_and(|err| sync::is_unavailable_error(err));
    if is_dl && is_unavail {
        "archived"
    } else if is_dl {
        "downloaded"
    } else if is_unavail {
        "unavailable"
    } else {
        "pending"
    }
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
    let (label, rows): (String, Vec<(&markdown::Track, &'static str)>) = match raw_filter {
        None => (
            "All".to_string(),
            all.into_iter()
                .map(|t| (t, classify_track_status(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
                .collect(),
        ),
        Some(f) if f.eq_ignore_ascii_case("all") => (
            "All".to_string(),
            all.into_iter()
                .map(|t| (t, classify_track_status(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
                .collect(),
        ),
        Some(f)
            if matches!(
                f.to_ascii_lowercase().as_str(),
                "downloaded" | "pending" | "unavailable" | "archived"
            ) =>
        {
            let want = f.to_ascii_lowercase();
            let pretty = match want.as_str() {
                "downloaded" => "Downloaded",
                "pending" => "Pending",
                "unavailable" => "Unavailable",
                _ => "Archived",
            };
            let matched = all
                .into_iter()
                .filter_map(|t| {
                    let st = classify_track_status(t, &manifest, &downloads_root, &archived_ids, &unavail_ids);
                    (st == want).then_some((t, st))
                })
                .collect();
            (pretty.to_string(), matched)
        }
        Some(f) => {
            let Some(sec) = doc.sections.iter().find(|s| s.title.eq_ignore_ascii_case(f)) else {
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
                .map(|t| (t, classify_track_status(t, &manifest, &downloads_root, &archived_ids, &unavail_ids)))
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
            let title = if t.uploader.trim().is_empty() {
                t.title.clone()
            } else {
                format!("{} {}", t.title, paint(&format!("- {}", t.uploader), "90"))
            };
            let badge = match *st {
                "downloaded" => paint("[D]", "32"),
                "unavailable" => paint("[U]", "31"),
                "pending" => paint("[P]", "33"),
                _ => paint("[A]", "90"),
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
        let total = tracks.len();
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
                match classify_track_status(t, &manifest, &downloads_root, &archived_ids, &unavail_ids) {
                    "archived" => archived += 1,
                    "downloaded" => downloaded += 1,
                    "unavailable" => unavailable += 1,
                    _ => pending += 1,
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
