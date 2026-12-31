//! Parses and serializes playlist `.md` files and generates `.m3u8` playlists.

use crate::config::{ArchiveMode, sanitize_name};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Parsed representation of a playlist `.md` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistDoc {
    pub title: String,
    pub url: String,
    pub root_tracks: Vec<Track>,
    pub sections: Vec<Section>,
}

impl PlaylistDoc {
    /// Returns every track across root and all subsections in document order.
    pub fn all_tracks(&self) -> Vec<&Track> {
        self.root_tracks
            .iter()
            .chain(self.sections.iter().flat_map(|s| s.tracks.iter()))
            .collect()
    }
}

/// A `##`, `###`, etc. sub-playlist inside a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub level: usize,
    pub title: String,
    pub url: Option<String>,
    pub tracks: Vec<Track>,
}

/// One track entry (`* [Title](url) | Uploader`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub uploader: String,
}

/// Minimal track info returned by a remote playlist fetch before syncing `.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrack {
    pub id: String,
    pub title: String,
    pub uploader: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncDiff {
    pub added: usize,
    pub archived: usize,
    pub removed: usize,
}

/// Parses Markdown text into a `PlaylistDoc`.
pub fn parse(text: &str, fallback_title: &str, fallback_url: &str) -> PlaylistDoc {
    let mut doc = PlaylistDoc {
        title: fallback_title.to_string(),
        url: fallback_url.to_string(),
        root_tracks: Vec::new(),
        sections: Vec::new(),
    };

    for raw_line in text.lines() {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('#') {
            let level = line.chars().take_while(|&c| c == '#').count();
            let rest = line[level..].trim();
            if rest.is_empty() {
                continue;
            }
            let (title, url) = parse_header_link(rest);
            if level == 1 {
                doc.title = title;
                if let Some(u) = url {
                    doc.url = u;
                }
            } else {
                doc.sections.push(Section {
                    level,
                    title,
                    url,
                    tracks: Vec::new(),
                });
            }
            continue;
        }

        if let Some(track) = parse_track_line(line) {
            if let Some(sec) = doc.sections.last_mut() {
                sec.tracks.push(track);
            } else {
                doc.root_tracks.push(track);
            }
        }
    }

    doc
}

/// Serializes `doc` back to canonical Markdown (`#` root, `##` sections, `* [Title](url) | Uploader`).
pub fn serialize(doc: &PlaylistDoc) -> String {
    let mut out = String::new();
    if doc.url.is_empty() {
        out.push_str(&format!("# {}\n", doc.title));
    } else {
        out.push_str(&format!("# [{}]({})\n", doc.title, doc.url));
    }

    for track in &doc.root_tracks {
        out.push_str(&format_track_line(track));
        out.push('\n');
    }

    for sec in &doc.sections {
        out.push('\n');
        let hashes = "#".repeat(sec.level.max(2));
        match &sec.url {
            Some(url) if !url.is_empty() => out.push_str(&format!("{hashes} [{}]({url})\n", sec.title)),
            _ => out.push_str(&format!("{hashes} {}\n", sec.title)),
        }
        for track in &sec.tracks {
            out.push_str(&format_track_line(track));
            out.push('\n');
        }
    }

    out
}

