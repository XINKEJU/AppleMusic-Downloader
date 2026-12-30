//! Local song library: discovery, metadata, import/export and audio serving.
//!
//! Downloaded tracks are ordinary audio files on disk. This module indexes
//! them (plus any audio files the user imports) into SQLite, reads their tags
//! with `lofty`, and exposes stable IDs so the webview can stream the exact
//! file with HTTP Range support — no re-download or DRM preparation needed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::{now_secs, Store};
use crate::{paths, settings};

/// Audio extensions accepted by the local library and the native file picker.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "m4a", "mp4", "mp3", "aac", "flac", "wav", "ogg", "opus", "aiff", "aif", "alac", "wma",
];

/// Directories under a download root that never contain user songs.
const SKIP_DIR_NAMES: &[&str] = &[
    "temp",
    "playback-cache",
    "lyrics-cache",
    "artwork-cache",
    "bin",
    "__MACOSX",
];

const MAX_SCAN_FILES: usize = 4000;
const MAX_SCAN_DEPTH: usize = 6;
const ARTWORK_CACHE_DIR: &str = "artwork-cache";
const LYRICS_EXTENSIONS: &[&str] = &["lrc", "srt", "ttml"];
const MAX_SIDECAR_LYRICS_BYTES: u64 = 2 * 1024 * 1024;

/// One playable song on local disk, shaped like `LibrarySong` with extra
/// local-only fields so the frontend player and tables can reuse it directly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalTrack {
    pub id: String,
    /// Absolute path to the audio file.
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub format: String,
    /// Present when the file name or tags carry an Apple Music catalog id.
    pub catalog_id: Option<String>,
    pub has_lyrics: bool,
    pub artwork_url: Option<String>,
    pub audio_url: String,
    pub added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportSummary {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
    pub total: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExportSummary {
    pub directory: String,
    pub count: usize,
    pub files: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
struct Metadata {
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    lyrics: Option<String>,
    catalog_id: Option<String>,
    artwork: Option<(Vec<u8>, String)>,
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

pub fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("ogg") | Some("opus") => "audio/ogg",
        Some("aac") => "audio/aac",
        Some("aiff") | Some("aif") => "audio/aiff",
        Some("wma") => "audio/x-ms-wma",
        _ => "audio/mp4",
    }
}

pub fn track_id_for_path(path: &Path) -> String {
    let key = path.to_string_lossy().to_string();
    let digest = Sha256::digest(key.as_bytes());
    digest[..12].iter().map(|b| format!("{b:02x}")).collect()
}

fn clean_text(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Strip a leading track number (`"03 晴天"` → `"晴天"`) and extension.
fn stem_title(stem: &str) -> String {
    let cleaned = stem.trim();
    let stripped = cleaned
        .split_once([' ', '-', '_', '.'])
        .map(|(head, tail)| {
            let head_trimmed = head.trim();
            if head_trimmed.len() <= 3 && head_trimmed.bytes().all(|b| b.is_ascii_digit()) {
                tail.trim()
            } else {
                cleaned
            }
        })
        .unwrap_or(cleaned);
    if stripped.is_empty() {
        cleaned.to_string()
    } else {
        stripped.to_string()
    }
}

/// Apple Music catalog ids are numeric (usually 9-10 digits). Recognise one
/// only when it is the whole stem, so lyrics lookup can work for renamed files.
fn catalog_id_from_stem(stem: &str) -> Option<String> {
    let t = stem.trim();
    (!t.is_empty()
        && t.len() <= 32
        && t.bytes().all(|b| b.is_ascii_digit()))
    .then(|| t.to_string())
}

fn infer_from_path(path: &Path) -> (String, String, String, Option<String>) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let title = stem_title(stem);
    let album = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.'))
        .unwrap_or("本地音乐");
    let artist = path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.'))
        .unwrap_or("未知艺人");
    let catalog_id = catalog_id_from_stem(stem);
    (title, artist.to_string(), album.to_string(), catalog_id)
}

fn read_metadata(path: &Path) -> Metadata {
    let (fallback_title, fallback_artist, fallback_album, catalog_id) = infer_from_path(path);
    let mut result = Metadata {
        title: fallback_title,
        artist: fallback_artist,
        album: fallback_album,
        duration_ms: 0,
        lyrics: None,
        catalog_id,
        artwork: None,
    };

    if let Some(tagged) = Probe::open(path)
        .ok()
        .and_then(|p| p.guess_file_type().ok())
        .and_then(|p| p.read().ok())
    {
        let seconds = tagged.properties().duration().as_secs_f64();
        if seconds.is_finite() && seconds > 0.0 {
            result.duration_ms = (seconds * 1000.0).round() as u64;
        }
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            result.title = clean_text(tag.get_string(ItemKey::TrackTitle), &result.title);
            result.artist = clean_text(tag.get_string(ItemKey::TrackArtist), &result.artist);
            result.album = clean_text(tag.get_string(ItemKey::AlbumTitle), &result.album);
            result.lyrics = tag
                .get_string(ItemKey::Lyrics)
                .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty());
            if let Some(picture) = tag.pictures().first() {
                let bytes = picture.data().to_vec();
                let mime = picture
                    .mime_type()
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_else(|| "image/jpeg".to_string());
                if !bytes.is_empty() {
                    result.artwork = Some((bytes, mime));
                }
            }
        }
    }
    result
}

