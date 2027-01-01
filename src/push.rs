//! Pushes local `.md` additions, removals, and track order back to a remote playlist
//! via InnerTube using Firefox cookies exported by `yt-dlp`.

use crate::config::{self, Config};
use crate::markdown;
use crate::tools;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct PushTrack {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct PushMove {
    pub id: String,
    pub title: String,
    pub from_pos: usize,
    pub to_pos: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Hunk,
    Context,
    Delete,
    Add,
    Move,
}

#[derive(Debug, Clone)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old_num: Option<usize>,
    pub new_num: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct PushPreview {
    pub playlist: String,
    pub remote_count: usize,
    pub local_count: usize,
    pub to_delete: Vec<PushTrack>,
    pub to_add: Vec<PushTrack>,
    pub to_move: Vec<PushMove>,
    pub reorder_moves: usize,
    pub diff_lines: Vec<DiffLine>,
}

#[derive(Debug, Clone)]
pub struct PushSummary {
    pub deleted: usize,
    pub added: usize,
    pub moves: usize,
}

#[derive(Debug, Clone)]
struct RemoteItem {
    video_id: String,
    set_video_id: String,
    title: String,
}

struct PushContext {
    playlist_name: String,
    playlist_id: String,
    target_vids: Vec<String>,
    target_titles: HashMap<String, String>,
    skip_remote_ids: HashSet<String>,
    session: InnerTubeSession,
    remote_items: Vec<RemoteItem>,
}

struct InnerTubeSession {
    cookies_file: PathBuf,
    sapisid: String,
    api_key: String,
    client_ver: String,
    delegated_session_id: String,
    session_idx: String,
}

impl Drop for InnerTubeSession {
    fn drop(&mut self) {
        // clean up exported browser cookies as soon as push finishes or errors out
        let _ = fs::remove_file(&self.cookies_file);
    }
}

fn emit_log(tx: Option<&Sender<String>>, msg: impl Into<String>) {
    let line = msg.into();
    println!("{line}");
    if let Some(sender) = tx {
        let _ = sender.send(line);
    }
}

/// CLI entry point for `ypm push <playlist> [--dry-run] [--yes]`.
pub fn run(home: &Path, cfg: &Config, target: &str, dry_run: bool, yes: bool) -> Result<(), String> {
    let pl = config::resolve_playlist(cfg, target)?;
    if pl.source_of_truth == config::SourceOfTruth::Remote {
        return Err(format!(
            "Playlist '{}' is read-only (push disabled). Change `source_of_truth` in config.toml or the GUI.",
            pl.name
        ));
    }

    println!("Starting InnerTube session with {} cookies...", cookie_browser_name(cfg));
    let ctx = prepare_context(home, cfg, &pl.name, None)?;
    record_push_check_meta(home, &pl.name, ctx.remote_items.len());
    let plan = build_preview(&ctx);

    println!(
        "Fetched {} remote item(s) (local .md has {} active track(s)).",
        plan.remote_count, plan.local_count
    );
    print_plan(&plan);

    if plan.to_delete.is_empty() && plan.to_add.is_empty() && plan.reorder_moves == 0 {
        finalize_push(
            home,
            &pl.name,
            &ctx.target_vids,
            &ctx.target_titles,
            &ctx.skip_remote_ids,
            &PushSummary {
                deleted: 0,
                added: 0,
                moves: 0,
            },
        );
        println!("Playlist is already 100% in sync.");
        return Ok(());
    }
    if dry_run {
        println!("Dry run complete. No remote changes made.");
        return Ok(());
    }

    if !yes && !confirm_push()? {
        println!("Cancelled.");
        return Ok(());
    }

    let target_vids = ctx.target_vids.clone();
    let target_titles = ctx.target_titles.clone();
    let skip_remote_ids = ctx.skip_remote_ids.clone();
    let summary = apply_context(home, cfg, ctx, None)?;
    finalize_push(
        home,
        &pl.name,
        &target_vids,
        &target_titles,
        &skip_remote_ids,
        &summary,
    );
    println!(
        "Push complete: deleted {}, added {}, reordered {}.",
        summary.deleted, summary.added, summary.moves
    );
    Ok(())
}

/// Computes planned deletions, additions, and reorder moves without modifying the remote playlist
/// or mutating track archive state.
pub fn preview(home: &Path, cfg: &Config, target: &str) -> Result<PushPreview, String> {
    let ctx = prepare_context(home, cfg, target, None)?;
    record_push_check_meta(home, target, ctx.remote_items.len());
    Ok(build_preview(&ctx))
}

/// Flips a push preview into a read-only pull preview (`+` adds locally, `-` removes/archives locally).
pub fn invert_for_pull(pr: &PushPreview) -> PushPreview {
    let diff_lines = pr
        .diff_lines
        .iter()
        .map(|line| {
            let (kind, text) = match line.kind {
                DiffKind::Add => (DiffKind::Delete, line.text.clone()),
                DiffKind::Delete => (DiffKind::Add, line.text.clone()),
                DiffKind::Hunk => (DiffKind::Hunk, invert_hunk_header(&line.text)),
                other => (other, line.text.clone()),
            };
            DiffLine {
                kind,
                old_num: line.new_num,
                new_num: line.old_num,
                text,
            }
        })
        .collect();
    PushPreview {
        playlist: pr.playlist.clone(),
        remote_count: pr.remote_count,
        local_count: pr.local_count,
        to_delete: pr.to_add.clone(),
        to_add: pr.to_delete.clone(),
        to_move: pr.to_move.clone(),
        reorder_moves: pr.reorder_moves,
        diff_lines,
    }
}

fn invert_hunk_header(header: &str) -> String {
    let Some(inner) = header.strip_prefix("@@ ").and_then(|s| s.strip_suffix(" @@")) else {
        return header.to_string();
    };
    let Some((old_part, new_part)) = inner.split_once(' ') else {
        return header.to_string();
    };
    let old_range = old_part.strip_prefix('-').unwrap_or(old_part);
    let new_range = new_part.strip_prefix('+').unwrap_or(new_part);
    format!("@@ -{new_range} +{old_range} @@")
}

/// Returns `(skip_local, skip_remote)` ID sets for push diffing and execution.
/// Unavailable tracks kept in `.md` are skipped on both sides; ones removed from `.md` can still be deleted remotely.
fn push_filter_ids(
    tracks: &[crate::cache::CachedTrack],
    doc: &markdown::PlaylistDoc,
    include_queued: bool,
) -> (HashSet<String>, HashSet<String>) {
    let doc_ids: HashSet<String> = doc.all_tracks().into_iter().map(|t| t.id.clone()).collect();
    let mut skip_local = HashSet::new();
    let mut skip_remote = HashSet::new();
    for item in tracks {
        let skip_archived = item.archived && !(include_queued && item.queued_for_push);
        if item.unavailable {
            skip_local.insert(item.id.clone());
            if doc_ids.contains(&item.id) {
                skip_remote.insert(item.id.clone());
            }
        } else if skip_archived {
            skip_local.insert(item.id.clone());
        }
    }
    (skip_local, skip_remote)
}

/// Computes push diff offline using cached ordered tracks and local Markdown.
/// When `include_queued` is true (`Both`/`Local`), archived tracks marked `queued_for_push` stay included.
pub fn preview_from_snapshot(
    playlist_name: &str,
    snapshot: &[crate::cache::CachedTrack],
    doc: &markdown::PlaylistDoc,
    include_queued: bool,
) -> PushPreview {
    let (skip_local, skip_remote) = push_filter_ids(snapshot, doc, include_queued);
    let active_tracks: Vec<&markdown::Track> = doc
        .all_tracks()
        .into_iter()
        .filter(|t| !skip_local.contains(&t.id))
        .collect();
    let target_vids: Vec<String> = active_tracks.iter().map(|t| t.id.clone()).collect();
    let target_titles: HashMap<String, String> = active_tracks
        .iter()
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();
    let remote_items: Vec<RemoteItem> = snapshot
        .iter()
        .filter(|item| item.on_remote && !item.archived && !skip_remote.contains(&item.id))
        .enumerate()
        .map(|(i, item)| RemoteItem {
            video_id: item.id.clone(),
            set_video_id: format!("{}#{i}", item.id),
            title: if item.title.trim().is_empty() {
                item.id.clone()
            } else {
                item.title.clone()
            },
        })
        .collect();
    build_preview_items(playlist_name, &remote_items, &target_vids, &target_titles)
}

/// Applies deletions, additions, and LIS reorder moves to the remote playlist.
#[allow(dead_code)]
pub fn execute(home: &Path, cfg: &Config, target: &str) -> Result<PushSummary, String> {
    execute_with_logs(home, cfg, target, None)
}

/// Applies deletions, additions, and LIS reorder moves while streaming progress lines to `log_tx`.
pub fn execute_with_logs(
    home: &Path,
    cfg: &Config,
    target: &str,
    log_tx: Option<&Sender<String>>,
) -> Result<PushSummary, String> {
    let pl = config::resolve_playlist(cfg, target)?;
    if pl.source_of_truth == config::SourceOfTruth::Remote {
        return Err(format!("Playlist '{}' is read-only (push disabled).", pl.name));
    }
    let ctx = prepare_context(home, cfg, &pl.name, log_tx)?;
    let target_vids = ctx.target_vids.clone();
    let target_titles = ctx.target_titles.clone();
    let skip_remote_ids = ctx.skip_remote_ids.clone();
    let summary = apply_context(home, cfg, ctx, log_tx)?;
    finalize_push(
        home,
        &pl.name,
        &target_vids,
        &target_titles,
        &skip_remote_ids,
        &summary,
    );
    Ok(summary)
}

fn finalize_push(
    home: &Path,
    target: &str,
    target_vids: &[String],
    target_titles: &HashMap<String, String>,
    skip_remote_ids: &HashSet<String>,
    summary: &PushSummary,
) {
    let synced_items: Vec<RemoteItem> = target_vids
        .iter()
        .enumerate()
        .map(|(i, vid)| RemoteItem {
            video_id: vid.clone(),
            set_video_id: format!("{vid}#{i}"),
            title: target_titles.get(vid).cloned().unwrap_or_else(|| vid.clone()),
        })
        .collect();
    save_push_snapshot(home, target, &synced_items, skip_remote_ids);
    if summary.added > 0 || summary.deleted > 0 || summary.moves > 0 {
        crate::cache::append_history(
            home,
            format!(
                "Pushed '{target}': +{} added, -{} deleted, {} moved",
                summary.added, summary.deleted, summary.moves
            ),
        );
    }
}

fn record_push_check_meta(home: &Path, target: &str, remote_count: usize) {
    let mut tc = crate::cache::load_track_cache(home, target);
    tc.remote_count = Some(remote_count);
    tc.push_checked_at_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = crate::cache::save_track_cache(home, target, &tc);
}

fn save_push_snapshot(
    home: &Path,
    target: &str,
    items: &[RemoteItem],
    keep_on_remote: &HashSet<String>,
) {
    let mut tc = crate::cache::load_track_cache(home, target);
    let seen: HashSet<&str> = items.iter().map(|i| i.video_id.as_str()).collect();
    let remote: Vec<crate::markdown::RemoteTrack> = items
        .iter()
        .map(|i| crate::markdown::RemoteTrack {
            id: i.video_id.clone(),
            title: i.title.clone(),
            uploader: String::new(),
        })
        .collect();
    // Use `Disabled` so push-deleted tracks aren't fake-archived; clear `on_remote` on absent entries instead.
    crate::cache::upsert_remote_tracks(&mut tc, &remote, config::ArchiveMode::Disabled, false);
    for entry in &mut tc.tracks {
        if !seen.contains(entry.id.as_str()) && !keep_on_remote.contains(&entry.id) {
            entry.on_remote = false;
        }
    }
    tc.remote_count = Some(tc.tracks.iter().filter(|t| t.on_remote).count());
    let now = crate::cache::now_epoch();
    tc.push_checked_at_epoch = now;
    tc.last_synced_at_epoch = now;
    let _ = crate::cache::save_track_cache(home, target, &tc);
}

pub const SIMULATED_FAILURE_ERR: &str =
    "InnerTube edit_playlist status=STATUS_FAILED (simulated by /dev innertube)";

fn simulated_failure_path(home: &Path) -> PathBuf {
    home.join("cache").join("dev_break_innertube")
}

/// Returns true when `/dev innertube` has armed a simulated push failure for `home`.
pub fn is_simulated_failure_enabled(home: &Path) -> bool {
    simulated_failure_path(home).is_file()
}

/// Toggles the `/dev innertube` simulated failure marker for `home` and returns the new enabled state.
pub fn toggle_simulated_failure(home: &Path) -> Result<bool, String> {
    let path = simulated_failure_path(home);
    if path.is_file() {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed disabling simulated InnerTube failure: {e}"))?;
        Ok(false)
    } else {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
        fs::write(&path, "1")
            .map_err(|e| format!("Failed enabling simulated InnerTube failure: {e}"))?;
        Ok(true)
    }
}

fn prepare_context(
    home: &Path,
    cfg: &Config,
    target: &str,
    log_tx: Option<&Sender<String>>,
) -> Result<PushContext, String> {
    if is_simulated_failure_enabled(home) {
        return Err(SIMULATED_FAILURE_ERR.to_string());
    }
    let pl = config::resolve_playlist(cfg, target)?;
    let playlist_id = markdown::extract_playlist_id(&pl.url)
        .ok_or_else(|| format!("Could not extract playlist ID from '{}'", pl.url))?;

    let md_path = config::resolve_playlist_md_path(home, cfg, pl);
    if !md_path.is_file() {
        return Err(format!("Markdown file not found: {}", md_path.display()));
    }
    let raw_md = fs::read_to_string(&md_path)
        .map_err(|e| format!("Failed reading {}: {e}", md_path.display()))?;
    let doc = markdown::parse(&raw_md, &pl.name, &pl.url);
    let tc = crate::cache::load_track_cache(home, &pl.name);
    let include_queued = pl.source_of_truth != config::SourceOfTruth::Remote;
    let (skip_local, skip_remote_ids) = push_filter_ids(&tc.tracks, &doc, include_queued);

    // Skip archived and unavailable entries so locally preserved dead tracks aren't re-added remotely.
    let active_tracks: Vec<&markdown::Track> = doc
        .all_tracks()
        .into_iter()
        .filter(|t| !skip_local.contains(&t.id))
        .collect();
    if active_tracks.is_empty() {
        return Err(format!(
            "Refusing to push: {} has 0 active tracks.",
            md_path.display()
        ));
    }

    let target_vids: Vec<String> = active_tracks.iter().map(|t| t.id.clone()).collect();
    let target_titles: HashMap<String, String> = active_tracks
        .iter()
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();

    if log_tx.is_some() {
        emit_log(
            log_tx,
            format!("Starting InnerTube session ({})...", cookie_browser_name(cfg)),
        );
    }
    let session = init_session(home, cfg, &playlist_id)?;
    if log_tx.is_some() {
        emit_log(log_tx, format!("Fetching remote items for '{}'...", pl.name));
    }
    let (mut remote_items, is_editable, can_reorder) = fetch_remote_items(&session, &playlist_id)?;
    remote_items.retain(|item| !skip_remote_ids.contains(&item.video_id));
    if log_tx.is_some() {
        emit_log(
            log_tx,
            format!(
                "Loaded {} remote item(s) vs {} local active track(s)",
                remote_items.len(),
                target_vids.len()
            ),
        );
    }
    // Collaborators can have `isEditable=false` (no metadata edits) with `canReorder=true` (item edits allowed).
    if !is_editable && !can_reorder {
        return Err(format!(
            "Playlist '{}' is not editable by your signed-in {} account (isEditable={is_editable}, canReorder={can_reorder}).",
            pl.name,
            cookie_browser_name(cfg)
        ));
    }

    Ok(PushContext {
        playlist_name: pl.name.clone(),
        playlist_id,
        target_vids,
        target_titles,
        skip_remote_ids,
        session,
        remote_items,
    })
}

fn build_preview(ctx: &PushContext) -> PushPreview {
    build_preview_items(
        &ctx.playlist_name,
        &ctx.remote_items,
        &ctx.target_vids,
        &ctx.target_titles,
    )
}

fn build_preview_items(
    playlist_name: &str,
    remote_items: &[RemoteItem],
    target_vids: &[String],
    target_titles: &HashMap<String, String>,
) -> PushPreview {
    let (to_delete_raw, to_add_raw) = compute_delete_and_add(remote_items, target_vids);
    let del_sets: HashSet<&str> = to_delete_raw
        .iter()
        .map(|i| i.set_video_id.as_str())
        .collect();
    let mut post_edit: Vec<RemoteItem> = remote_items
        .iter()
        .filter(|i| !del_sets.contains(i.set_video_id.as_str()))
        .cloned()
        .collect();
    for (idx, vid) in to_add_raw.iter().enumerate() {
        post_edit.push(RemoteItem {
            video_id: vid.clone(),
            set_video_id: format!("__pending_add_{idx}_{vid}"),
            title: target_titles.get(vid).cloned().unwrap_or_else(|| vid.clone()),
        });
    }
    let (_, to_move) = plan_moves_for_items(&post_edit, target_vids, target_titles);
    let reorder_moves = to_move.len();
    let diff_lines = build_unified_diff(remote_items, &del_sets, target_vids, target_titles);

    PushPreview {
        playlist: playlist_name.to_string(),
        remote_count: remote_items.len(),
        local_count: target_vids.len(),
        to_delete: to_delete_raw
            .into_iter()
            .map(|i| PushTrack {
                id: i.video_id,
                title: i.title,
            })
            .collect(),
        to_add: to_add_raw
            .into_iter()
            .map(|vid| PushTrack {
                title: target_titles
                    .get(&vid)
                    .cloned()
                    .unwrap_or_else(|| vid.clone()),
                id: vid,
            })
            .collect(),
        to_move,
        reorder_moves,
        diff_lines,
    }
}

fn build_unified_diff(
    remote_items: &[RemoteItem],
    del_sets: &HashSet<&str>,
    target_vids: &[String],
    target_titles: &HashMap<String, String>,
) -> Vec<DiffLine> {
    let mut remote_queues: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (r, item) in remote_items.iter().enumerate() {
        if !del_sets.contains(item.set_video_id.as_str()) {
            remote_queues
                .entry(item.video_id.as_str())
                .or_default()
                .push_back(r);
        }
    }

    let mut local_to_remote: Vec<Option<usize>> = vec![None; target_vids.len()];
    let mut remote_to_local: HashMap<usize, usize> = HashMap::new();
    for (l, vid) in target_vids.iter().enumerate() {
        if let Some(q) = remote_queues.get_mut(vid.as_str()) {
            if let Some(r) = q.pop_front() {
                local_to_remote[l] = Some(r);
                remote_to_local.insert(r, l);
            }
        }
    }

    let mut surv_pairs: Vec<(usize, usize)> = Vec::new();
    for r in 0..remote_items.len() {
        if let Some(&l) = remote_to_local.get(&r) {
            surv_pairs.push((r, l));
        }
    }
    let surv_l: Vec<usize> = surv_pairs.iter().map(|&(_, l)| l).collect();
    let in_lis = find_lis_indices(&surv_l);
    let anchors: Vec<(usize, usize)> = surv_pairs
        .into_iter()
        .zip(in_lis)
        .filter_map(|(pair, keep)| keep.then_some(pair))
        .collect();

    let fmt_local = |vid: &str| {
        let title = target_titles.get(vid).map(String::as_str).unwrap_or(vid);
        format!("- [{title}](https://youtu.be/{vid})")
    };

    let mut raw: Vec<DiffLine> = Vec::new();
    let mut prev_r = 0usize;
    let mut prev_l = 0usize;
    for idx in 0..=anchors.len() {
        let (end_r, end_l) = anchors
            .get(idx)
            .copied()
            .unwrap_or((remote_items.len(), target_vids.len()));

        for r in prev_r..end_r {
            let item = &remote_items[r];
            if del_sets.contains(item.set_video_id.as_str()) {
                raw.push(DiffLine {
                    kind: DiffKind::Delete,
                    old_num: Some(r + 1),
                    new_num: None,
                    text: format!("- [{}](https://youtu.be/{})", item.title, item.video_id),
                });
            }
        }

        for l in prev_l..end_l {
            let vid = &target_vids[l];
            match local_to_remote[l] {
                None => raw.push(DiffLine {
                    kind: DiffKind::Add,
                    old_num: None,
                    new_num: Some(l + 1),
                    text: fmt_local(vid),
                }),
                Some(orig_r) => raw.push(DiffLine {
                    kind: DiffKind::Move,
                    old_num: Some(orig_r + 1),
                    new_num: Some(l + 1),
                    text: fmt_local(vid),
                }),
            }
        }

        if idx < anchors.len() {
            let (ar, al) = anchors[idx];
            raw.push(DiffLine {
                kind: DiffKind::Context,
                old_num: Some(ar + 1),
                new_num: Some(al + 1),
                text: fmt_local(&target_vids[al]),
            });
            prev_r = ar + 1;
            prev_l = al + 1;
        }
    }

    collapse_diff_hunks(&raw, 3)
}

fn collapse_diff_hunks(raw: &[DiffLine], context: usize) -> Vec<DiffLine> {
    if raw.iter().all(|r| r.kind == DiffKind::Context) {
        return Vec::new();
    }
    let n = raw.len();
    let mut keep = vec![false; n];
    for (i, row) in raw.iter().enumerate() {
        if row.kind != DiffKind::Context {
            let lo = i.saturating_sub(context);
            let hi = (i + context + 1).min(n);
            for slot in &mut keep[lo..hi] {
                *slot = true;
            }
        }
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if !keep[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && keep[i] {
            i += 1;
        }
        let slice = &raw[start..i];
        let old_start = slice.iter().find_map(|r| r.old_num).unwrap_or(1);
        let new_start = slice.iter().find_map(|r| r.new_num).unwrap_or(1);
        let old_count = slice.iter().filter(|r| r.old_num.is_some()).count();
        let new_count = slice.iter().filter(|r| r.new_num.is_some()).count();
        out.push(DiffLine {
            kind: DiffKind::Hunk,
            old_num: None,
            new_num: None,
            text: format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"),
        });
        out.extend(slice.iter().cloned());
    }
    out
}

fn plan_moves_for_items(
    remote_items: &[RemoteItem],
    target_vids: &[String],
    target_titles: &HashMap<String, String>,
) -> (Vec<PlannedMove>, Vec<PushMove>) {
    let curr_set_ids: Vec<String> = remote_items
        .iter()
        .map(|i| i.set_video_id.clone())
        .collect();
    let target_set_ids = map_target_set_ids(remote_items, target_vids);
    if curr_set_ids.len() != target_set_ids.len() {
        return (Vec::new(), Vec::new());
    }
    let planned = compute_minimal_moves(&curr_set_ids, &target_set_ids);
    let by_set: HashMap<&str, &RemoteItem> = remote_items
        .iter()
        .map(|i| (i.set_video_id.as_str(), i))
        .collect();
    let display = planned
        .iter()
        .filter_map(|mv| {
            let item = by_set.get(mv.set_id.as_str())?;
            let title = target_titles
                .get(&item.video_id)
                .cloned()
                .unwrap_or_else(|| item.title.clone());
            Some(PushMove {
                id: item.video_id.clone(),
                title,
                from_pos: mv.from_pos,
                to_pos: mv.to_pos,
            })
        })
        .collect();
    (planned, display)
}

fn apply_context(
    home: &Path,
    cfg: &Config,
    mut ctx: PushContext,
    log_tx: Option<&Sender<String>>,
) -> Result<PushSummary, String> {
    let (to_delete, to_add) = compute_delete_and_add(&ctx.remote_items, &ctx.target_vids);

    for (idx, item) in to_delete.iter().enumerate() {
        let label = crate::sync::display_track_title(&item.title, &item.video_id, None);
        emit_log(
            log_tx,
            format!(
                "  [-] Deleting ({}/{}): {label} ({})",
                idx + 1,
                to_delete.len(),
                item.video_id
            ),
        );
        let action = json!({
            "action": "ACTION_REMOVE_VIDEO",
            "removedVideoId": item.video_id,
            "setVideoId": item.set_video_id
        });
        edit_playlist(&ctx.session, &ctx.playlist_id, vec![action])
            .map_err(|e| format!("Failed deleting {}: {e}", item.video_id))?;
    }

    for (idx, vid) in to_add.iter().enumerate() {
        let raw_title = ctx.target_titles.get(vid).map(String::as_str).unwrap_or("");
        let title = crate::sync::display_track_title(raw_title, vid, None);
        emit_log(
            log_tx,
            format!("  [+] Adding ({}/{}): {title} ({vid})", idx + 1, to_add.len()),
        );
        let action = json!({
            "action": "ACTION_ADD_VIDEO",
            "addedVideoId": vid
        });
        edit_playlist(&ctx.session, &ctx.playlist_id, vec![action])
            .map_err(|e| format!("Failed adding {vid}: {e}"))?;
    }

    let mut raw_remote_after_edit: Option<Vec<RemoteItem>> = None;
    if !to_delete.is_empty() || !to_add.is_empty() {
        emit_log(
            log_tx,
            "Refreshing remote playlist state before reordering...",
        );
        let mut raw = fetch_remote_items(&ctx.session, &ctx.playlist_id)?.0;
        ctx.remote_items = raw
            .iter()
            .filter(|item| !ctx.skip_remote_ids.contains(&item.video_id))
            .cloned()
            .collect();
        // YouTube's browse endpoint can briefly return stale counts right after edits.
        for delay_ms in [400u64, 700, 1200, 1800] {
            if ctx.remote_items.len() == ctx.target_vids.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(delay_ms));
            raw = fetch_remote_items(&ctx.session, &ctx.playlist_id)?.0;
            ctx.remote_items = raw
                .iter()
                .filter(|item| !ctx.skip_remote_ids.contains(&item.video_id))
                .cloned()
                .collect();
        }
        raw_remote_after_edit = Some(raw);
    }

    let (planned, display_moves) =
        plan_moves_for_items(&ctx.remote_items, &ctx.target_vids, &ctx.target_titles);
    if ctx.remote_items.len() != ctx.target_vids.len() {
        if let Some(raw) = &raw_remote_after_edit {
            save_push_snapshot(home, &ctx.playlist_name, raw, &HashSet::new());
        }
        return Err(format!(
            "Safety abort before reorder: remote count ({}) != local count ({}).",
            ctx.remote_items.len(),
            ctx.target_vids.len()
        ));
    }

    emit_log(
        log_tx,
        format!("Applying {} LIS reorder move(s)...", planned.len()),
    );
    for (idx, (mv, info)) in planned.iter().zip(display_moves.iter()).enumerate() {
        emit_log(
            log_tx,
            format!(
                "  [~] Reordering ({}/{}): {} (#{} -> #{})",
                idx + 1,
                planned.len(),
                info.title,
                info.from_pos,
                info.to_pos
            ),
        );
        let mut action = json!({
            "action": "ACTION_MOVE_VIDEO_BEFORE",
            "setVideoId": mv.set_id
        });
        if let Some(succ) = &mv.successor {
            action["movedSetVideoIdSuccessor"] = json!(succ);
        }
        if let Err(err) = edit_playlist(&ctx.session, &ctx.playlist_id, vec![action.clone()]) {
            // Re-export cookies once if YouTube invalidates/logs out mid-push during long runs.
            let is_logged_out = err.contains("\"loggedOut\":true") || err.contains("STATUS_FAILED");
            if is_logged_out {
                emit_log(
                    log_tx,
                    "Session interrupted during reorder - refreshing cookies and retrying move...",
                );
                std::thread::sleep(Duration::from_millis(500));
                if let Ok(fresh) = init_session(home, cfg, &ctx.playlist_id) {
                    ctx.session = fresh;
                    edit_playlist(&ctx.session, &ctx.playlist_id, vec![action])
                        .map_err(|e| format!("Reorder failed at move {}/{}: {e}", idx + 1, planned.len()))?;
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            return Err(format!("Reorder failed at move {}/{}: {err}", idx + 1, planned.len()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    Ok(PushSummary {
        deleted: to_delete.len(),
        added: to_add.len(),
        moves: planned.len(),
    })
}

fn print_plan(plan: &PushPreview) {
    println!("\n=== Push Plan: {} ===", plan.playlist);
    println!("  Delete remotely : {} track(s)", plan.to_delete.len());
    for item in plan.to_delete.iter().take(10) {
        let label = crate::sync::display_track_title(&item.title, &item.id, None);
        println!("    - {label} ({})", item.id);
    }
    if plan.to_delete.len() > 10 {
        println!("    ... and {} more", plan.to_delete.len() - 10);
    }

    println!("  Add remotely    : {} track(s)", plan.to_add.len());
    for item in plan.to_add.iter().take(10) {
        let label = crate::sync::display_track_title(&item.title, &item.id, None);
        println!("    + {label} ({})", item.id);
    }
    if plan.to_add.len() > 10 {
        println!("    ... and {} more", plan.to_add.len() - 10);
    }

    println!("  Reorder moves   : {} move(s)", plan.reorder_moves);
    for mv in plan.to_move.iter().take(10) {
        println!(
            "    ~ #{} -> #{} {} ({})",
            mv.from_pos, mv.to_pos, mv.title, mv.id
        );
    }
    if plan.to_move.len() > 10 {
        println!("    ... and {} more", plan.to_move.len() - 10);
    }
}

fn confirm_push() -> Result<bool, String> {
    print!("\nProceed with pushing these changes? [y/N]: ");
    io::stdout()
        .flush()
        .map_err(|e| format!("Failed flushing stdout: {e}"))?;
    let mut ans = String::new();
    io::stdin()
        .read_line(&mut ans)
        .map_err(|e| format!("Failed reading confirmation: {e}"))?;
    Ok(ans.trim().eq_ignore_ascii_case("y"))
}

fn cookie_browser_name(cfg: &Config) -> &str {
    let trimmed = cfg.cookies_from_browser.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        "firefox"
    } else {
        trimmed
    }
}

fn init_session(home: &Path, cfg: &Config, playlist_id: &str) -> Result<InnerTubeSession, String> {
    let ytdlp = tools::find_binary(home, &cfg.ytdlp_path).ok_or_else(|| {
        format!(
            "yt-dlp not found. Run `ypm check` or place yt-dlp in {}.",
            home.join("tools").display()
        )
    })?;
    let browser = cookie_browser_name(cfg);
    let seq = NEXT_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_cookies = env::temp_dir().join(format!("ypm_it_{}_{seq}.txt", std::process::id()));
    let _ = fs::remove_file(&tmp_cookies);

    let out = tools::hidden_command(&ytdlp.to_string_lossy())
        .args([
            "--cookies-from-browser",
            browser,
            "--cookies",
            &tmp_cookies.to_string_lossy(),
            "--flat-playlist",
            "--playlist-items",
            "1",
            "-J",
            &format!("https://www.youtube.com/playlist?list={playlist_id}"),
        ])
        .output()
        .map_err(|e| format!("Failed spawning yt-dlp for cookie export: {e}"))?;

    if !tmp_cookies.is_file() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("yt-dlp did not export cookies from {browser}: {err}"));
    }

    let Some(sapisid) = parse_sapisid(&tmp_cookies) else {
        let _ = fs::remove_file(&tmp_cookies);
        return Err(format!(
            "No SAPISID cookie found in {browser}. Sign in to YouTube in {browser} first."
        ));
    };

    let html_out = tools::hidden_command(tools::curl_bin())
        .args([
            "-sS",
            "-b",
            &tmp_cookies.to_string_lossy(),
            "-H",
            "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0",
            &format!("https://www.youtube.com/playlist?list={playlist_id}"),
        ])
        .output()
        .map_err(|e| format!("Failed fetching playlist page: {e}"))?;

    if !html_out.status.success() {
        let _ = fs::remove_file(&tmp_cookies);
        return Err(String::from_utf8_lossy(&html_out.stderr).trim().to_string());
    }

    let html = String::from_utf8_lossy(&html_out.stdout);
    let Some(cfg_json) = extract_ytcfg(&html) else {
        let _ = fs::remove_file(&tmp_cookies);
        return Err("Could not locate ytcfg in playlist page HTML".to_string());
    };

    if !cfg_json.get("LOGGED_IN").and_then(Value::as_bool).unwrap_or(false) {
        let _ = fs::remove_file(&tmp_cookies);
        return Err(format!(
            "Session reports LOGGED_IN=false. Sign in to YouTube in {browser} and retry."
        ));
    }

    let api_key = cfg_json
        .get("INNERTUBE_API_KEY")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing INNERTUBE_API_KEY".to_string())?
        .to_string();
    let client_ver = cfg_json
        .get("INNERTUBE_CLIENT_VERSION")
        .and_then(Value::as_str)
        .unwrap_or("2.20261210.10.00")
        .to_string();
    let delegated_session_id = cfg_json
        .get("DELEGATED_SESSION_ID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let session_idx = cfg_json
        .get("SESSION_INDEX")
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .unwrap_or_else(|| "0".to_string())
        })
        .unwrap_or_else(|| "0".to_string());

    Ok(InnerTubeSession {
        cookies_file: tmp_cookies,
        sapisid,
        api_key,
        client_ver,
        delegated_session_id,
        session_idx,
    })
}

fn parse_sapisid(cookies_path: &Path) -> Option<String> {
    let raw = fs::read_to_string(cookies_path).ok()?;
    let mut fallback = None;
    for line in raw.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 7 && cols[0].contains("youtube.com") {
            if cols[5] == "SAPISID" {
                return Some(cols[6].trim().to_string());
            }
            if cols[5] == "__Secure-3PAPISID" && fallback.is_none() {
                fallback = Some(cols[6].trim().to_string());
            }
        }
    }
    fallback
}

fn extract_ytcfg(html: &str) -> Option<Value> {
    let start = html.find("ytcfg.set({")? + "ytcfg.set(".len();
    let slice = &html[start..];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;

    for (idx, ch) in slice.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && in_str {
            esc = true;
            continue;
        }
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&slice[..=idx]).ok();
                }
            }
        }
    }
    None
}