/// Reconciles `doc` against live `remote` using optional `prev_remote_ids` as base.
/// Unpushed local additions (`!prev_remote_ids`) stay intact; unpushed local deletions (`prev_remote_ids`) are not re-added.
/// When `archive_mode` is `Safe`, missing remote tracks remain in `.md` (archived status lives in `track_cache`).
/// When `Enabled`, confirmed unavailable placeholders stay in `.md`, while disappeared tracks are removed.
/// When `Disabled`, both unavailable placeholders and disappeared tracks are removed from `.md`.
/// New tracks go straight under root if there are no sections yet, or into `## Uncategorized`.
pub fn apply_remote_sync(
    doc: &mut PlaylistDoc,
    remote: &[RemoteTrack],
    prev_remote_ids: Option<&HashSet<&str>>,
    archive_mode: ArchiveMode,
) -> SyncDiff {
    let mut diff = SyncDiff::default();
    let keep_remote_ids: HashSet<&str> = remote
        .iter()
        .filter(|t| {
            archive_mode != ArchiveMode::Disabled
                || !crate::sync::is_unavailable_title(&t.title)
        })
        .map(|t| t.id.as_str())
        .collect();

    if archive_mode != ArchiveMode::Safe {
        reconcile_track_list(
            &mut doc.root_tracks,
            &keep_remote_ids,
            prev_remote_ids,
            &mut diff.removed,
        );
        for sec in &mut doc.sections {
            reconcile_track_list(
                &mut sec.tracks,
                &keep_remote_ids,
                prev_remote_ids,
                &mut diff.removed,
            );
        }
    }

    let mut existing_ids: HashSet<String> = doc.root_tracks.iter().map(|t| t.id.clone()).collect();
    for sec in &doc.sections {
        for t in &sec.tracks {
            existing_ids.insert(t.id.clone());
        }
    }

    let new_tracks: Vec<Track> = remote
        .iter()
        .filter(|t| {
            let is_local_pending_delete = prev_remote_ids
                .is_some_and(|prev| prev.contains(t.id.as_str()));
            keep_remote_ids.contains(t.id.as_str())
                && !is_local_pending_delete
                && existing_ids.insert(t.id.clone())
        })
        .map(|t| Track {
            id: t.id.clone(),
            title: t.title.clone(),
            uploader: t.uploader.clone(),
        })
        .collect();

    if new_tracks.is_empty() {
        return diff;
    }

    diff.added = new_tracks.len();
    if doc.sections.is_empty() {
        doc.root_tracks.extend(new_tracks);
    } else if let Some(uncat) = doc
        .sections
        .iter_mut()
        .find(|s| s.title.eq_ignore_ascii_case("Uncategorized"))
    {
        uncat.tracks.extend(new_tracks);
    } else {
        doc.sections.push(Section {
            level: 2,
            title: "Uncategorized".to_string(),
            url: None,
            tracks: new_tracks,
        });
    }

    diff
}

/// Reorders flat playlists (`doc.sections.is_empty()`) to match `remote` order.
/// Unmatched local/archived tracks stay at the end in their existing relative order.
pub fn apply_remote_order(doc: &mut PlaylistDoc, remote: &[RemoteTrack]) -> bool {
    if !doc.sections.is_empty() || doc.root_tracks.is_empty() {
        return false;
    }
    let mut queues: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (idx, t) in doc.root_tracks.iter().enumerate() {
        queues.entry(t.id.as_str()).or_default().push_back(idx);
    }
    let mut used = vec![false; doc.root_tracks.len()];
    let mut order: Vec<usize> = Vec::with_capacity(doc.root_tracks.len());
    for rt in remote {
        if let Some(q) = queues.get_mut(rt.id.as_str())
            && let Some(idx) = q.pop_front()
        {
            used[idx] = true;
            order.push(idx);
        }
    }
    for (idx, was_used) in used.into_iter().enumerate() {
        if !was_used {
            order.push(idx);
        }
    }
    if order.iter().enumerate().all(|(i, &idx)| i == idx) {
        return false;
    }
    let orig = std::mem::take(&mut doc.root_tracks);
    let mut slots: Vec<Option<Track>> = orig.into_iter().map(Some).collect();
    doc.root_tracks = order
        .into_iter()
        .filter_map(|idx| slots[idx].take())
        .collect();
    true
}

fn reconcile_track_list(
    list: &mut Vec<Track>,
    remote_ids: &HashSet<&str>,
    prev_remote_ids: Option<&HashSet<&str>>,
    removed_count: &mut usize,
) {
    let is_local_addition = |id: &str| {
        prev_remote_ids.is_some_and(|prev| !prev.contains(id))
    };
    let before = list.len();
    list.retain(|t| remote_ids.contains(t.id.as_str()) || is_local_addition(&t.id));
    *removed_count += before - list.len();
}