fn build_track(path: &Path, meta: &Metadata, size_bytes: u64, added_at: i64) -> LocalTrack {
    let id = track_id_for_path(path);
    let format = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let has_artwork = meta.artwork.is_some() || find_sidecar_cover(path).is_some();
    LocalTrack {
        audio_url: format!("/api/local/audio/{id}"),
        artwork_url: has_artwork.then(|| format!("/api/local/artwork/{id}")),
        id,
        path: path.to_string_lossy().to_string(),
        title: meta.title.clone(),
        artist: meta.artist.clone(),
        album: meta.album.clone(),
        duration_ms: meta.duration_ms,
        size_bytes,
        format,
        catalog_id: meta.catalog_id.clone(),
        has_lyrics: find_sidecar_lyrics(path).is_some()
            || meta.catalog_id.is_some()
            || meta.lyrics.is_some(),
        added_at,
    }
}

/// Directory roots that should be kept in sync with the local library.
pub fn configured_roots(extra_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let cfg = settings::load();
    let output = cfg
        .get("output_path")
        .and_then(|v| v.as_str())
        .unwrap_or("./Apple Music");
    let main = paths::resolve_user_path(output, &paths::data_dir());
    roots.push(main);
    for extra in extra_roots {
        roots.push(paths::expand_tilde(&extra.to_string_lossy()));
    }
    let mut seen = HashSet::new();
    roots.retain(|r| seen.insert(r.to_string_lossy().to_string()));
    roots
}

fn collect_audio_files(root: &Path, out: &mut HashMap<PathBuf, u64>) {
    if out.len() >= MAX_SCAN_FILES {
        return;
    }
    let Ok(meta) = std::fs::metadata(root) else {
        return;
    };
    if meta.is_file() {
        if is_audio_file(root) && meta.len() > 0 {
            out.insert(root.to_path_buf(), meta.len());
        }
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || SKIP_DIR_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push((path, depth + 1));
            } else if meta.is_file() && meta.len() > 0 && is_audio_file(&path) {
                out.insert(path, meta.len());
                if out.len() >= MAX_SCAN_FILES {
                    break;
                }
            }
        }
    }
}

