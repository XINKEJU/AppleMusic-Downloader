//! Native download engine: implements [`DownloadExecutor`] on top of
//! [`crate::download::download_song`] / [`crate::download::download_music_video`]
//! and [`crate::collection`] for albums, playlists and music videos.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;

use crate::apple_music::AppleMusicApi;
use crate::collection::{self, MediaKind, TrackRef};
use crate::converter;
use crate::download::{
    download_music_video, download_song, download_uploaded_video, DownloadContext,
    DownloadProgress, DownloadRequest, DownloadedSong, MusicVideoRequest, UploadedVideoRequest,
};
use crate::enums::{MusicVideoCodec, SongCodec};
use crate::error::ApiError;
use crate::interface::WidevineCdm;
use crate::native_lite::NativeLiteClient;
use crate::options::DownloadOptions;
use crate::paths;
use crate::playlist;
use crate::settings;
use crate::task::{DownloadExecutor, TaskReporter};
use crate::template::PlaylistTags;
use crate::widevine_cdm::WvdCdm;
use crate::wrapper::WrapperApi;

/// Maximum download attempts per track (gamdl: 3 attempts, 1.5 s apart).
const MAX_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(1500);

/// The real engine used by `amdl serve` and `amdl download`.
pub struct NativeExecutor;

/// Extract a catalog song id from a URL or a bare numeric id.
///
/// Supported shapes:
/// - `535824738`
/// - `https://music.apple.com/cn/song/晴天/535824738`
/// - `https://music.apple.com/cn/album/叶惠美/535825000?i=535824738`
/// - `https://music.apple.com/cn/song/晴天/535824738?i=535824738`
pub fn parse_song_id(input: &str) -> Option<String> {
    collection::parse_url(input)
        .filter(|info| info.kind == MediaKind::Song && !info.is_library)
        .map(|info| info.id)
}