/// Returns `<playlist_lib_dir>/<Title>.m3u8` for `"Root"` or `<Section>.m3u8` otherwise.
pub fn section_m3u8_path(playlist_lib_dir: &Path, title: &str, sec_name: &str) -> PathBuf {
    let name = if sec_name == "Root" { title } else { sec_name };
    playlist_lib_dir.join(format!("{}.m3u8", sanitize_name(name)))
}

/// Writes the full-playlist `<Title>.m3u8` and each section `.m3u8` directly into `<playlist_lib_dir>/`.
/// Deeper subsections (`###`) are included in their parent (`##`) `.m3u8` automatically.
/// Tracks without a downloaded file in `downloaded` are skipped.
pub fn write_m3u8_files(
    doc: &PlaylistDoc,
    playlist_lib_dir: &Path,
    downloaded: &HashMap<String, PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(playlist_lib_dir)
        .map_err(|e| format!("Failed creating m3u8 folder {}: {e}", playlist_lib_dir.display()))?;

    let mut written = Vec::new();
    let mut section_paths = HashSet::new();

    let all_tracks = doc.all_tracks();
    let root_path = section_m3u8_path(playlist_lib_dir, &doc.title, "Root");
    write_single_m3u8(&root_path, playlist_lib_dir, &all_tracks, downloaded)?;
    section_paths.insert(root_path.clone());
    written.push(root_path);

    // each section gets its own tracks plus any immediately following deeper subsections
    for (idx, sec) in doc.sections.iter().enumerate() {
        let mut sec_tracks: Vec<&Track> = sec.tracks.iter().collect();
        for child in &doc.sections[idx + 1..] {
            if child.level <= sec.level {
                break;
            }
            sec_tracks.extend(child.tracks.iter());
        }
        let sec_path = section_m3u8_path(playlist_lib_dir, &doc.title, &sec.title);
        write_single_m3u8(&sec_path, playlist_lib_dir, &sec_tracks, downloaded)?;
        section_paths.insert(sec_path.clone());
        written.push(sec_path);
    }

    if let Ok(entries) = fs::read_dir(playlist_lib_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_m3u8 = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("m3u8"));
            if path.is_file() && is_m3u8 && !section_paths.contains(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }

    Ok(written)
}

fn write_single_m3u8(
    file_path: &Path,
    m3u8_dir: &Path,
    tracks: &[&Track],
    downloaded: &HashMap<String, PathBuf>,
) -> Result<(), String> {
    let mut lines = vec!["#EXTM3U".to_string()];
    for t in tracks {
        let Some(audio_path) = downloaded.get(&t.id) else {
            continue;
        };
        let duration = -1;
        let label = if t.uploader.is_empty() {
            t.title.clone()
        } else {
            format!("{} - {}", t.uploader, t.title)
        };
        lines.push(format!("#EXTINF:{duration},{label}"));
        let rel = make_relative_path(m3u8_dir, audio_path);
        lines.push(rel.to_string_lossy().replace('\\', "/"));
    }

    let mut body = lines.join("\n");
    body.push('\n');
    fs::write(file_path, body)
        .map_err(|e| format!("Failed writing {}: {e}", file_path.display()))
}

fn make_relative_path(base_dir: &Path, target: &Path) -> PathBuf {
    let b: Vec<Component<'_>> = base_dir.components().collect();
    let t: Vec<Component<'_>> = target.components().collect();
    let common = b.iter().zip(t.iter()).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return target.to_path_buf();
    }

    let mut out = PathBuf::new();
    for comp in &b[common..] {
        if matches!(comp, Component::Normal(_)) {
            out.push("..");
        }
    }
    for comp in &t[common..] {
        out.push(comp.as_os_str());
    }
    out
}

fn parse_header_link(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Some(mid) = trimmed.find("](") {
            if let Some(end) = trimmed[mid + 2..].find(')') {
                let title = trimmed[1..mid].trim().to_string();
                let url = trimmed[mid + 2..mid + 2 + end].trim().to_string();
                return (title, (!url.is_empty()).then_some(url));
            }
        }
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return (String::new(), Some(trimmed.to_string()));
    }
    (trimmed.to_string(), None)
}