fn innertube_post(session: &InnerTubeSession, endpoint: &str, payload: &Value) -> Result<Value, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let auth = build_sapisid_hash(&session.sapisid, ts);
    let url = format!(
        "https://www.youtube.com/youtubei/v1/{endpoint}?key={}&prettyPrint=false",
        session.api_key
    );

    let mut cmd = tools::hidden_command(tools::curl_bin());
    cmd.args([
        "-sS",
        "--max-time",
        "30",
        "-b",
        &session.cookies_file.to_string_lossy(),
        "-X",
        "POST",
        &url,
        "-H",
        "Content-Type: application/json",
        "-H",
        "Origin: https://www.youtube.com",
        "-H",
        "X-Origin: https://www.youtube.com",
        "-H",
        "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0",
        "-H",
        &format!("Authorization: {auth}"),
        "-H",
        &format!("X-Goog-AuthUser: {}", session.session_idx),
    ]);
    if !session.delegated_session_id.is_empty() {
        cmd.args(["-H", &format!("X-Goog-PageId: {}", session.delegated_session_id)]);
    }
    cmd.args(["--data-binary", "@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed spawning curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.to_string().as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed reading curl output: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }

    let val: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Invalid JSON from InnerTube {endpoint}: {e}"))?;
    if let Some(err) = val.get("error") {
        return Err(err.to_string());
    }
    Ok(val)
}

fn fetch_remote_items(
    session: &InnerTubeSession,
    playlist_id: &str,
) -> Result<(Vec<RemoteItem>, bool, bool), String> {
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": session.client_ver
            }
        },
        "browseId": format!("VL{playlist_id}"),
        "params": "wgYCCAA="
    });

    let initial = innertube_post(session, "browse", &payload)?;
    let pl_list = find_playlist_video_list(&initial)
        .ok_or_else(|| "Missing playlistVideoListRenderer in InnerTube response".to_string())?;

    let is_editable = pl_list
        .get("isEditable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let can_reorder = pl_list
        .get("canReorder")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut all_items = Vec::new();
    let mut contents = pl_list
        .get("contents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    loop {
        let mut next_tok = None;
        for c in &contents {
            if let Some(r) = c.get("playlistVideoRenderer") {
                let Some(vid) = r.get("videoId").and_then(Value::as_str) else {
                    continue;
                };
                let Some(set_id) = r.get("setVideoId").and_then(Value::as_str) else {
                    continue;
                };
                all_items.push(RemoteItem {
                    video_id: vid.to_string(),
                    set_video_id: set_id.to_string(),
                    title: extract_renderer_title(r, vid),
                });
            } else if let Some(cont) = c.get("continuationItemRenderer") {
                if let Some(tok) = find_continuation_token(cont) {
                    next_tok = Some(tok);
                }
            }
        }

        let Some(tok) = next_tok else {
            break;
        };

        let next_payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": session.client_ver
                }
            },
            "continuation": tok
        });
        let page = innertube_post(session, "browse", &next_payload)?;
        contents.clear();
        if let Some(actions) = page.get("onResponseReceivedActions").and_then(Value::as_array) {
            for act in actions {
                if let Some(items) = act
                    .get("appendContinuationItemsAction")
                    .and_then(|a| a.get("continuationItems"))
                    .and_then(Value::as_array)
                {
                    contents.extend(items.iter().cloned());
                }
            }
        }
    }

    Ok((all_items, is_editable, can_reorder))
}