/// Reconcile disk files with SQLite: add new downloads, refresh changed files,
/// and drop entries whose files no longer exist. Returns the full track list.
pub fn sync_tracks(store: &Store, extra_roots: &[PathBuf]) -> Vec<LocalTrack> {
    let mut disk: HashMap<PathBuf, u64> = HashMap::new();
    for root in configured_roots(extra_roots) {
        collect_audio_files(&root, &mut disk);
    }

    let existing = store.list_local_tracks();
    let existing_by_path: HashMap<PathBuf, LocalTrack> = existing
        .iter()
        .map(|t| (PathBuf::from(&t.path), t.clone()))
        .collect();

    for path in existing_by_path.keys() {
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.is_file() && meta.len() > 0 {
                disk.entry(path.clone()).or_insert(meta.len());
            }
        }
    }

    let mut keep: HashSet<String> = HashSet::new();
    let mut upserts: Vec<LocalTrack> = Vec::new();
    for (path, size) in &disk {
        if let Some(old) = existing_by_path.get(path) {
            // Sidecar `.lrc` files may appear after the audio (or after an app
            // upgrade), so re-read metadata when a previously lyric-less track
            // now has sidecar lyrics even though the audio size is unchanged.
            let lyrics_changed = !old.has_lyrics && find_sidecar_lyrics(path).is_some();
            if old.size_bytes == *size && old.duration_ms > 0 && !lyrics_changed {
                keep.insert(old.id.clone());
                continue;
            }
        }
        let meta = read_metadata(path);
        let added_at = existing_by_path
            .get(path)
            .map(|t| t.added_at)
            .unwrap_or_else(now_secs);
        let track = build_track(path, &meta, *size, added_at);
        keep.insert(track.id.clone());
        upserts.push(track);
    }
    if !upserts.is_empty() {
        let _ = store.upsert_local_tracks(&upserts);
    }
    let stale: Vec<String> = existing
        .iter()
        .filter(|t| !keep.contains(&t.id))
        .map(|t| t.id.clone())
        .collect();
    if !stale.is_empty() {
        let _ = store.delete_local_tracks(&stale);
    }
    let mut tracks = store.list_local_tracks();
    tracks.sort_by(|a, b| {
        b.added_at
            .cmp(&a.added_at)
            .then_with(|| a.title.cmp(&b.title))
    });
    tracks
}

/// Import explicit audio file or folder paths chosen by the user.
pub fn import_paths(store: &Store, raw_paths: &[String]) -> ImportSummary {
    let mut candidates: HashMap<PathBuf, u64> = HashMap::new();
    let mut summary = ImportSummary::default();
    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = paths::expand_tilde(trimmed);
        if std::fs::metadata(&path).is_err() {
            summary.errors.push(format!("找不到文件：{trimmed}"));
            continue;
        }
        let before = candidates.len();
        collect_audio_files(&path, &mut candidates);
        if candidates.len() == before && !is_audio_file(&path) {
            summary.skipped += 1;
        }
    }
    let existing = store.list_local_tracks();
    let existing_by_path: HashMap<PathBuf, LocalTrack> = existing
        .iter()
        .map(|t| (PathBuf::from(&t.path), t.clone()))
        .collect();

    let mut upserts = Vec::new();
    for (path, size) in candidates {
        if let Some(old) = existing_by_path.get(&path) {
            if old.has_lyrics || find_sidecar_lyrics(&path).is_none() {
                summary.skipped += 1;
                continue;
            }
            let meta = read_metadata(&path);
            upserts.push(build_track(&path, &meta, size, old.added_at));
            summary.updated += 1;
            continue;
        }
        let meta = read_metadata(&path);
        let track = build_track(&path, &meta, size, now_secs());
        upserts.push(track);
    }
    summary.added = upserts.len();
    summary.total = summary.added + summary.skipped;
    if !upserts.is_empty() {
        if let Err(err) = store.upsert_local_tracks(&upserts) {
            summary.errors.push(format!("写入曲库失败：{err}"));
            summary.added = 0;
        }
    }
    summary
}