fn parse_track_line(line: &str) -> Option<Track> {
    let trimmed = line.trim();
    let (has_bullet, rest) = match trimmed
        .strip_prefix("* ")
        .or_else(|| trimmed.strip_prefix("- "))
    {
        Some(s) => (true, s.trim()),
        None => (false, trimmed),
    };

    if has_bullet && rest.starts_with('[') {
        // use rfind("](") so titles containing brackets still split cleanly at the link
        let mid = rest.rfind("](")?;
        let title = rest[1..mid].trim().to_string();
        let after_link = &rest[mid + 2..];
        let end_paren = after_link.find(')')?;
        let url = &after_link[..end_paren];
        let id = extract_video_id(url)?;

        let mut tail = after_link[end_paren + 1..].trim();
        if let Some(stripped) = tail.strip_prefix('|') {
            tail = stripped.trim();
        }
        return Some(Track {
            id,
            title,
            uploader: tail.to_string(),
        });
    }

    if looks_like_video_url(rest) {
        let id = extract_video_id(rest)?;
        return Some(Track {
            id,
            title: String::new(),
            uploader: String::new(),
        });
    }

    None
}

fn looks_like_video_url(s: &str) -> bool {
    !s.contains(char::is_whitespace)
        && (s.starts_with("http://")
            || s.starts_with("https://")
            || s.starts_with("www.")
            || s.starts_with("youtu.be/"))
}

/// Returns true when a track title is blank or still just its raw video ID.
pub fn needs_metadata(title: &str, id: &str) -> bool {
    let t = title.trim();
    t.is_empty() || t == id
}

/// Returns unique video IDs from bare URLs, empty links, or ID-only tracks in document order.
pub fn track_ids_needing_format(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(track) = parse_track_line(line)
            && needs_metadata(&track.title, &track.id)
            && seen.insert(track.id.clone())
        {
            ids.push(track.id);
        }
    }
    ids
}

/// Replaces bare/bulleted/empty-title video URL lines in-place using `meta` (`id -> (title, uploader)`).
/// Headers, comments, blank lines, and already-titled tracks stay untouched.
pub fn format_raw_track_lines(text: &str, meta: &HashMap<String, (String, String)>) -> String {
    let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_nl = text.ends_with('\n');
    let mut out = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push(raw_line.to_string());
            continue;
        }
        let Some(mut track) = parse_track_line(trimmed) else {
            out.push(raw_line.to_string());
            continue;
        };
        if !needs_metadata(&track.title, &track.id) {
            out.push(raw_line.to_string());
            continue;
        }
        if let Some((title, uploader)) = meta.get(&track.id)
            && !title.trim().is_empty()
        {
            track.title = title.trim().to_string();
            if track.uploader.trim().is_empty() {
                track.uploader = uploader.trim().to_string();
            }
        }
        let is_already_link = trimmed.starts_with("* [") || trimmed.starts_with("- [");
        if !needs_metadata(&track.title, &track.id) || !is_already_link {
            out.push(format_track_line(&track));
        } else {
            out.push(raw_line.to_string());
        }
    }

    let mut joined = out.join(line_ending);
    if had_trailing_nl && !text.is_empty() {
        joined.push_str(line_ending);
    }
    joined
}

fn format_track_line(track: &Track) -> String {
    let mut line = format!("* [{}](https://youtu.be/{})", track.title, track.id);
    if !track.uploader.is_empty() {
        line.push_str(&format!(" | {}", track.uploader));
    }
    line
}

/// Inserts `track` at `item_idx` in root or the given section.
pub fn insert_track_at(
    doc: &mut PlaylistDoc,
    section_idx: Option<usize>,
    item_idx: usize,
    track: Track,
) {
    match section_idx {
        None => {
            let pos = item_idx.min(doc.root_tracks.len());
            doc.root_tracks.insert(pos, track);
        }
        Some(idx) => {
            if let Some(sec) = doc.sections.get_mut(idx) {
                let pos = item_idx.min(sec.tracks.len());
                sec.tracks.insert(pos, track);
            }
        }
    }
}