/// Raw playlist editor entry fetched from InnerTube's `PAplaylist_collaborate` panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEditor {
    pub name: String,
    pub url: String,
    pub avatar_url: String,
    pub is_owner: bool,
}

/// Fetches playlist editors (owner + collaborators) via InnerTube when a playlist exposes a collaborate panel.
/// Returns `Ok(Vec::new())` for single-owner playlists without calling `get_panel`.
pub fn fetch_playlist_editors(
    home: &Path,
    cfg: &Config,
    playlist_id: &str,
) -> Result<Vec<RemoteEditor>, String> {
    let session = init_session(home, cfg, playlist_id)?;
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": session.client_ver
            }
        },
        "browseId": format!("VL{playlist_id}"),
        "params": "wgYCCAA="
    });
    let initial = innertube_post(&session, "browse", &payload)?;
    let Some(params) = extract_collaborate_params(&initial) else {
        return Ok(Vec::new());
    };
    let panel_payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": session.client_ver
            }
        },
        "panelId": "PAplaylist_collaborate",
        "params": params
    });
    let panel = innertube_post(&session, "get_panel", &panel_payload)?;
    Ok(parse_collaborators_panel(&panel))
}

fn extract_collaborate_params(initial: &Value) -> Option<String> {
    let rows = initial
        .pointer("/header/pageHeaderRenderer/content/pageHeaderViewModel/metadata/contentMetadataViewModel/metadataRows")?
        .as_array()?;
    for row in rows {
        let Some(parts) = row.get("metadataParts").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            let Some(av) = part.pointer("/avatarStack/avatarStackViewModel") else {
                continue;
            };
            let count = av.get("avatars").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
            if count <= 1 {
                continue;
            }
            if let Some(params) = av
                .pointer("/rendererContext/commandContext/onTap/innertubeCommand/showEngagementPanelEndpoint/globalConfiguration/params")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(params.to_string());
            }
        }
    }
    None
}

