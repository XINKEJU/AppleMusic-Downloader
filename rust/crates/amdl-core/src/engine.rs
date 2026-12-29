//! Native download engine: implements [`DownloadExecutor`] on top of
//! [`crate::download::download_song`] / [`crate::download::download_music_video`]
//! and [`crate::collection`] for albums, playlists and music videos.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;

use crate::apple_music::AppleMusicApi;
use crate::collection::{self, MediaKind, TrackRef};
use crate::download::{
    download_music_video, download_song, DownloadContext, DownloadProgress, DownloadRequest,
    DownloadedSong, MusicVideoRequest,
};
use crate::error::ApiError;
use crate::interface::WidevineCdm;
use crate::options::DownloadOptions;
use crate::playlist;
use crate::task::{DownloadExecutor, TaskReporter};
use crate::template::PlaylistTags;
use crate::widevine_cdm::WvdCdm;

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

/// Whether a failed attempt is worth retrying (transient network/server
/// errors). Configuration and payload errors fail immediately.
fn is_retryable(err: &ApiError) -> bool {
    match err {
        ApiError::Http(_) | ApiError::Io(_) | ApiError::Response(_) => true,
        ApiError::Status { status, .. } => *status == 429 || *status >= 500,
        _ => false,
    }
}

async fn download_track_once(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    track: &TrackRef,
    options: &DownloadOptions,
    reporter: &TaskReporter,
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
            let request = DownloadRequest {
                codec: options.codec_song,
                options,
                is_library: track.is_library,
                playlist: track.playlist.as_ref(),
            };
            download_song(api, ctx, &track.id, &request, progress_cb).await
        }
        MediaKind::MusicVideo => {
            let request = MusicVideoRequest {
                codec: options.codec_music_video,
                options,
                is_library: track.is_library,
                playlist: track.playlist.as_ref(),
            };
            download_music_video(api, ctx, &track.id, &request, progress_cb).await
        }
        other => Err(ApiError::Invalid(format!(
            "unsupported track kind: {}",
            other.as_str()
        ))),
    }
}

async fn download_track_with_retry(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    track: &TrackRef,
    options: &DownloadOptions,
    reporter: &TaskReporter,
) -> Result<Option<DownloadedSong>, ApiError> {
    let mut attempt = 0u32;
    loop {
        if reporter.is_cancelled() {
            return Ok(None);
        }
        attempt += 1;
        match download_track_once(api, ctx, track, options, reporter).await {
            Ok(song) => return Ok(Some(song)),
            Err(err) => {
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

#[async_trait::async_trait]
impl DownloadExecutor for NativeExecutor {
    async fn execute(
        &self,
        options: DownloadOptions,
        reporter: TaskReporter,
    ) -> Result<(), String> {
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
                reporter.log("no wvd_path configured: only DRM-free streams can be downloaded");
                None
            }
        };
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
            let tracks = match collection::resolve_tracks(&api, &info, &log).await {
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
            let playlist_tags: Option<PlaylistTags> =
                tracks.iter().find_map(|track| track.playlist.clone());

            let tasks: Vec<_> = tracks
                .into_iter()
                .enumerate()
                .map(|(index, track)| {
                    let api = Arc::clone(&api);
                    let cdm = cdm.clone();
                    let options = Arc::clone(&options);
                    let reporter = reporter.clone();
                    let batch_done = Arc::clone(&batch_done);
                    let batch_downloaded = Arc::clone(&batch_downloaded);
                    let batch_failed = Arc::clone(&batch_failed);
                    let playlist_entries = Arc::clone(&playlist_entries);
                    async move {
                        if reporter.is_cancelled() {
                            return;
                        }
                        let ctx = DownloadContext {
                            cdm: cdm.as_ref().map(|c| c.clone() as Arc<dyn WidevineCdm>),
                            wrapper: None,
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

            if options.save_playlist && !reporter.is_cancelled() {
                if let Some(tags) = playlist_tags.as_ref() {
                    let entries = playlist_entries
                        .lock()
                        .map(|guard| guard.clone())
                        .unwrap_or_default();
                    if !entries.is_empty() {
                        let playlist_path = crate::template::playlist_file_path(
                            Path::new(&options.output_path),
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
}