/// Removes and returns the track at `item_idx` in root or the given section.
pub fn remove_track_at(
    doc: &mut PlaylistDoc,
    section_idx: Option<usize>,
    item_idx: usize,
) -> Option<Track> {
    let list = match section_idx {
        None => &mut doc.root_tracks,
        Some(idx) => &mut doc.sections.get_mut(idx)?.tracks,
    };
    (item_idx < list.len()).then(|| list.remove(item_idx))
}

/// Moves a track from `(src_sec, src_idx)` to insertion index `(dst_sec, dst_idx)`.
pub fn move_track_at(
    doc: &mut PlaylistDoc,
    src_sec: Option<usize>,
    src_idx: usize,
    dst_sec: Option<usize>,
    dst_idx: usize,
) -> bool {
    if src_sec == dst_sec && (dst_idx == src_idx || dst_idx == src_idx + 1) {
        return false;
    }
    let Some(track) = remove_track_at(doc, src_sec, src_idx) else {
        return false;
    };
    let adjusted_idx = if src_sec == dst_sec && src_idx < dst_idx {
        dst_idx.saturating_sub(1)
    } else {
        dst_idx
    };
    insert_track_at(doc, dst_sec, adjusted_idx, track);
    true
}

/// Accepts either a raw video ID or a full watch/short URL and returns the extracted ID.
pub fn parse_song_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(id) = extract_video_id(trimmed) {
        return Some(id);
    }
    if !trimmed.contains(['/', '?', '&', ' ', ':'])
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Some(trimmed.to_string());
    }
    None
}