fn parse_collaborators_panel(panel: &Value) -> Vec<RemoteEditor> {
    let Some(items) = panel
        .pointer("/content/engagementPanelSectionListRenderer/content/playlistCollaborationViewModel/playlistCollaborators")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(vm) = item.get("contentListItemViewModel") else {
            continue;
        };
        let name = vm
            .pointer("/title/content")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let avatar_url = vm
            .pointer("/avatar/avatarViewModel/image/sources/0/url")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let channel_id = vm
            .pointer("/rendererContext/commandContext/onTap/innertubeCommand/browseEndpoint/browseId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let url = channel_id
            .map(|cid| format!("https://www.youtube.com/channel/{cid}"))
            .unwrap_or_default();
        let is_owner = vm
            .pointer("/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text/content")
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("Owner"));
        out.push(RemoteEditor {
            name,
            url,
            avatar_url,
            is_owner,
        });
    }
    out
}

/// Fetches raw InnerTube `browse` JSON (plus continuation pages) and writes it to `cache/logs/dump_innertube_<label>.json`.
pub fn dump_innertube_playlist_json(
    home: &Path,
    cfg: &Config,
    label: &str,
    url: &str,
) -> Result<PathBuf, String> {
    let playlist_id = markdown::extract_playlist_id(url)
        .ok_or_else(|| format!("Could not extract playlist ID from '{url}'"))?;
    let session = init_session(home, cfg, &playlist_id)?;
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": session.client_ver
            }
        },
        "browseId": format!("VL{playlist_id}"),
        "params": "wgYCCAA="
    });
    let initial = innertube_post(&session, "browse", &payload)?;
    let mut continuations = Vec::new();
    let mut contents = find_playlist_video_list(&initial)
        .and_then(|pl| pl.get("contents"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    loop {
        let next_tok = contents.iter().find_map(|c| {
            c.get("continuationItemRenderer")
                .and_then(find_continuation_token)
        });
        let Some(tok) = next_tok else {
            break;
        };
        let next_payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": session.client_ver
                }
            },
            "continuation": tok
        });
        let page = innertube_post(&session, "browse", &next_payload)?;
        contents.clear();
        if let Some(actions) = page.get("onResponseReceivedActions").and_then(Value::as_array) {
            for act in actions {
                if let Some(items) = act
                    .get("appendContinuationItemsAction")
                    .and_then(|a| a.get("continuationItems"))
                    .and_then(Value::as_array)
                {
                    contents.extend(items.iter().cloned());
                }
            }
        }
        continuations.push(page);
    }

    let combined = json!({
        "initial": initial,
        "continuations": continuations,
    });
    let body = serde_json::to_string_pretty(&combined)
        .map_err(|e| format!("Failed serializing InnerTube dump: {e}"))?;
    let dir = home.join("cache").join("logs");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating {}: {e}", dir.display()))?;
    let path = dir.join(format!(
        "dump_innertube_{}.json",
        config::sanitize_name(label)
    ));
    fs::write(&path, body).map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(path)
}