/// Filesystem / permission failures will not heal on retry; retrying three
/// times only hides the real path and delays the error.
fn is_fatal_io_error(io: &std::io::Error) -> bool {
    use std::io::ErrorKind as Kind;
    if matches!(
        io.kind(),
        Kind::PermissionDenied
            | Kind::NotFound
            | Kind::AlreadyExists
            | Kind::InvalidInput
            | Kind::Unsupported
            | Kind::OutOfMemory
    ) {
        return true;
    }
    #[cfg(unix)]
    {
        // EPERM, ENOENT, EACCES, ENOTDIR, EISDIR, ENOSPC, EROFS
        matches!(io.raw_os_error(), Some(1 | 2 | 13 | 20 | 21 | 28 | 30))
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Whether a failed attempt is worth retrying (transient network/server
/// errors). Configuration, payload and filesystem errors fail immediately.
fn is_retryable(err: &ApiError) -> bool {
    match err {
        ApiError::Io(io) => !is_fatal_io_error(io),
        ApiError::Http(_) | ApiError::Response(_) => true,
        ApiError::Status { status, .. } => *status == 429 || *status >= 500,
        _ => false,
    }
}

/// Validate the resolved output directory before spending time on auth or HLS.
fn preflight_output(options: &DownloadOptions, reporter: &TaskReporter) -> Result<PathBuf, String> {
    let root = options.output_root();
    reporter.log(format!("output directory: {}", root.display()));
    paths::ensure_writable_dir(&root).map_err(|err| {
        format!(
            "output directory \"{}\" is not writable ({err}); set output_path in settings.json to an absolute writable directory or pass --output <dir>",
            root.display()
        )
    })?;
    Ok(root)
}

/// Codec candidate for one download attempt (songs and music videos have
/// different fallback chains).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackCodec {
    Song(SongCodec),
    MusicVideo(MusicVideoCodec),
}

impl TrackCodec {
    fn as_str(&self) -> &'static str {
        match self {
            TrackCodec::Song(codec) => codec.as_str(),
            TrackCodec::MusicVideo(codec) => codec.as_str(),
        }
    }
}

async fn download_track_once(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    track: &TrackRef,
    options: &DownloadOptions,
    reporter: &TaskReporter,
    codec: Option<TrackCodec>,
) -> Result<DownloadedSong, ApiError> {
    let progress_reporter = reporter.clone();
    let progress_cb = move |p: DownloadProgress| {
        let percent = if p.total_segments > 0 {
            ((p.completed_segments as f64 / p.total_segments as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        progress_reporter.item_progress(serde_json::json!({
            "title": p.title,
            "percent": percent,
            "downloaded_bytes": p.downloaded_bytes,
            "total_bytes": p.total_bytes,
        }));
    };
    match track.kind {
        MediaKind::Song => {
            let song_codec = match codec {
                Some(TrackCodec::Song(c)) => c,
                _ => options.codec_song,
            };
            let request = DownloadRequest {
                codec: song_codec,
                options,
                is_library: track.is_library,
                playlist: track.playlist.as_ref(),
            };
            download_song(api, ctx, &track.id, &request, progress_cb).await
        }
        MediaKind::MusicVideo => {
            let video_codec = match codec {
                Some(TrackCodec::MusicVideo(c)) => c,
                _ => options.codec_music_video,
            };
            let request = MusicVideoRequest {
                codec: video_codec,
                options,
                is_library: track.is_library,
                playlist: track.playlist.as_ref(),
            };
            download_music_video(api, ctx, &track.id, &request, progress_cb).await
        }
        MediaKind::Post => {
            let request = UploadedVideoRequest {
                quality: options.quality_post,
                options,
                playlist: track.playlist.as_ref(),
            };
            download_uploaded_video(api, &track.id, &request, progress_cb).await
        }
        other => Err(ApiError::Invalid(format!(
            "unsupported track kind: {}",
            other.as_str()
        ))),
    }
}

/// Apple's audio tiers, highest quality first. `SongCodec::Ask` selects the
/// best tier Apple actually advertises for each individual track and steps
/// down only when that tier is unavailable or cannot be decrypted:
/// Dolby Atmos (E-AC-3 spatial) → ALAC lossless → 256 kbps AAC → HE-AAC.
const BEST_SONG_CODECS: &[SongCodec] = &[
    SongCodec::Atmos,
    SongCodec::Alac,
    SongCodec::AacWeb,
    SongCodec::Aac,
    SongCodec::AacHeWeb,
    SongCodec::AacHe,
];

/// When `atmos_decrypt_ready` is false, skips the dual-key Atmos tier up front
/// so an automatic-quality download never wastes a full Atmos segment fetch
/// just to discover it cannot be decrypted.
fn song_codec_priority_for(primary: SongCodec, atmos_decrypt_ready: bool) -> Vec<SongCodec> {
    if primary == SongCodec::Ask {
        return BEST_SONG_CODECS
            .iter()
            .copied()
            .filter(|c| *c != SongCodec::Atmos || atmos_decrypt_ready)
            .collect();
    }
    let mut priority = vec![primary];
    for fallback in [SongCodec::AacWeb, SongCodec::AacHeWeb] {
        if !priority.contains(&fallback) {
            priority.push(fallback);
        }
    }
    priority
}

fn is_format_unavailable(err: &ApiError) -> bool {
    match err {
        ApiError::NotFound(msg) if msg.contains("format not available") => true,
        // Dual-key (FairPlay) and corrupt-decrypt failures must also fall
        // through the codec chain instead of leaving an unplayable file.
        ApiError::Invalid(msg)
            if msg.contains("requires native-lite")
                || msg.contains("requires wrapper-v2")
                || msg.contains("failed decode validation")
                || msg.contains("EC-3 decrypt verification failed") =>
        {
            true
        }
        _ => false,
    }
}

/// macOS native-lite backend for FairPlay-licensed (dual-key) HLS streams.
/// Preferred over wrapper-v2 when running: gives a verified AES-128-CBC
/// `(key, iv)` from the macOS host process, with no Docker or Linux VM.
async fn native_lite_from_settings() -> Option<Arc<NativeLiteClient>> {
    let cfg = settings::native_lite_config();
    if !cfg.is_ready() {
        return None;
    }
    NativeLiteClient::connect(&cfg.url)
        .await
        .map(Arc::new)
}

/// Optional wrapper-v2 service for FairPlay-licensed (dual-key) HLS streams.
/// Reads persisted `settings.json` first (with `AMDL_WRAPPER_*` env fallback)
/// so a `.app` launched from Finder/Dock uses the same configuration.
async fn wrapper_from_settings() -> Option<Arc<WrapperApi>> {
    let cfg = settings::wrapper_config();
    if !cfg.is_ready() {
        return None;
    }
    let base = cfg.url?;
    WrapperApi::create(&base, &cfg.decrypt_host, cfg.decrypt_port, None, None)
        .await
        .ok()
        .map(Arc::new)
}

/// Resolve the wrapper client, preferring explicit per-task options over
/// `settings.json`. An explicitly configured URL that fails to connect is a
/// hard error rather than a silent fallback.
async fn wrapper_from_options(
    options: &DownloadOptions,
) -> Result<Option<Arc<WrapperApi>>, String> {
    if let Some(url) = options.wrapper_url.as_deref() {
        let host = options
            .wrapper_decrypt_host
            .clone()
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let port = options.wrapper_decrypt_port.unwrap_or(10020);
        let api = WrapperApi::create(url, &host, port, None, None)
            .await
            .map_err(|err| format!("wrapper-v2 setup failed ({url}): {err}"))?;
        return Ok(Some(Arc::new(api)));
    }
    Ok(wrapper_from_settings().await)
}

/// Music-video codec fallback chain (gamdl parity): requested codec first,
/// then H.265, then H.264, de-duplicated.
fn music_video_codec_priority(primary: MusicVideoCodec) -> Vec<MusicVideoCodec> {
    let mut priority = vec![primary];
    for fallback in [MusicVideoCodec::H265, MusicVideoCodec::H264] {
        if !priority.contains(&fallback) {
            priority.push(fallback);
        }
    }
    priority
}

async fn download_track_with_retry(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    track: &TrackRef,
    options: &DownloadOptions,
    reporter: &TaskReporter,
) -> Result<Option<DownloadedSong>, ApiError> {
    let atmos_decrypt_ready =
        settings::native_lite_config().is_ready() || settings::wrapper_config().is_ready();
    let candidates: Vec<Option<TrackCodec>> = match track.kind {
        MediaKind::Song => {
            let priority = match options.song_codec_priority.as_ref() {
                Some(list) if !list.is_empty() => list.clone(),
                _ => song_codec_priority_for(options.codec_song, atmos_decrypt_ready),
            };
            priority
                .into_iter()
                .map(|c| Some(TrackCodec::Song(c)))
                .collect()
        }
        MediaKind::MusicVideo => {
            let priority = match options.music_video_codec_priority.as_ref() {
                Some(list) if !list.is_empty() => list.clone(),
                _ => music_video_codec_priority(options.codec_music_video),
            };
            priority
                .into_iter()
                .map(|c| Some(TrackCodec::MusicVideo(c)))
                .collect()
        }
        _ => vec![None],
    };
    let mut codec_index = 0usize;
    let mut attempt = 0u32;
    loop {
        if reporter.is_cancelled() {
            return Ok(None);
        }
        attempt += 1;
        let codec = candidates[codec_index];
        match download_track_once(api, ctx, track, options, reporter, codec).await {
            Ok(song) => return Ok(Some(song)),
            Err(err) => {
                if codec_index + 1 < candidates.len() && is_format_unavailable(&err) {
                    let reason = if err.to_string().contains("native-lite")
                        || err.to_string().contains("wrapper-v2")
                    {
                        "requires native-lite (macOS) or wrapper-v2 for FairPlay dual-key content"
                            .to_string()
                    } else if err.to_string().contains("decode validation") {
                        "decrypted audio failed integrity check".to_string()
                    } else {
                        describe_error(&err)
                    };
                    reporter.log(format!(
                        "codec {} unavailable for \"{}\" ({reason}), trying {}",
                        codec.unwrap().as_str(),
                        track.title(),
                        candidates[codec_index + 1].unwrap().as_str()
                    ));
                    codec_index += 1;
                    continue;
                }
                if attempt < MAX_ATTEMPTS && is_retryable(&err) && !reporter.is_cancelled() {
                    reporter.log(format!(
                        "Attempt {attempt}/{MAX_ATTEMPTS} failed for \"{}\": {}",
                        track.title(),
                        describe_error(&err)
                    ));
                    tokio::time::sleep(RETRY_DELAY).await;
                    continue;
                }
                return Err(err);
            }
        }
    }
}

/// Expand `urls` into the final ordered list before execution.
///
/// Mirrors the legacy Python behaviour in `core_downloader.py`:
/// - with `read_urls_as_txt`, each entry that points to an existing file is
///   replaced by that file's lines (missing paths stay as-is and are later
///   reported as unsupported URLs);
/// - entries are trimmed, empty entries dropped, and duplicates removed while
///   preserving first-seen order.
fn expand_urls(options: &DownloadOptions) -> Result<Vec<String>, String> {
    let mut raw: Vec<String> = Vec::new();
    for entry in &options.urls {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if options.read_urls_as_txt {
            let path = std::path::Path::new(trimmed);
            // Python uses `Path.exists()` and lets `read_text` fail on
            // directories/unreadable files, so match that exactly.
            if path.exists() {
                let text = std::fs::read_to_string(path).map_err(|err| {
                    format!("failed to read URL list {}: {err}", path.display())
                })?;
                raw.extend(text.lines().map(str::to_string));
                continue;
            }
        }
        raw.push(trimmed.to_string());
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for candidate in raw {
        let clean = candidate.trim();
        if !clean.is_empty() && seen.insert(clean.to_string()) {
            out.push(clean.to_string());
        }
    }
    Ok(out)
}

#[async_trait::async_trait]
impl DownloadExecutor for NativeExecutor {
    async fn execute(
        &self,
        mut options: DownloadOptions,
        reporter: TaskReporter,
    ) -> Result<(), String> {
        options.urls = expand_urls(&options)?;
        if options.urls.is_empty() {
            return Err("no URLs provided".into());
        }
        let cookies = PathBuf::from(options.cookies_path.trim());
        if options.cookies_path.trim().is_empty() || !cookies.is_file() {
            return Err(format!(
                "cookies.txt not found at {:?}; export cookies from music.apple.com first",
                cookies
            ));
        }

        reporter.log(format!(
            "native engine: {} URL(s), codec={}, music_video_codec={}",
            options.urls.len(),
            options.codec_song.as_str(),
            options.codec_music_video.as_str()
        ));
        preflight_output(&options, &reporter)?;

        let api = Arc::new(
            AppleMusicApi::create_from_netscape_cookies(
                &cookies,
                None,
                if options.language.is_empty() {
                    "en-US"
                } else {
                    &options.language
                },
            )
            .await
            .map_err(|e| format!("authentication failed: {e}"))?,
        );
        reporter.log(format!(
            "authenticated: storefront={} language={}",
            api.storefront, api.language
        ));

        let cdm = match options.wvd_path.as_deref().map(str::trim) {
            Some(path) if !path.is_empty() => {
                let cdm = WvdCdm::from_wvd_file(path).map_err(|e| e.to_string())?;
                reporter.log(format!("widevine device loaded: {path}"));
                Some(Arc::new(cdm) as Arc<WvdCdm>)
            }
            _ => {
                // Match gamdl: bundled Android Studio Virtual Device when no
                // user-supplied .wvd is configured.
                let cdm = WvdCdm::default_device().map_err(|e| e.to_string())?;
                reporter.log("no wvd_path configured: using bundled Widevine test device");
                Some(Arc::new(cdm) as Arc<WvdCdm>)
            }
        };
        let native = native_lite_from_settings().await;
        if native.is_some() {
            reporter.log("macOS native-lite ready: FairPlay dual-key streams enabled natively");
        }
        let wrapper = if native.is_none() || options.use_wrapper || options.wrapper_url.is_some() {
            let w = wrapper_from_options(&options).await?;
            if w.is_some() {
                reporter.log("wrapper-v2 configured: FairPlay dual-key streams enabled");
            }
            w
        } else {
            None
        };
        if options.use_wrapper && wrapper.is_none() {
            return Err(
                "wrapper requested (use_wrapper / --use-wrapper) but no wrapper_url is configured; \
                 pass --wrapper-url or set wrapper_url in settings.json"
                    .into(),
            );
        }
        let options = Arc::new(options);

        let mut downloaded = 0usize;
        let mut failed = 0usize;
        let mut outer_done = 0u64;
        let mut outer_total = 0u64;
        let concurrency = (options.max_concurrent_downloads as usize).clamp(1, 16);

        for url in &options.urls {
            if reporter.is_cancelled() {
                reporter.log("task cancelled");
                break;
            }
            let Some(info) = collection::parse_url(url) else {
                reporter.log(format!("unsupported or unrecognised URL: {url}"));
                reporter.add_error();
                failed += 1;
                continue;
            };

            let log_reporter = reporter.clone();
            let log = move |message: String| log_reporter.log(message);
            let parse_reporter = reporter.clone();
            let progress = move |snapshot: serde_json::Value| {
                parse_reporter.parsing(Some(snapshot));
            };
            let resolved = collection::resolve_tracks_with(
                &api,
                &info,
                &log,
                Some(&progress),
                options.artist_auto_select,
            )
            .await;
            // Clear the parse-progress snapshot as soon as resolution ends
            // (success or failure) so the UI switches back to download progress.
            reporter.parsing(None);
            let tracks = match resolved {
                Ok(tracks) => tracks,
                Err(err) => {
                    reporter.add_error();
                    reporter.log(format!("failed to resolve {url}: {}", describe_error(&err)));
                    failed += 1;
                    continue;
                }
            };
            if tracks.is_empty() {
                reporter.log(format!("no tracks found for {url}"));
                continue;
            }

            let track_total = tracks.len() as u64;
            outer_total += track_total;
            reporter.log(format!(
                "resolved {} ({}) -> {} item(s), concurrency={concurrency}",
                info.kind.as_str(),
                url,
                tracks.len()
            ));

            let batch_done = Arc::new(AtomicU64::new(0));
            let batch_downloaded = Arc::new(AtomicUsize::new(0));
            let batch_failed = Arc::new(AtomicUsize::new(0));
            let playlist_entries: Arc<Mutex<Vec<(u32, PathBuf)>>> =
                Arc::new(Mutex::new(Vec::new()));
            let downloaded_files: Arc<Mutex<Vec<PathBuf>>> =
                Arc::new(Mutex::new(Vec::new()));
            let playlist_tags: Option<PlaylistTags> =
                tracks.iter().find_map(|track| track.playlist.clone());

            let tasks: Vec<_> = tracks
                .into_iter()
                .enumerate()
                .map(|(index, track)| {
                    let api = Arc::clone(&api);
                    let cdm = cdm.clone();
                    let wrapper = wrapper.clone();
                    let native = native.clone();
                    let options = Arc::clone(&options);
                    let reporter = reporter.clone();
                    let batch_done = Arc::clone(&batch_done);
                    let batch_downloaded = Arc::clone(&batch_downloaded);
                    let batch_failed = Arc::clone(&batch_failed);
                    let playlist_entries = Arc::clone(&playlist_entries);
                    let downloaded_files = Arc::clone(&downloaded_files);
                    async move {
                        if reporter.is_cancelled() {
                            return;
                        }
                        let ctx = DownloadContext {
                            cdm: cdm.as_ref().map(|c| c.clone() as Arc<dyn WidevineCdm>),
                            wrapper: wrapper.clone(),
                            native: native.clone(),
                        };
                        let title = track.title();
                        reporter.log(format!(
                            "downloading {}/{}: {title} ({})",
                            index + 1,
                            track_total,
                            track.id
                        ));
                        let result =
                            download_track_with_retry(&api, &ctx, &track, &options, &reporter)
                                .await;
                        let done = batch_done.fetch_add(1, Ordering::SeqCst) + 1;
                        reporter.progress(outer_done + done, outer_total);
                        match result {
                            Ok(Some(song)) => {
                                batch_downloaded.fetch_add(1, Ordering::SeqCst);
                                let status = if song.lyrics_only {
                                    "lyrics saved"
                                } else if song.skipped_existing {
                                    "skipped (exists)"
                                } else {
                                    "done"
                                };
                                reporter.log(format!(
                                    "{status}: {} - {} [{}] {} bytes -> {}",
                                    song.meta.artist,
                                    song.meta.title,
                                    song.codec,
                                    song.bytes,
                                    song.path.display()
                                ));
                                if !song.lyrics_only {
                                    if let Ok(mut files) = downloaded_files.lock() {
                                        files.push(song.path.clone());
                                    }
                                }
                                if let Some(playlist_tags) = track.playlist.as_ref() {
                                    if options.save_playlist && !song.lyrics_only {
                                        if let Ok(mut entries) = playlist_entries.lock() {
                                            entries.push((playlist_tags.track, song.path.clone()));
                                        }
                                    }
                                }
                                reporter.item_progress(serde_json::json!({
                                    "media_id": track.id,
                                    "title": song.meta.title,
                                    "artist": song.meta.artist,
                                    "album": song.meta.album,
                                    "path": song.path.to_string_lossy(),
                                    "bytes": song.bytes,
                                    "segments": song.segments,
                                    "percent": 100.0,
                                    "downloaded_bytes": song.bytes,
                                    "total_bytes": song.bytes,
                                    "skipped_existing": song.skipped_existing,
                                    "lyrics_only": song.lyrics_only,
                                }));
                            }
                            Ok(None) => {}
                            Err(err) => {
                                batch_failed.fetch_add(1, Ordering::SeqCst);
                                reporter.add_error();
                                reporter.log(format!(
                                    "failed: {} ({}): {}",
                                    title,
                                    track.id,
                                    describe_error(&err)
                                ));
                            }
                        }
                    }
                })
                .collect();
            let mut results = futures_util::stream::iter(tasks).buffer_unordered(concurrency);
            while results.next().await.is_some() {}

            outer_done += batch_done.load(Ordering::SeqCst);
            downloaded += batch_downloaded.load(Ordering::SeqCst);
            failed += batch_failed.load(Ordering::SeqCst);

            // ── format conversion ──────────────────────────────
            let files = downloaded_files
                .lock()
                .map(|guard| guard.clone())
                .unwrap_or_default();
            let wants_conversion = !options.synced_lyrics_only
                && (options.audio_format.is_some() || options.video_format.is_some());
            if wants_conversion && !files.is_empty() && !reporter.is_cancelled() {
                let ffmpeg = converter::resolve_safe_ffmpeg(Some(options.ffmpeg_path.as_str()));
                if ffmpeg.is_none() {
                    reporter.log(
                        "    Error: FFmpeg not available or disallowed; conversion skipped",
                    );
                    failed += files.len();
                } else {
                    reporter.log("Converting…");
                    let log_reporter = reporter.clone();
                    let log = move |message: String| log_reporter.log(message);
                    let cancel_reporter = reporter.clone();
                    let cancel: &converter::CancelFn<'_> =
                        &move || cancel_reporter.is_cancelled();
                    let outcome = converter::convert_file_list(
                        &files,
                        options.audio_format.as_deref(),
                        options.video_format.as_deref(),
                        ffmpeg.as_deref(),
                        &log,
                        cancel,
                    )
                    .await;
                    if !reporter.is_cancelled() {
                        failed += outcome.failed.len();
                        let replacements: HashMap<PathBuf, PathBuf> =
                            outcome.replacements.into_iter().collect();
                        if let Ok(mut entries) = playlist_entries.lock() {
                            for (_, path) in entries.iter_mut() {
                                if let Some(new_path) = replacements.get(path) {
                                    *path = new_path.clone();
                                }
                            }
                        }
                    }
                }
            }

            if options.save_playlist && !reporter.is_cancelled() {
                if let Some(tags) = playlist_tags.as_ref() {
                    let entries = playlist_entries
                        .lock()
                        .map(|guard| guard.clone())
                        .unwrap_or_default();
                    if !entries.is_empty() {
                        let playlist_path = crate::template::playlist_file_path(
                            &options.output_root(),
                            tags,
                            &options,
                        );
                        match playlist::write_playlist_file(&playlist_path, &entries).await {
                            Ok(()) => reporter.log(format!(
                                "playlist file updated: {} ({} entries)",
                                playlist_path.display(),
                                entries.len()
                            )),
                            Err(err) => reporter.log(format!(
                                "failed to write playlist file {}: {}",
                                playlist_path.display(),
                                describe_error(&err)
                            )),
                        }
                    }
                }
            }
        }

        if failed > 0 {
            return Err(format!("{failed} item(s) failed (downloaded {downloaded})"));
        }
        reporter.log(format!("finished: {downloaded} item(s) downloaded"));
        Ok(())
    }
}

fn describe_error(err: &ApiError) -> String {
    err.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_key_and_decode_failures_trigger_codec_fallback() {
        assert!(is_format_unavailable(&ApiError::Invalid(
            "format requires wrapper-v2 for FairPlay content key (dual-key stream)".into()
        )));
        assert!(is_format_unavailable(&ApiError::Invalid(
            "format requires native-lite or wrapper-v2 for FairPlay content key (dual-key stream)".into()
        )));
        assert!(is_format_unavailable(&ApiError::Invalid(
            "downloaded audio failed decode validation: error decoding audio block".into()
        )));
        assert!(is_format_unavailable(&ApiError::NotFound(
            "format not available for codec atmos".into()
        )));
        assert!(!is_format_unavailable(&ApiError::Invalid(
            "cookies.txt not found".into()
        )));
    }

    #[test]
    fn parses_bare_song_id() {
        assert_eq!(parse_song_id("535824738"), Some("535824738".into()));
        assert_eq!(parse_song_id("  535824738 "), Some("535824738".into()));
    }

    #[test]
    fn parses_song_url() {
        assert_eq!(
            parse_song_id("https://music.apple.com/cn/song/%E6%99%B4%E5%A4%A9/535824738"),
            Some("535824738".into())
        );
        assert_eq!(
            parse_song_id("https://music.apple.com/us/song/sunny-day/535824738?l=en"),
            Some("535824738".into())
        );
    }

    #[test]
    fn prefers_song_id_from_query_in_album_url() {
        assert_eq!(
            parse_song_id("https://music.apple.com/cn/album/album-name/535825000?i=535824738"),
            Some("535824738".into())
        );
    }

    #[test]
    fn rejects_album_and_playlist_urls() {
        assert_eq!(
            parse_song_id("https://music.apple.com/cn/album/535825000"),
            None
        );
        assert_eq!(
            parse_song_id("https://music.apple.com/cn/playlist/pl.123"),
            None
        );
        assert_eq!(parse_song_id(""), None);
        assert_eq!(parse_song_id("not a url"), None);
    }

    #[test]
    fn retries_only_transient_errors() {
        assert!(is_retryable(&ApiError::Response("timeout".into())));
        assert!(is_retryable(&ApiError::Status {
            status: 503,
            message: String::new()
        }));
        assert!(is_retryable(&ApiError::Status {
            status: 429,
            message: String::new()
        }));
        assert!(!is_retryable(&ApiError::Status {
            status: 404,
            message: String::new()
        }));
        assert!(!is_retryable(&ApiError::Invalid("config".into())));
        assert!(!is_retryable(&ApiError::NotFound("x".into())));
        // EROFS / EACCES / ENOENT are filesystem failures that will not heal.
        for code in [1, 2, 13, 20, 21, 28, 30] {
            assert!(
                !is_retryable(&ApiError::Io(std::io::Error::from_raw_os_error(code))),
                "errno {code} must not be retried"
            );
        }
        assert!(is_retryable(&ApiError::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timeout"
        ))));
    }

    #[test]
    fn song_codec_priority_matches_python_fallback() {
        assert_eq!(
            song_codec_priority_for(SongCodec::Atmos, true),
            vec![SongCodec::Atmos, SongCodec::AacWeb, SongCodec::AacHeWeb]
        );
        assert_eq!(
            song_codec_priority_for(SongCodec::AacWeb, true),
            vec![SongCodec::AacWeb, SongCodec::AacHeWeb]
        );
        assert_eq!(
            song_codec_priority_for(SongCodec::Alac, true),
            vec![SongCodec::Alac, SongCodec::AacWeb, SongCodec::AacHeWeb]
        );
    }

    #[test]
    fn auto_quality_prefers_apples_highest_available_tier() {
        assert_eq!(
            song_codec_priority_for(SongCodec::Ask, true),
            vec![
                SongCodec::Atmos,
                SongCodec::Alac,
                SongCodec::AacWeb,
                SongCodec::Aac,
                SongCodec::AacHeWeb,
                SongCodec::AacHe,
            ]
        );
        assert_eq!(
            song_codec_priority_for(SongCodec::Ask, false),
            vec![
                SongCodec::Alac,
                SongCodec::AacWeb,
                SongCodec::Aac,
                SongCodec::AacHeWeb,
                SongCodec::AacHe,
            ]
        );
    }

    #[test]
    fn music_video_codec_priority_matches_python_fallback() {
        assert_eq!(
            music_video_codec_priority(MusicVideoCodec::H265),
            vec![MusicVideoCodec::H265, MusicVideoCodec::H264]
        );
        assert_eq!(
            music_video_codec_priority(MusicVideoCodec::H264),
            vec![MusicVideoCodec::H264, MusicVideoCodec::H265]
        );
        let track = TrackCodec::MusicVideo(MusicVideoCodec::H265);
        assert_eq!(track.as_str(), "h265");
    }

    #[test]
    fn preflight_reports_writable_directory_and_rejects_read_only_absolute_path() {
        let dir = std::env::temp_dir().join(format!("amdl-preflight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opts = DownloadOptions {
            output_path: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        let reporter = TaskReporter::detached("preflight-ok");
        assert_eq!(preflight_output(&opts, &reporter).unwrap(), dir);
        assert!(reporter
            .logs()
            .iter()
            .any(|line| line.starts_with("output directory: ")));
        let _ = std::fs::remove_dir_all(&dir);

        #[cfg(unix)]
        {
            let bad = DownloadOptions {
                output_path: "/amdl-readonly-probe-should-not-exist".into(),
                ..Default::default()
            };
            let err = preflight_output(&bad, &TaskReporter::detached("preflight-bad"))
                .unwrap_err();
            assert!(err.contains("not writable"), "{err}");
            assert!(err.contains("output_path"), "{err}");
        }
    }

    #[tokio::test]
    async fn execute_without_cookies_fails_fast() {
        let opts = DownloadOptions {
            urls: vec!["535824738".into()],
            cookies_path: "/nonexistent/cookies.txt".into(),
            ..Default::default()
        };
        let reporter = TaskReporter::detached("t1");
        let err = NativeExecutor.execute(opts, reporter).await.unwrap_err();
        assert!(err.contains("cookies.txt not found"), "{err}");
    }

    #[tokio::test]
    async fn execute_without_urls_fails() {
        let reporter = TaskReporter::detached("t2");
        let err = NativeExecutor
            .execute(DownloadOptions::default(), reporter)
            .await
            .unwrap_err();
        assert!(err.contains("no URLs"));
    }

    #[test]
    fn expand_urls_dedupes_trims_and_keeps_order() {
        let opts = DownloadOptions {
            urls: vec![
                "  535824738 ".into(),
                "".into(),
                "535824738".into(),
                "https://music.apple.com/cn/song/a/1".into(),
            ],
            ..Default::default()
        };
        let urls = expand_urls(&opts).unwrap();
        assert_eq!(
            urls,
            vec!["535824738", "https://music.apple.com/cn/song/a/1"]
        );
    }

    #[test]
    fn expand_urls_reads_txt_files_and_keeps_missing_paths_as_urls() {
        let dir = std::env::temp_dir().join(format!("amdl-urls-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join("urls.txt");
        std::fs::write(
            &list,
            "535824738\n\n  https://music.apple.com/cn/album/1  \n535824738\n",
        )
        .unwrap();

        let opts = DownloadOptions {
            read_urls_as_txt: true,
            urls: vec![
                list.to_string_lossy().to_string(),
                "https://music.apple.com/cn/song/2".into(),
                "/definitely/missing/list.txt".into(),
            ],
            ..Default::default()
        };
        let urls = expand_urls(&opts).unwrap();
        assert_eq!(
            urls,
            vec![
                "535824738",
                "https://music.apple.com/cn/album/1",
                "https://music.apple.com/cn/song/2",
                "/definitely/missing/list.txt",
            ]
        );

        // With the flag off, the txt path itself is kept as an entry.
        let opts = DownloadOptions {
            read_urls_as_txt: false,
            urls: vec![list.to_string_lossy().to_string()],
            ..Default::default()
        };
        assert_eq!(expand_urls(&opts).unwrap(), vec![list.to_string_lossy()]);

        // An existing but unreadable entry (a directory) is a hard error.
        let opts = DownloadOptions {
            read_urls_as_txt: true,
            urls: vec![dir.to_string_lossy().to_string()],
            ..Default::default()
        };
        let err = expand_urls(&opts).unwrap_err();
        assert!(err.contains("failed to read URL list"), "{err}");
        assert!(err.contains(&dir.to_string_lossy().to_string()), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