fn extract_video_id(url: &str) -> Option<String> {
    if let Some(pos) = url.find("youtu.be/") {
        let id = url[pos + 9..].split(['?', '&', '/']).next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if let Some(pos) = url.find("/shorts/") {
        let id = url[pos + 8..].split(['?', '&', '/']).next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if let Some(pos) = url.find("v=") {
        let id = url[pos + 2..].split(['&', '#']).next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    None
}

/// Extracts `list=<id>` from a playlist URL.
pub fn extract_playlist_id(url: &str) -> Option<String> {
    if let Some(pos) = url.find("list=") {
        let id = url[pos + 5..].split(['&', '#']).next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    None
}

/// Resolves a section by exact case-insensitive title or unique prefix match.
/// Returns `Ok(None)` when nothing matches, or `Err` listing candidates when ambiguous.
pub fn resolve_section<'a>(sections: &'a [Section], query: &str) -> Result<Option<&'a Section>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(exact) = sections.iter().find(|s| s.title.eq_ignore_ascii_case(trimmed)) {
        return Ok(Some(exact));
    }
    let needle = trimmed.to_lowercase();
    let matches: Vec<&Section> = sections
        .iter()
        .filter(|s| s.title.to_lowercase().starts_with(&needle))
        .collect();
    match matches.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(*one)),
        many => {
            let names: Vec<&str> = many.iter().map(|s| s.title.as_str()).collect();
            Err(format!(
                "Multiple sections start with '{trimmed}': {}. Please specify more of the name.",
                names.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn parses_nested_sections_and_roundtrips() {
        let input = "\
# [Sample Mix](https://example.com/playlist?list=TEST_01)
* [Root Track](https://youtu.be/test_vid_001) | Artist One

## Genre A
* [Track [Remix]](https://youtu.be/test_vid_002) | Artist Two

### Subgenre A1
* [Nested Track](https://youtu.be/test_vid_003) | Artist Three
";
        let doc = parse(input, "Fallback", "");
        assert_eq!(doc.title, "Sample Mix");
        assert_eq!(doc.root_tracks.len(), 1);
        assert_eq!(doc.sections.len(), 2);
        assert_eq!(doc.sections[0].tracks[0].title, "Track [Remix]");
        assert_eq!(doc.sections[1].level, 3);
        assert_eq!(serialize(&doc), input);
    }

    #[test]
    fn sync_adds_to_uncategorized_when_sections_exist_and_keeps_missing_when_archiving() {
        let input = "\
# [Sample Mix](https://example.com/playlist?list=TEST_01)

## Genre A
* [Track One](https://youtu.be/test_vid_001) | Artist A
* [Gone Track](https://youtu.be/test_vid_002) | Artist B
";
        let mut doc = parse(input, "Sample Mix", "");
        let remote = vec![
            RemoteTrack {
                id: "test_vid_001".to_string(),
                title: "Track One".to_string(),
                uploader: "Artist A".to_string(),
            },
            RemoteTrack {
                id: "test_vid_003".to_string(),
                title: "Fresh Track".to_string(),
                uploader: "Artist C".to_string(),
            },
        ];

        let diff = apply_remote_sync(&mut doc, &remote, None, ArchiveMode::Safe);
        assert_eq!(
            diff,
            SyncDiff {
                added: 1,
                archived: 0,
                removed: 0
            }
        );
        assert_eq!(doc.sections[0].tracks[1].id, "test_vid_002");
        assert_eq!(doc.sections[1].title, "Uncategorized");
        assert_eq!(doc.sections[1].tracks[0].id, "test_vid_003");
    }

    #[test]
    fn writes_hierarchical_m3u8_and_skips_undownloaded() {
        let input = "\
# [Hip-Hop](https://example.com/playlist?list=TEST_01)

## Artist A
* [Song One](https://youtu.be/test_vid_001) | Artist A

### Album Alpha
* [Song Two](https://youtu.be/test_vid_002) | Artist A
* [Missing Song](https://youtu.be/test_vid_003) | Artist A
";
        let doc = parse(input, "Hip-Hop", "");
        let tmp = env::temp_dir().join(format!("ypm_m3u8_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let lib_dir = tmp.join("library").join("Hip-Hop");
        let media_dir = tmp.join("library").join("downloads");
        fs::create_dir_all(&lib_dir).unwrap();
        let stale = lib_dir.join("Old Renamed Section.m3u8");
        fs::write(&stale, "#EXTM3U\n").unwrap();

        let mut downloaded = HashMap::new();
        downloaded.insert("test_vid_001".to_string(), media_dir.join("song1.opus"));
        downloaded.insert("test_vid_002".to_string(), media_dir.join("song2.opus"));

        let files = write_m3u8_files(&doc, &lib_dir, &downloaded).expect("write m3u8");
        assert_eq!(files.len(), 3);
        assert!(!stale.exists(), "stale section .m3u8 should be removed");

        let root_m3u8 = fs::read_to_string(lib_dir.join("Hip-Hop.m3u8")).unwrap();
        assert!(root_m3u8.contains("../downloads/song1.opus"));

        let artist_m3u8 = fs::read_to_string(lib_dir.join("Artist A.m3u8")).unwrap();
        assert!(artist_m3u8.contains("../downloads/song1.opus"));
        assert!(artist_m3u8.contains("../downloads/song2.opus"));
        assert!(!artist_m3u8.contains("Missing Song"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extracts_playlist_and_video_ids() {
        assert_eq!(parse_header_link("https://example.com/playlist?list=TEST_01"), (String::new(), Some("https://example.com/playlist?list=TEST_01".to_string())));
        assert_eq!(parse_header_link("[](https://example.com/playlist?list=TEST_01)"), (String::new(), Some("https://example.com/playlist?list=TEST_01".to_string())));
        assert_eq!(
            extract_playlist_id("https://example.com/playlist?list=PL_TEST_01&si=abc"),
            Some("PL_TEST_01".to_string())
        );
        assert_eq!(
            extract_video_id("https://example.com/watch?v=test_vid_009&t=10s"),
            Some("test_vid_009".to_string())
        );
        assert_eq!(
            parse_song_id("test_vid_010"),
            Some("test_vid_010".to_string())
        );
        assert_eq!(
            parse_song_id("https://example.com/shorts/test_vid_011?feature=share"),
            Some("test_vid_011".to_string())
        );
        assert_eq!(parse_song_id("not a valid id!"), None);
    }

    #[test]
    fn inserts_track_into_section_at_index() {
        let mut doc = parse(
            "# Mix\n\n## Alpha\n* [First](https://youtu.be/test_vid_001)\n* [Third](https://youtu.be/test_vid_003)\n",
            "Mix",
            "",
        );
        insert_track_at(
            &mut doc,
            Some(0),
            1,
            Track {
                id: "test_vid_002".to_string(),
                title: "Second".to_string(),
                uploader: "Artist".to_string(),
            },
        );
        assert_eq!(doc.sections[0].tracks[1].id, "test_vid_002");
    }

    #[test]
    fn moves_and_removes_tracks_by_coordinates() {
        let mut doc = parse(
            "# Mix\n\n## A\n* [One](https://youtu.be/v1)\n* [Two](https://youtu.be/v2)\n* [Three](https://youtu.be/v3)\n\n## B\n* [Four](https://youtu.be/v4)\n",
            "Mix",
            "",
        );
        // Move "One" after "Three" inside section A
        assert!(move_track_at(&mut doc, Some(0), 0, Some(0), 3));
        assert_eq!(doc.sections[0].tracks[0].id, "v2");
        assert_eq!(doc.sections[0].tracks[2].id, "v1");

        // Move "Three" (now idx 1 in A) to start of section B
        assert!(move_track_at(&mut doc, Some(0), 1, Some(1), 0));
        assert_eq!(doc.sections[1].tracks[0].id, "v3");

        let removed = remove_track_at(&mut doc, Some(1), 0).unwrap();
        assert_eq!(removed.id, "v3");
    }

    #[test]
    fn three_way_sync_preserves_unpushed_local_edits() {
        let mut doc = parse(
            "# Mix\n\n## A\n* [Keep](https://youtu.be/v1)\n* [LocalAdd](https://youtu.be/v_local)\n",
            "Mix",
            "",
        );
        // Base remote had v1 and v_deleted (user deleted v_deleted locally before pushing).
        let base: HashSet<&str> = ["v1", "v_deleted"].into_iter().collect();
        // Remote now has v1, v_deleted, plus a new remote track v_remote.
        let remote = vec![
            RemoteTrack { id: "v1".into(), title: "Keep".into(), uploader: String::new() },
            RemoteTrack { id: "v_deleted".into(), title: "Del".into(), uploader: String::new() },
            RemoteTrack { id: "v_remote".into(), title: "Remote".into(), uploader: String::new() },
        ];
        let diff = apply_remote_sync(&mut doc, &remote, Some(&base), ArchiveMode::Safe);
        assert_eq!(diff.archived, 0);
        assert_eq!(diff.added, 1);
        let ids: Vec<String> = doc.all_tracks().into_iter().map(|t| t.id.clone()).collect();
        assert!(ids.contains(&"v_local".to_string()));
        assert!(ids.contains(&"v_remote".to_string()));
        assert!(!ids.contains(&"v_deleted".to_string()));

        // `Enabled` keeps confirmed unavailable placeholders while removing disappeared tracks.
        let mut doc_en = parse(
            "# Mix\n\n* [Keep](https://youtu.be/v_keep)\n* [Gone](https://youtu.be/v_gone)\n* [Old Priv](https://youtu.be/v_priv)\n",
            "Mix",
            "",
        );
        let remote_en = vec![
            RemoteTrack { id: "v_keep".to_string(), title: "Keep".to_string(), uploader: String::new() },
            RemoteTrack { id: "v_priv".to_string(), title: "[Private video]".to_string(), uploader: String::new() },
        ];
        let diff_en = apply_remote_sync(&mut doc_en, &remote_en, None, ArchiveMode::Enabled);
        assert_eq!(diff_en.removed, 1);
        let ids_en: Vec<_> = doc_en.all_tracks().into_iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids_en, vec!["v_keep", "v_priv"]);

        // `Disabled` removes both disappeared tracks and confirmed unavailable placeholders.
        let mut doc_dis = parse(
            "# Mix\n\n* [Keep](https://youtu.be/v_keep)\n* [Gone](https://youtu.be/v_gone)\n* [Old Priv](https://youtu.be/v_priv)\n",
            "Mix",
            "",
        );
        let diff_dis = apply_remote_sync(&mut doc_dis, &remote_en, None, ArchiveMode::Disabled);
        assert_eq!(diff_dis.removed, 2);
        let ids_dis: Vec<_> = doc_dis.all_tracks().into_iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids_dis, vec!["v_keep"]);
    }

    #[test]
    fn apply_remote_order_sorts_flat_playlists_and_skips_sections() {
        let mut doc = parse(
            "# Mix\n\n* [C](https://youtu.be/vc)\n* [Arch](https://youtu.be/va_arch)\n* [A](https://youtu.be/va)\n* [B](https://youtu.be/vb)\n",
            "Mix",
            "",
        );
        let remote = vec![
            RemoteTrack { id: "va".to_string(), title: "A".to_string(), uploader: String::new() },
            RemoteTrack { id: "vb".to_string(), title: "B".to_string(), uploader: String::new() },
            RemoteTrack { id: "vc".to_string(), title: "C".to_string(), uploader: String::new() },
        ];
        assert!(apply_remote_order(&mut doc, &remote));
        let ids: Vec<_> = doc.root_tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["va", "vb", "vc", "va_arch"]);
        // Already sorted -> no-op.
        assert!(!apply_remote_order(&mut doc, &remote));

        // Playlists with sections stay untouched so organization is never flattened.
        let mut sectioned = parse(
            "# Mix\n\n## Sec\n* [B](https://youtu.be/vb)\n* [A](https://youtu.be/va)\n",
            "Mix",
            "",
        );
        assert!(!apply_remote_order(&mut sectioned, &remote));
    }

    #[test]
    fn parses_and_formats_bare_video_urls_in_place() {
        let raw = "\
# [Sample Mix](https://example.com/playlist?list=TEST_01)
* [Existing Track](https://youtu.be/test_vid_001) | Artist One
https://example.com/watch?v=test_vid_002
- https://youtu.be/test_vid_003?si=abc
* [](https://example.com/shorts/test_vid_004)
Not a link https://youtu.be/test_vid_005
https://example.com/playlist?list=TEST_01
";
        let doc = parse(raw, "Sample Mix", "");
        let ids: Vec<&str> = doc.all_tracks().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["test_vid_001", "test_vid_002", "test_vid_003", "test_vid_004"]
        );
        assert_eq!(
            track_ids_needing_format(raw),
            vec!["test_vid_002", "test_vid_003", "test_vid_004"]
        );

        let mut meta = HashMap::new();
        meta.insert(
            "test_vid_002".to_string(),
            ("Sample Two".to_string(), "Creator Two".to_string()),
        );
        meta.insert(
            "test_vid_004".to_string(),
            ("Sample Four".to_string(), String::new()),
        );
        let formatted = format_raw_track_lines(raw, &meta);
        assert!(formatted.contains("* [Existing Track](https://youtu.be/test_vid_001) | Artist One"));
        assert!(formatted.contains("* [Sample Two](https://youtu.be/test_vid_002) | Creator Two"));
        assert!(formatted.contains("* [](https://youtu.be/test_vid_003)"));
        assert!(formatted.contains("* [Sample Four](https://youtu.be/test_vid_004)"));
        assert!(formatted.contains("Not a link https://youtu.be/test_vid_005"));
    }

    #[test]
    fn resolve_section_matches_exact_unique_prefix_and_reports_ambiguity() {
        let doc = parse(
            "# Sample\n\n## Alpha Beats\n## Alt & Soul\n## Ambient Mix\n",
            "Sample",
            "",
        );
        assert_eq!(
            resolve_section(&doc.sections, "alpha beats").unwrap().map(|s| s.title.as_str()),
            Some("Alpha Beats")
        );
        assert_eq!(
            resolve_section(&doc.sections, "alt").unwrap().map(|s| s.title.as_str()),
            Some("Alt & Soul")
        );
        assert_eq!(
            resolve_section(&doc.sections, "missing").unwrap().map(|s| s.title.as_str()),
            None
        );
        let err = resolve_section(&doc.sections, "a").unwrap_err();
        assert!(err.contains("Alpha Beats"));
        assert!(err.contains("Alt & Soul"));
        assert!(err.contains("Ambient Mix"));
    }
}
