//! Native download engine: implements [`DownloadExecutor`] on top of
//! [`crate::download::download_song`].
//!
//! Current scope (M3): single-song URLs / catalog song ids. Album, playlist
//! and music-video URLs are recognised but reported as unsupported until the
//! collection layer lands in M4.

use std::path::{Path, PathBuf};

use url::Url;

use crate::apple_music::AppleMusicApi;
use crate::download::{download_song, DownloadContext};
use crate::error::ApiError;
use crate::interface::WidevineCdm;
use crate::options::DownloadOptions;
use crate::task::{DownloadExecutor, TaskReporter};
use crate::widevine_cdm::WvdCdm;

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
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(trimmed.to_string());
    }
    let url = Url::parse(trimmed).ok()?;
    if let Some((_, value)) = url.query_pairs().find(|(k, _)| k == "i") {
        if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) {
            return Some(value.to_string());
        }
    }
    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.collect())
        .unwrap_or_default();
    // .../{type}/{slug}/{id}
    let is_song_path = segments
        .iter()
        .any(|s| matches!(*s, "song" | "songs" | "music-video" | "music-videos"));
    if !is_song_path {
        return None;
    }
    segments
        .last()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .map(|s| s.to_string())
}

fn build_context<'a>(cdm: Option<&'a WvdCdm>) -> DownloadContext<'a> {
    DownloadContext {
        cdm: cdm.map(|c| c as &dyn WidevineCdm),
        wrapper: None,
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
            "native engine: {} URL(s), codec={}",
            options.urls.len(),
            options.codec_song.as_str()
        ));

        let api = AppleMusicApi::create_from_netscape_cookies(
            &cookies,
            None,
            if options.language.is_empty() {
                "en-US"
            } else {
                &options.language
            },
        )
        .await
        .map_err(|e| format!("authentication failed: {e}"))?;
        reporter.log(format!(
            "authenticated: storefront={} language={}",
            api.storefront, api.language
        ));

        let cdm = match options.wvd_path.as_deref().map(str::trim) {
            Some(path) if !path.is_empty() => {
                let cdm = WvdCdm::from_wvd_file(path).map_err(|e| e.to_string())?;
                reporter.log(format!("widevine device loaded: {path}"));
                Some(cdm)
            }
            _ => {
                reporter.log("no wvd_path configured: only DRM-free streams can be downloaded");
                None
            }
        };
        let ctx = build_context(cdm.as_ref());

        let output_dir = Path::new(&options.output_path);
        let mut downloaded = 0usize;
        let mut failed = 0usize;

        for url in &options.urls {
            if reporter.is_cancelled() {
                reporter.log("task cancelled");
                break;
            }
            let Some(song_id) = parse_song_id(url) else {
                reporter.log(format!(
                    "unsupported or unrecognised URL (only single songs are supported): {url}"
                ));
                reporter.add_error();
                failed += 1;
                continue;
            };
            reporter.log(format!("downloading song {song_id} ({url})"));
            let progress_reporter = reporter.clone();
            let result = download_song(
                &api,
                &ctx,
                &song_id,
                options.codec_song,
                output_dir,
                move |done, total| {
                    progress_reporter.progress(done, total);
                },
            )
            .await;
            match result {
                Ok(song) => {
                    downloaded += 1;
                    reporter.log(format!(
                        "done: {} - {} [{}] {} bytes -> {}",
                        song.meta.artist,
                        song.meta.title,
                        song.codec,
                        song.bytes,
                        song.path.display()
                    ));
                    reporter.item_progress(serde_json::json!({
                        "media_id": song_id,
                        "title": song.meta.title,
                        "artist": song.meta.artist,
                        "album": song.meta.album,
                        "path": song.path.to_string_lossy(),
                        "bytes": song.bytes,
                        "segments": song.segments,
                    }));
                }
                Err(e) => {
                    failed += 1;
                    reporter.add_error();
                    reporter.log(format!("failed: {song_id}: {}", describe_error(&e)));
                }
            }
        }

        if failed > 0 {
            return Err(format!(
                "{failed} of {} item(s) failed (downloaded {downloaded})",
                options.urls.len()
            ));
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