/// Remove a registration from SQLite; never deletes the user's audio file.
pub fn remove_track(store: &Store, id: &str) -> bool {
    store.delete_local_tracks(&[id.to_string()]).unwrap_or(0) > 0
}

fn sanitize_component(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0') {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned.trim().trim_matches('.').to_string()
}

fn export_filename(track: &LocalTrack) -> String {
    let base = format!("{} - {}", sanitize_component(&track.artist), sanitize_component(&track.title));
    let base = base
        .trim()
        .trim_matches(|c| c == '-' || c == '_' || c == ' ' || c == '.')
        .to_string();
    let stem = if base.is_empty() {
        Path::new(&track.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(sanitize_component)
            .unwrap_or_else(|| "Untitled".into())
    } else {
        base
    };
    let ext = if track.format.is_empty() {
        "m4a".to_string()
    } else {
        sanitize_component(&track.format)
    };
    format!("{stem}.{ext}")
}

/// Copy selected local audio files into `target_dir`, preserving the originals.
pub fn export_tracks(
    store: &Store,
    ids: Option<&[String]>,
    target_dir: &str,
) -> Result<ExportSummary, String> {
    let trimmed = target_dir.trim();
    if trimmed.is_empty() {
        return Err("empty_export_directory".into());
    }
    let target = paths::resolve_user_path(trimmed, &paths::data_dir());
    paths::ensure_writable_dir(&target).map_err(|e| format!("无法创建导出目录：{e}"))?;

    let all = store.list_local_tracks();
    let chosen: Vec<LocalTrack> = match ids {
        None => all,
        Some(ids) => {
            let map: HashMap<&str, LocalTrack> =
                all.iter().map(|t| (t.id.as_str(), t.clone())).collect();
            ids.iter().filter_map(|id| map.get(id.as_str()).cloned()).collect()
        }
    };
    let mut summary = ExportSummary {
        directory: target.to_string_lossy().to_string(),
        ..Default::default()
    };
    let mut used: HashSet<String> = HashSet::new();
    for track in &chosen {
        let source = PathBuf::from(&track.path);
        if !source.is_file() {
            summary.errors.push(format!("文件不存在：{}", track.path));
            continue;
        }
        let original = export_filename(track);
        let stem = Path::new(&original)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let ext = Path::new(&original)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("m4a");
        let mut filename = original.clone();
        for n in 2..=100 {
            let candidate = if used.contains(&filename) || target.join(&filename).exists() {
                format!("{stem} ({n}).{ext}")
            } else {
                filename.clone()
            };
            if !used.contains(&candidate) && !target.join(&candidate).exists() {
                filename = candidate;
                break;
            }
            filename = candidate;
        }
        used.insert(filename.clone());
        let dest = target.join(&filename);
        if source.canonicalize().ok() == dest.canonicalize().ok() {
            summary.errors.push(format!("源文件与目标相同，已跳过：{filename}"));
            continue;
        }
        match std::fs::copy(&source, &dest) {
            Ok(_) => {
                summary.count += 1;
                summary.files.push(dest.to_string_lossy().to_string());
            }
            Err(err) => summary
                .errors
                .push(format!("导出失败 {}：{err}", track.title)),
        }
    }
    Ok(summary)
}

/// Resolve the absolute path and MIME type of one playable local track.
pub fn audio_file(store: &Store, id: &str) -> Option<(PathBuf, &'static str)> {
    let track = store.get_local_track(id)?;
    let path = PathBuf::from(&track.path);
    if path.is_file() {
        let content_type = content_type_for(&path);
        Some((path, content_type))
    } else {
        None
    }
}

fn find_sidecar_cover(audio: &Path) -> Option<(PathBuf, &'static str)> {
    let dir = audio.parent()?;
    for name in ["Cover.jpg", "cover.jpg", "Cover.png", "cover.png", "folder.jpg", "Folder.jpg"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            let mime = if name.ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            return Some((candidate, mime));
        }
    }
    None
}