fn extract_renderer_title(renderer: &Value, fallback: &str) -> String {
    renderer
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|x| x.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .or_else(|| {
            renderer
                .get("title")
                .and_then(|t| t.get("simpleText"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn find_playlist_video_list(val: &Value) -> Option<&Value> {
    match val {
        Value::Object(map) => {
            if let Some(v) = map.get("playlistVideoListRenderer") {
                return Some(v);
            }
            map.values().find_map(find_playlist_video_list)
        }
        Value::Array(arr) => arr.iter().find_map(find_playlist_video_list),
        _ => None,
    }
}

fn find_continuation_token(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(tok) = map
                .get("continuationCommand")
                .and_then(|c| c.get("token"))
                .and_then(Value::as_str)
            {
                return Some(tok.to_string());
            }
            map.values().find_map(find_continuation_token)
        }
        Value::Array(arr) => arr.iter().find_map(find_continuation_token),
        _ => None,
    }
}

/// Maps raw InnerTube/auth errors into a concise user-facing warning without extra polling requests.
pub fn innertube_warning(err: &str) -> Option<&'static str> {
    if err.contains("\"loggedOut\":true")
        || err.contains("LOGGED_IN=false")
        || err.contains("No SAPISID cookie")
    {
        Some("YouTube session signed out - sign into YouTube in Firefox and retry.")
    } else if err.contains("STATUS_FAILED") {
        Some("InnerTube rejected the edit (STATUS_FAILED) - check Firefox sign-in or YouTube availability.")
    } else if err.contains("Missing playlistVideoListRenderer") {
        Some("Missing playlist data from YouTube - if multiple Firefox accounts are signed in, switch your default YouTube account to the one owning this playlist.")
    } else if err.contains("Invalid JSON from InnerTube") || err.contains("InnerTube ") {
        Some("InnerTube returned an unexpected response - push may be temporarily unavailable.")
    } else {
        None
    }
}

fn edit_playlist(
    session: &InnerTubeSession,
    playlist_id: &str,
    actions: Vec<Value>,
) -> Result<Value, String> {
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": session.client_ver
            }
        },
        "playlistId": playlist_id,
        "actions": actions
    });
    let res = innertube_post(session, "browse/edit_playlist", &payload)?;
    if let Some(status) = res.get("status").and_then(Value::as_str) {
        if status != "STATUS_SUCCEEDED" {
            return Err(format!("InnerTube edit_playlist status={status}: {res}"));
        }
    }
    Ok(res)
}