/// Resolve or materialise cover artwork for one local track.
pub fn artwork_file(store: &Store, id: &str) -> Option<(PathBuf, &'static str)> {
    let track = store.get_local_track(id)?;
    let audio = PathBuf::from(&track.path);
    let cache_dir = paths::data_dir().join(ARTWORK_CACHE_DIR);
    if let Some(picture) = embedded_artwork(&audio) {
        let ext = if picture.1 == "image/png" { "png" } else { "jpg" };
        let mime: &'static str = if ext == "png" { "image/png" } else { "image/jpeg" };
        let cached = cache_dir.join(format!("{id}.{ext}"));
        if cached.is_file() && std::fs::metadata(&cached).is_ok_and(|m| m.len() > 0) {
            return Some((cached, mime));
        }
        let _ = std::fs::create_dir_all(&cache_dir);
        if std::fs::write(&cached, &picture.0).is_ok() {
            return Some((cached, mime));
        }
        return find_sidecar_cover(&audio);
    }
    find_sidecar_cover(&audio)
}

fn embedded_artwork(audio: &Path) -> Option<(Vec<u8>, String)> {
    let tagged = Probe::open(audio)
        .ok()?
        .guess_file_type()
        .ok()?
        .read()
        .ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let picture = tag.pictures().first()?;
    let data = picture.data();
    (!data.is_empty()).then(|| {
        let mime = picture
            .mime_type()
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| "image/jpeg".to_string());
        (data.to_vec(), mime)
    })
}

/// Find a sidecar lyrics file matching the audio stem (`<song>.lrc|.srt|.ttml`),
/// which is exactly how the download engine writes `synced_lyrics_path`.
pub fn find_sidecar_lyrics(audio: &Path) -> Option<(PathBuf, &'static str)> {
    let stem = audio.file_stem()?.to_str()?;
    let dir = audio.parent()?;
    for ext in LYRICS_EXTENSIONS {
        for name in [
            format!("{stem}.{ext}"),
            format!("{stem}.{}", ext.to_ascii_uppercase()),
        ] {
            let candidate = dir.join(name);
            if candidate.is_file()
                && std::fs::metadata(&candidate)
                    .is_ok_and(|m| m.len() <= MAX_SIDECAR_LYRICS_BYTES)
            {
                return Some((candidate, ext));
            }
        }
    }
    None
}