fn compute_delete_and_add(
    current: &[RemoteItem],
    target_vids: &[String],
) -> (Vec<RemoteItem>, Vec<String>) {
    let mut target_counts: HashMap<&str, usize> = HashMap::new();
    for v in target_vids {
        *target_counts.entry(v.as_str()).or_insert(0) += 1;
    }

    let mut curr_counts: HashMap<&str, usize> = HashMap::new();
    for item in current {
        *curr_counts.entry(item.video_id.as_str()).or_insert(0) += 1;
    }

    let mut to_delete = Vec::new();
    // walk backward so extra duplicate copies get trimmed from the tail first
    for item in current.iter().rev() {
        let allowed = *target_counts.get(item.video_id.as_str()).unwrap_or(&0);
        let cur = *curr_counts.get(item.video_id.as_str()).unwrap_or(&0);
        if cur > allowed {
            to_delete.push(item.clone());
            *curr_counts.get_mut(item.video_id.as_str()).unwrap() -= 1;
        }
    }

    let mut surviving_counts: HashMap<&str, usize> = curr_counts;
    let mut seen_target: HashMap<&str, usize> = HashMap::new();
    let mut to_add = Vec::new();
    for v in target_vids {
        let c = seen_target.entry(v.as_str()).or_insert(0);
        *c += 1;
        let have = *surviving_counts.get(v.as_str()).unwrap_or(&0);
        if *c > have {
            to_add.push(v.clone());
            *surviving_counts.entry(v.as_str()).or_insert(0) += 1;
        }
    }

    (to_delete, to_add)
}