/// Convert SubRip cues into LRC lines understood by the frontend parser.
fn srt_to_lrc(raw: &str) -> String {
    let mut out = String::new();
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    for block in normalized.split("\n\n") {
        let mut times: Vec<String> = Vec::new();
        let mut text: Vec<&str> = Vec::new();
        for line in block.lines() {
            let trimmed = line.trim();
            if trimmed.contains("-->") {
                for part in trimmed.split("-->") {
                    let Some((h, m, s, ms)) = parse_srt_timestamp(part.trim()) else {
                        continue;
                    };
                    let total = h * 3600 + m * 60 + s;
                    let mins = total / 60;
                    let secs = total % 60;
                    let centis = ms / 10;
                    times.push(format!("[{mins:02}:{secs:02}.{centis:02}]"));
                }
            } else if !trimmed.is_empty()
                && !trimmed.bytes().all(|b| b.is_ascii_digit() || b == b'\r')
            {
                text.push(trimmed);
            }
        }
        if !times.is_empty() && !text.is_empty() {
            let line = text.join(" ");
            for stamp in times {
                out.push_str(&stamp);
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    out
}

fn parse_srt_timestamp(raw: &str) -> Option<(u32, u32, u32, u32)> {
    let (clock, millis) = raw.split_once([',', '.'])?;
    let parts: Vec<u32> = clock
        .split(':')
        .map(|p| p.parse::<u32>())
        .collect::<Result<_, _>>()
        .ok()?;
    if parts.len() != 3 {
        return None;
    }
    let ms_digits = millis.chars().take(3).collect::<String>();
    let ms = format!("{ms_digits:<3}").parse::<u32>().ok()?;
    Some((parts[0], parts[1], parts[2], ms))
}

fn embedded_lyrics(audio: &Path) -> Option<String> {
    let tagged = Probe::open(audio)
        .ok()?
        .guess_file_type()
        .ok()?
        .read()
        .ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    tag.get_string(ItemKey::Lyrics)
        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Lyrics for a local track: sidecar `.lrc`/`.srt`/`.ttml` first, then embedded
/// tag text. Returns `(synced_lrc, plain_text)`.
pub fn lyrics_for_track(store: &Store, id: &str) -> Option<(Option<String>, Option<String>)> {
    let track = store.get_local_track(id)?;
    let audio = PathBuf::from(&track.path);
    if let Some((path, format)) = find_sidecar_lyrics(&audio) {
        let text = std::fs::read_to_string(&path).ok()?;
        return match format {
            "lrc" => Some((Some(text), None)),
            "srt" => {
                let lrc = srt_to_lrc(&text);
                (!lrc.trim().is_empty()).then_some((Some(lrc), None))
            }
            "ttml" => {
                let parsed = crate::lyrics::parse_ttml(&text, crate::enums::SyncedLyricsFormat::Lrc);
                (parsed.synced.is_some() || parsed.unsynced.is_some())
                    .then_some((parsed.synced, parsed.unsynced))
            }
            _ => Some((None, Some(text))),
        };
    }
    embedded_lyrics(&audio).map(|plain| (None, Some(plain)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amdl-local-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recognizes_audio_extensions_and_content_types() {
        for ext in ["m4a", "MP3", "flac", "wav", "ogg"] {
            assert!(is_audio_file(Path::new(&format!("song.{ext}"))), "{ext}");
        }
        assert!(!is_audio_file(Path::new("cover.jpg")));
        assert!(!is_audio_file(Path::new("no-extension")));
        assert_eq!(content_type_for(Path::new("a.mp3")), "audio/mpeg");
        assert_eq!(content_type_for(Path::new("a.m4a")), "audio/mp4");
        assert_eq!(content_type_for(Path::new("a.flac")), "audio/flac");
    }

    #[test]
    fn stem_and_path_inference_follow_download_template() {
        let path = Path::new("/Music/周杰伦/叶惠美/03 晴天.m4a");
        let (title, artist, album, catalog) = infer_from_path(path);
        assert_eq!(title, "晴天");
        assert_eq!(artist, "周杰伦");
        assert_eq!(album, "叶惠美");
        assert_eq!(catalog, None);
        assert_eq!(
            catalog_id_from_stem("535824738"),
            Some("535824738".to_string())
        );
        assert_eq!(stem_title("01-青花瓷"), "青花瓷");
        assert_eq!(stem_title("晴天"), "晴天");
    }

    #[test]
    fn track_id_is_stable_and_safe() {
        let a = track_id_for_path(Path::new("/tmp/../Music/晴天.m4a"));
        let b = track_id_for_path(Path::new("/tmp/../Music/晴天.m4a"));
        let c = track_id_for_path(Path::new("/Music/晴天.m4a"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn export_filename_sanitizes_and_id_is_unique() {
        let track = LocalTrack {
            id: "abc".into(),
            path: "/Music/a.m4a".into(),
            title: "晴天/现场: LIVE?".into(),
            artist: "周杰伦*".into(),
            album: "叶惠美".into(),
            duration_ms: 1000,
            size_bytes: 100,
            format: "m4a".into(),
            catalog_id: None,
            has_lyrics: false,
            artwork_url: None,
            audio_url: "/api/local/audio/abc".into(),
            added_at: 1,
        };
        let name = export_filename(&track);
        assert!(!name.contains('/'));
        assert!(!name.contains(':'));
        assert!(!name.contains('?'));
        assert!(!name.contains('*'));
        assert!(name.ends_with(".m4a"));
    }

    #[test]
    fn import_and_export_roundtrip_with_real_store() {
        let root = temp_dir("roundtrip");
        let source = root.join("周杰伦").join("叶惠美");
        let target = root.join("exported");
        std::fs::create_dir_all(&source).unwrap();
        let audio = source.join("03 晴天.m4a");
        std::fs::write(&audio, b"not-real-audio-but-nonempty").unwrap();

        let store = Store::open_in_memory().unwrap();
        let summary = import_paths(&store, &[source.to_string_lossy().to_string()]);
        assert_eq!(summary.added, 1, "errors: {:?}", summary.errors);
        assert_eq!(summary.skipped, 0);

        let tracks = store.list_local_tracks();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "晴天");
        assert_eq!(tracks[0].artist, "周杰伦");
        assert_eq!(tracks[0].album, "叶惠美");
        assert!(tracks[0].audio_url.starts_with("/api/local/audio/"));

        // Re-importing the same file is a no-op.
        let again = import_paths(&store, &[audio.to_string_lossy().to_string()]);
        assert_eq!(again.added, 0);
        assert_eq!(again.skipped, 1);

        let exported = export_tracks(&store, None, &target.to_string_lossy()).unwrap();
        assert_eq!(exported.count, 1);
        assert_eq!(exported.files.len(), 1);
        assert!(Path::new(&exported.files[0]).is_file());
        assert_eq!(
            std::fs::read(&exported.files[0]).unwrap(),
            b"not-real-audio-but-nonempty"
        );

        // Export again to the same folder: no overwrite, creates a numbered copy.
        let exported2 = export_tracks(&store, None, &target.to_string_lossy()).unwrap();
        assert_eq!(exported2.count, 1);
        assert_ne!(exported.files[0], exported2.files[0]);

        assert!(audio_file(&store, &tracks[0].id).is_some());
        assert!(audio_file(&store, "missing").is_none());
        assert!(remove_track(&store, &tracks[0].id));
        assert!(store.list_local_tracks().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sidecar_lyrics_are_detected_and_served() {
        let dir = temp_dir("lyrics");
        let audio = dir.join("03 晴天.m4a");
        let lrc = dir.join("03 晴天.lrc");
        std::fs::write(&audio, b"fake-audio-bytes-for-test").unwrap();
        std::fs::write(&lrc, "[00:01.00]故事的小黄花\n[00:03.50]从出生那年就飘着\n").unwrap();

        let store = Store::open(&dir.join("db.sqlite")).unwrap();
        let summary = import_paths(&store, &[audio.to_string_lossy().to_string()]);
        assert_eq!(summary.added, 1);
        let track = &store.list_local_tracks()[0];
        assert!(track.has_lyrics, "sidecar .lrc must mark has_lyrics");
        let (synced, plain) = lyrics_for_track(&store, &track.id).unwrap();
        assert_eq!(synced.unwrap(), "[00:01.00]故事的小黄花\n[00:03.50]从出生那年就飘着\n");
        assert!(plain.is_none());

        std::fs::write(&lrc, "[00:01.00]替换后的歌词\n").unwrap();
        let (synced, _) = lyrics_for_track(&store, &track.id).unwrap();
        assert_eq!(synced.unwrap(), "[00:01.00]替换后的歌词\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn srt_sidecar_converts_to_lrc() {
        let raw = "1\n00:00:01,250 --> 00:00:04,000\n第一句\n第二句\n\n2\n00:00:05,000 --> 00:00:07,500\n第三句\n";
        let lrc = srt_to_lrc(raw);
        assert!(lrc.contains("[00:01.25]第一句 第二句\n"), "{lrc}");
        assert!(lrc.contains("[00:05.00]第三句\n"), "{lrc}");
    }
}