fn map_target_set_ids(current: &[RemoteItem], target_vids: &[String]) -> Vec<String> {
    let mut queues: HashMap<&str, Vec<String>> = HashMap::new();
    for item in current {
        queues
            .entry(item.video_id.as_str())
            .or_default()
            .push(item.set_video_id.clone());
    }
    let mut result = Vec::with_capacity(target_vids.len());
    for vid in target_vids {
        if let Some(q) = queues.get_mut(vid.as_str()) {
            if !q.is_empty() {
                result.push(q.remove(0));
            }
        }
    }
    result
}

// Patience-sorting Longest Increasing Subsequence mask over target positions
fn find_lis_indices(arr: &[usize]) -> Vec<bool> {
    let n = arr.len();
    let mut in_lis = vec![false; n];
    if n == 0 {
        return in_lis;
    }

    let mut tails_val = Vec::with_capacity(n);
    let mut tails_idx = Vec::with_capacity(n);
    let mut parent = vec![usize::MAX; n];

    for (i, &x) in arr.iter().enumerate() {
        let idx = tails_val.partition_point(|&v| v < x);
        if idx == tails_val.len() {
            tails_val.push(x);
            tails_idx.push(i);
        } else {
            tails_val[idx] = x;
            tails_idx[idx] = i;
        }
        if idx > 0 {
            parent[i] = tails_idx[idx - 1];
        }
    }

    let mut curr = *tails_idx.last().unwrap();
    while curr != usize::MAX {
        in_lis[curr] = true;
        curr = parent[curr];
    }
    in_lis
}

#[derive(Debug, Clone)]
struct PlannedMove {
    set_id: String,
    successor: Option<String>,
    from_pos: usize,
    to_pos: usize,
}

/// Computes minimal `ACTION_MOVE_VIDEO_BEFORE` steps to transform `curr_list` into `target_list`,
/// leaving the LIS untouched.
fn compute_minimal_moves(curr_list: &[String], target_list: &[String]) -> Vec<PlannedMove> {
    if curr_list == target_list {
        return Vec::new();
    }

    let t_pos: HashMap<&str, usize> = target_list
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();

    let arr: Vec<usize> = curr_list.iter().map(|v| t_pos[v.as_str()]).collect();
    let in_lis = find_lis_indices(&arr);

    let mut placed = vec![false; target_list.len()];
    let mut to_move = Vec::new();
    for (i, id) in curr_list.iter().enumerate() {
        let tidx = t_pos[id.as_str()];
        if in_lis[i] {
            placed[tidx] = true;
        } else {
            to_move.push((i, tidx, id.clone()));
        }
    }

    let mut moves = Vec::with_capacity(to_move.len());
    for (from_idx, tidx, id) in to_move {
        let successor = ((tidx + 1)..target_list.len())
            .find(|&j| placed[j])
            .map(|j| target_list[j].clone());
        placed[tidx] = true;
        moves.push(PlannedMove {
            set_id: id,
            successor,
            from_pos: from_idx + 1,
            to_pos: tidx + 1,
        });
    }
    moves
}

fn build_sapisid_hash(sapisid: &str, timestamp: u64) -> String {
    let raw = format!("{timestamp} {sapisid} https://www.youtube.com");
    format!("SAPISIDHASH {timestamp}_{}", sha1_hex(raw.as_bytes()))
}

fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}",
        h[0], h[1], h[2], h[3], h[4]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_rfc3174() {
        assert_eq!(
            sha1_hex(b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn computes_deletes_and_adds_with_duplicates() {
        let current = vec![
            RemoteItem {
                video_id: "test_vid_001".into(),
                set_video_id: "s1".into(),
                title: "One".into(),
            },
            RemoteItem {
                video_id: "test_vid_001".into(),
                set_video_id: "s2".into(),
                title: "One dup".into(),
            },
            RemoteItem {
                video_id: "test_vid_002".into(),
                set_video_id: "s3".into(),
                title: "Two".into(),
            },
        ];
        let target = vec!["test_vid_001".to_string(), "test_vid_003".to_string()];

        let (del, add) = compute_delete_and_add(&current, &target);
        assert_eq!(del.len(), 2);
        assert_eq!(add, vec!["test_vid_003".to_string()]);
    }

    #[test]
    fn lis_minimal_moves_reproduces_target() {
        let base: Vec<String> = (0..120).map(|i| format!("id_{i:03}")).collect();
        let mut seed = 0x1234_5678_9abc_def0u64;
        for _ in 0..100 {
            let mut target = base.clone();
            for i in (1..target.len()).rev() {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let j = (seed as usize) % (i + 1);
                target.swap(i, j);
            }
            let moves = compute_minimal_moves(&base, &target);
            let mut sim = base.clone();
            for mv in moves {
                let from = sim.iter().position(|x| x == &mv.set_id).unwrap();
                sim.remove(from);
                let to = match mv.successor {
                    Some(succ) => sim.iter().position(|x| x == &succ).unwrap(),
                    None => sim.len(),
                };
                sim.insert(to, mv.set_id);
            }
            assert_eq!(sim, target);
        }
    }

    #[test]
    fn unified_diff_builds_hunks_for_delete_add_and_move() {
        let remote: Vec<RemoteItem> = (1..=8)
            .map(|i| RemoteItem {
                video_id: format!("test_vid_{i:03}"),
                set_video_id: format!("s{i}"),
                title: format!("Sample Track {i}"),
            })
            .collect();
        // Keep 1..4 (deleting 2), move 8 before 6, add 9 at end.
        let target: Vec<String> = vec![
            "test_vid_001",
            "test_vid_003",
            "test_vid_004",
            "test_vid_005",
            "test_vid_008",
            "test_vid_006",
            "test_vid_007",
            "test_vid_009",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let titles: HashMap<String, String> = target
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), format!("Track {}", i + 1)))
            .collect();

        let preview = build_preview_items("Test", &remote, &target, &titles);
        assert!(preview.diff_lines.iter().any(|r| r.kind == DiffKind::Hunk));
        assert!(preview.diff_lines.iter().any(|r| r.kind == DiffKind::Delete && r.old_num == Some(2)));
        assert!(preview.diff_lines.iter().any(|r| r.kind == DiffKind::Move && r.old_num == Some(8) && r.new_num == Some(5)));
        assert!(preview.diff_lines.iter().any(|r| r.kind == DiffKind::Add && r.new_num == Some(8)));
    }

    #[test]
    fn preview_from_snapshot_treats_local_only_tracks_as_additions() {
        let snapshot = vec![
            crate::cache::CachedTrack {
                id: "v1".to_string(),
                title: "Remote Track".to_string(),
                on_remote: true,
                ..Default::default()
            },
            crate::cache::CachedTrack {
                id: "v_local".to_string(),
                title: "Local Track".to_string(),
                on_remote: false,
                ..Default::default()
            },
            crate::cache::CachedTrack {
                id: "v_queued".to_string(),
                title: "Queued Archived Track".to_string(),
                archived: true,
                on_remote: true,
                queued_for_push: true,
                ..Default::default()
            },
        ];
        let doc = markdown::parse(
            "# Mix\n* [Remote Track](https://youtu.be/v1)\n* [Local Track](https://youtu.be/v_local)\n* [Queued Archived Track](https://youtu.be/v_queued)\n",
            "Mix",
            "",
        );
        let plan = preview_from_snapshot("Mix", &snapshot, &doc, true);
        assert!(plan.to_delete.is_empty());
        assert_eq!(plan.to_add.len(), 2);
        assert!(plan.to_add.iter().any(|t| t.id == "v_local"));
        assert!(plan.to_add.iter().any(|t| t.id == "v_queued"));

        let ro_plan = preview_from_snapshot("Mix", &snapshot, &doc, false);
        assert_eq!(ro_plan.to_add.len(), 1);
        assert_eq!(ro_plan.to_add[0].id, "v_local");

        let pull = invert_for_pull(&ro_plan);
        assert!(pull.to_add.is_empty());
        assert_eq!(pull.to_delete.len(), 1);
        assert_eq!(pull.to_delete[0].id, "v_local");
        assert!(pull.diff_lines.iter().any(|r| r.kind == DiffKind::Delete && r.old_num == Some(2)));
        assert_eq!(invert_hunk_header("@@ -1,3 +4,5 @@"), "@@ -4,5 +1,3 @@");
    }

    #[test]
    fn preview_from_snapshot_skips_unavailable_tracks_in_doc() {
        let snapshot = vec![
            crate::cache::CachedTrack {
                id: "v_live".to_string(),
                title: "Live Track".to_string(),
                on_remote: true,
                ..Default::default()
            },
            crate::cache::CachedTrack {
                id: "v_dead_local".to_string(),
                title: "".to_string(),
                unavailable: true,
                on_remote: false,
                ..Default::default()
            },
            crate::cache::CachedTrack {
                id: "v_dead_kept".to_string(),
                title: "Dead Kept".to_string(),
                unavailable: true,
                on_remote: true,
                ..Default::default()
            },
            crate::cache::CachedTrack {
                id: "v_dead_removed".to_string(),
                title: "Dead Removed".to_string(),
                unavailable: true,
                on_remote: true,
                ..Default::default()
            },
        ];
        let doc = markdown::parse(
            "# Mix\n* [Live Track](https://youtu.be/v_live)\n* [](https://youtu.be/v_dead_local)\n* [Dead Kept](https://youtu.be/v_dead_kept)\n",
            "Mix",
            "",
        );
        let plan = preview_from_snapshot("Mix", &snapshot, &doc, true);
        assert!(plan.to_add.is_empty());
        assert_eq!(plan.to_delete.len(), 1);
        assert_eq!(plan.to_delete[0].id, "v_dead_removed");
        assert_eq!(plan.reorder_moves, 0);
    }

    #[test]
    fn save_push_snapshot_clears_removed_on_remote_and_unarchives_pushed() {
        let dir = std::env::temp_dir().join(format!(
            "ypm_push_snap_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let tc = crate::cache::TrackCache {
            tracks: vec![
                crate::cache::CachedTrack {
                    id: "v_del".to_string(),
                    title: "Deleted Track".to_string(),
                    on_remote: true,
                    ..Default::default()
                },
                crate::cache::CachedTrack {
                    id: "v_queued".to_string(),
                    title: "Queued Track".to_string(),
                    archived: true,
                    queued_for_push: true,
                    on_remote: false,
                    ..Default::default()
                },
                crate::cache::CachedTrack {
                    id: "v_arch".to_string(),
                    title: "Archived Track".to_string(),
                    archived: true,
                    on_remote: false,
                    ..Default::default()
                },
                crate::cache::CachedTrack {
                    id: "v_dead_kept".to_string(),
                    title: "Dead Kept".to_string(),
                    unavailable: true,
                    on_remote: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        crate::cache::save_track_cache(&dir, "Mix", &tc).unwrap();
        let synced = vec![RemoteItem {
            video_id: "v_queued".to_string(),
            set_video_id: "v_queued#0".to_string(),
            title: "Queued Track".to_string(),
        }];
        let keep: HashSet<String> = ["v_dead_kept".to_string()].into_iter().collect();
        save_push_snapshot(&dir, "Mix", &synced, &keep);
        let after = crate::cache::load_track_cache(&dir, "Mix");
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(after.remote_count, Some(2));
        assert!(after.push_checked_at_epoch > 0);
        let del = after.find("v_del").unwrap();
        assert!(!del.on_remote);
        assert!(!del.archived);
        let queued = after.find("v_queued").unwrap();
        assert!(queued.on_remote);
        assert!(!queued.archived);
        assert!(!queued.queued_for_push);
        let arch = after.find("v_arch").unwrap();
        assert!(arch.archived);
        assert!(!arch.on_remote);
        let dead_kept = after.find("v_dead_kept").unwrap();
        assert!(dead_kept.on_remote);
        assert!(dead_kept.unavailable);
    }

    #[test]
    fn parses_collaborate_params_and_editor_panel() {
        let initial = json!({
            "header": {
                "pageHeaderRenderer": {
                    "content": {
                        "pageHeaderViewModel": {
                            "metadata": {
                                "contentMetadataViewModel": {
                                    "metadataRows": [{
                                        "metadataParts": [{
                                            "avatarStack": {
                                                "avatarStackViewModel": {
                                                    "avatars": [{}, {}],
                                                    "rendererContext": {
                                                        "commandContext": {
                                                            "onTap": {
                                                                "innertubeCommand": {
                                                                    "showEngagementPanelEndpoint": {
                                                                        "globalConfiguration": {
                                                                            "params": "TEST_PARAMS"
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }]
                                    }]
                                }
                            }
                        }
                    }
                }
            }
        });
        assert_eq!(
            extract_collaborate_params(&initial).as_deref(),
            Some("TEST_PARAMS")
        );

        let panel = json!({
            "content": {
                "engagementPanelSectionListRenderer": {
                    "content": {
                        "playlistCollaborationViewModel": {
                            "playlistCollaborators": [
                                {
                                    "contentListItemViewModel": {
                                        "title": { "content": "Sample Owner " },
                                        "metadata": {
                                            "contentMetadataViewModel": {
                                                "metadataRows": [{
                                                    "metadataParts": [{ "text": { "content": "Owner" } }]
                                                }]
                                            }
                                        },
                                        "avatar": {
                                            "avatarViewModel": {
                                                "image": {
                                                    "sources": [{ "url": "https://example.com/a1.jpg" }]
                                                }
                                            }
                                        },
                                        "rendererContext": {
                                            "commandContext": {
                                                "onTap": {
                                                    "innertubeCommand": {
                                                        "browseEndpoint": { "browseId": "UC_TEST_1" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                },
                                {
                                    "contentListItemViewModel": {
                                        "title": { "content": "Sample Collab" },
                                        "avatar": {
                                            "avatarViewModel": {
                                                "image": {
                                                    "sources": [{ "url": "https://example.com/a2.jpg" }]
                                                }
                                            }
                                        },
                                        "rendererContext": {
                                            "commandContext": {
                                                "onTap": {
                                                    "innertubeCommand": {
                                                        "browseEndpoint": { "browseId": "UC_TEST_2" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });
        let editors = parse_collaborators_panel(&panel);
        assert_eq!(editors.len(), 2);
        assert_eq!(editors[0].name, "Sample Owner");
        assert!(editors[0].is_owner);
        assert_eq!(editors[0].url, "https://www.youtube.com/channel/UC_TEST_1");
        assert_eq!(editors[1].name, "Sample Collab");
        assert!(!editors[1].is_owner);
        assert_eq!(editors[1].avatar_url, "https://example.com/a2.jpg");
    }

    #[test]
    fn toggles_simulated_failure_marker() {
        let dir = std::env::temp_dir().join(format!(
            "ypm_sim_fail_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        assert!(!is_simulated_failure_enabled(&dir));
        assert!(toggle_simulated_failure(&dir).unwrap());
        assert!(is_simulated_failure_enabled(&dir));
        assert!(!toggle_simulated_failure(&dir).unwrap());
        assert!(!is_simulated_failure_enabled(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_innertube_warnings() {
        assert!(innertube_warning("{\"loggedOut\":true}").unwrap().contains("signed out"));
        assert!(innertube_warning("No SAPISID cookie found").unwrap().contains("signed out"));
        assert!(innertube_warning("edit_playlist status=STATUS_FAILED").unwrap().contains("STATUS_FAILED"));
        assert!(innertube_warning("Missing playlistVideoListRenderer").unwrap().contains("default YouTube account"));
        assert!(innertube_warning("unrelated IO error").is_none());
    }
}
