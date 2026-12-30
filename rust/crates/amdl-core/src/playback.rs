//! Full-length playback cache.
//!
//! The in-app player can play a 30-second unencrypted preview immediately, but
//! a full track lives behind DRM. This module reuses the existing download
//! pipeline (HLS stream selection + Widevine decrypt + mux) to stage one
//! decrypted audio file per catalog song under `data_dir/playback-cache`, so
//! the player can stream it from disk with HTTP Range support afterwards.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::apple_music::AppleMusicApi;
use crate::download::{download_song, DownloadContext, DownloadRequest, DownloadedSong};
use crate::enums::SongCodec;
use crate::error::ApiError;
use crate::interface::WidevineCdm;
use crate::options::DownloadOptions;
use crate::paths;
use crate::settings;
use crate::widevine_cdm::WvdCdm;

/// Sub-directory of the data directory holding prepared playback audio.
pub const PLAYBACK_CACHE_DIR: &str = "playback-cache";
/// Extensions the muxer may emit, in lookup order.
const AUDIO_EXTENSIONS: [&str; 3] = ["m4a", "mp4", "aac"];

/// Serializes preparation so repeated clicks (or two windows) never download
/// and decrypt the same song concurrently.
static PREPARE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether `id` is a catalog song id usable as a cache key and in a URL path
/// (`1..=32` ASCII digits, same rules as the lyrics endpoint).
pub fn valid_playback_id(id: &str) -> bool {
  !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Cache directory for prepared playback files.
pub fn cache_dir() -> PathBuf {
  paths::data_dir().join(PLAYBACK_CACHE_DIR)
}

/// Look up an already prepared audio file for `id` (`None` when absent/empty).
pub fn cached_audio(id: &str) -> Option<PathBuf> {
  cached_in(&cache_dir(), id)
}

fn cached_in(dir: &Path, id: &str) -> Option<PathBuf> {
  if !valid_playback_id(id) {
    return None;
  }
  for ext in AUDIO_EXTENSIONS {
    let path = dir.join(format!("{id}.{ext}"));
    if let Ok(meta) = std::fs::metadata(&path) {
      if meta.is_file() && meta.len() > 0 {
        return Some(path);
      }
    }
  }
  None
}

/// Remove every cached playback file (and stray work directories).
/// Returns the number of removed entries.
pub fn clear_cache() -> u32 {
  clear_dir(&cache_dir())
}

fn clear_dir(dir: &Path) -> u32 {
  let mut count = 0;
  if let Ok(entries) = std::fs::read_dir(dir) {
    for entry in entries.flatten() {
      let path = entry.path();
      let ok = if path.is_dir() {
        std::fs::remove_dir_all(&path).is_ok()
      } else {
        std::fs::remove_file(&path).is_ok()
      };
      if ok {
        count += 1;
      }
    }
  }
  count
}

/// Ensure a decrypted, full-length audio file exists for `song_id`.
///
/// Returns the on-disk path and whether it was already cached. The first call
/// performs a full download + decrypt (several seconds); later calls are
/// instant until [`clear_cache`] runs.
pub async fn prepare_song_audio(song_id: &str) -> Result<(PathBuf, bool), ApiError> {
  prepare_with(song_id, None).await
}

/// Like [`prepare_song_audio`], but reuses a caller-provided authenticated
/// client (e.g. the server's cached catalog client) so the developer-token
/// scrape is not repeated on every song.
pub async fn prepare_song_audio_with_api(
  song_id: &str,
  api: &AppleMusicApi,
) -> Result<(PathBuf, bool), ApiError> {
  prepare_with(song_id, Some(api)).await
}

async fn prepare_with(
  song_id: &str,
  api: Option<&AppleMusicApi>,
) -> Result<(PathBuf, bool), ApiError> {
  if !valid_playback_id(song_id) {
    return Err(ApiError::Invalid(format!(
      "invalid playback song id: {song_id:?}"
    )));
  }
  let dir = cache_dir();
  if let Some(path) = cached_in(&dir, song_id) {
    return Ok((path, true));
  }
  let _guard = PREPARE_LOCK.lock().await;
  if let Some(path) = cached_in(&dir, song_id) {
    return Ok((path, true));
  }
  let path = stage_song(&dir, song_id, api).await?;
  Ok((path, false))
}

/// Download + decrypt one song into a private work directory, then move only
/// the audio file to `dir/<song_id>.<ext>`.
async fn stage_song(
  dir: &Path,
  song_id: &str,
  provided_api: Option<&AppleMusicApi>,
) -> Result<PathBuf, ApiError> {
  tokio::fs::create_dir_all(dir).await?;
  let work = dir.join(format!(".work-{song_id}-{}", uuid::Uuid::new_v4()));
  tokio::fs::create_dir_all(&work).await?;
  let outcome = stage_song_inner(&work, dir, song_id, provided_api).await;
  let _ = tokio::fs::remove_dir_all(&work).await;
  outcome
}

async fn stage_song_inner(
  work: &Path,
  dir: &Path,
  song_id: &str,
  provided_api: Option<&AppleMusicApi>,
) -> Result<PathBuf, ApiError> {
  let mut options: DownloadOptions = serde_json::from_value(settings::load()).unwrap_or_default();
  options.normalise();
  let cookies = PathBuf::from(options.cookies_path.trim());
  if provided_api.is_none() && (options.cookies_path.trim().is_empty() || !cookies.is_file()) {
    return Err(ApiError::Invalid(
      "cookies.txt not found; sign in to Apple Music to play full tracks".into(),
    ));
  }
  // Playback cache is self-managed: audio only, no sidecar lyrics/cover and no
  // user-template nesting inside the work directory.
  options.urls = vec![song_id.to_string()];
  options.output_path = work.to_string_lossy().into_owned();
  options.overwrite = true;
  options.save_cover = false;
  options.save_playlist = false;
  options.no_synced_lyrics = true;
  options.synced_lyrics_only = false;
  options.audio_format = None;
  options.video_format = None;

  let language = if options.language.is_empty() {
    "en-US".to_string()
  } else {
    options.language.clone()
  };
  let owned_api = if provided_api.is_none() {
    Some(AppleMusicApi::create_from_netscape_cookies(&cookies, None, &language).await?)
  } else {
    None
  };
  let api = provided_api
    .or(owned_api.as_ref())
    .ok_or_else(|| ApiError::Invalid("no API client available".into()))?;
  let cdm: Option<Arc<dyn WidevineCdm>> = match options.wvd_path.as_deref().map(str::trim) {
    Some(path) if !path.is_empty() => {
      Some(Arc::new(WvdCdm::from_wvd_file(path)?) as Arc<dyn WidevineCdm>)
    }
    _ => Some(Arc::new(WvdCdm::default_device()?) as Arc<dyn WidevineCdm>),
  };
  let ctx = DownloadContext {
    cdm,
    ..Default::default()
  };

  // Playback always uses web AAC regardless of the configured download codec:
  // an Atmos/ALAC master is several times larger, slower to decrypt and may
  // not decode in the webview's <audio> element. AAC is compact (~9 MB for a
  // 4-5 minute song) and universally supported; downloads still honour the
  // user's codec choice.
  let mut tried: Vec<SongCodec> = Vec::new();
  let mut failed: Option<ApiError> = None;
  let mut song: Option<DownloadedSong> = None;
  for codec in [SongCodec::AacWeb, SongCodec::AacHeWeb] {
    if tried.contains(&codec) {
      continue;
    }
    tried.push(codec);
    let request = DownloadRequest {
      codec,
      options: &options,
      is_library: false,
      playlist: None,
    };
    match download_song_with_retry(&api, &ctx, song_id, &request).await {
      Ok(done) => {
        song = Some(done);
        break;
      }
      Err(err)
        if matches!(&err, ApiError::NotFound(msg) if msg.contains("format not available")) =>
      {
        failed = Some(err);
      }
      Err(err) => {
        failed = Some(err);
        break;
      }
    }
  }
  let Some(song) = song else {
    return Err(failed.unwrap_or_else(|| ApiError::Invalid("playback preparation failed".into())));
  };

  let ext = song
    .path
    .extension()
    .and_then(|e| e.to_str())
    .map(str::to_ascii_lowercase)
    .filter(|e| !e.is_empty())
    .unwrap_or_else(|| "m4a".into());
  let target = dir.join(format!("{song_id}.{ext}"));
  if tokio::fs::rename(&song.path, &target).await.is_err() {
    tokio::fs::copy(&song.path, &target).await?;
    let _ = tokio::fs::remove_file(&song.path).await;
  }
  Ok(target)
}

/// Transient network / upstream failures are worth one retry (mirrors the
/// download engine's retry policy without the 3-attempt backoff, which would
/// make an interactive "play" feel hung).
fn is_retryable(err: &ApiError) -> bool {
  match err {
    ApiError::Http(_) | ApiError::Response(_) => true,
    ApiError::Status { status, .. } => *status == 429 || *status >= 500,
    _ => false,
  }
}

async fn download_song_with_retry(
  api: &AppleMusicApi,
  ctx: &DownloadContext,
  song_id: &str,
  request: &DownloadRequest<'_>,
) -> Result<DownloadedSong, ApiError> {
  let mut last: Option<ApiError> = None;
  for attempt in 0..2 {
    match download_song(api, ctx, song_id, request, |_| {}).await {
      Ok(done) => return Ok(done),
      Err(err) if attempt == 0 && is_retryable(&err) => {
        tracing::warn!("playback prepare attempt failed ({}), retrying", err);
        last = Some(err);
        tokio::time::sleep(Duration::from_secs(1)).await;
      }
      Err(err) => return Err(err),
    }
  }
  Err(last.unwrap_or_else(|| ApiError::Invalid("playback preparation failed".into())))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("amdl-playback-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
  }

  #[test]
  fn validates_catalog_song_ids() {
    assert!(valid_playback_id("535824738"));
    assert!(valid_playback_id("01234567890123456789012345678901"));
    assert!(!valid_playback_id(""));
    assert!(!valid_playback_id("i.abc123"));
    assert!(!valid_playback_id("../etc/passwd"));
    assert!(!valid_playback_id("123456789012345678901234567890123"));
    assert!(!valid_playback_id("535824738?x=1"));
  }

  #[test]
  fn cached_in_finds_audio_and_skips_empty_files() {
    let dir = temp_dir("cached");
    let id = "535824738";
    assert!(cached_in(&dir, id).is_none());

    // Empty placeholder must not count as prepared.
    std::fs::write(dir.join(format!("{id}.m4a")), b"").unwrap();
    assert!(cached_in(&dir, id).is_none());

    std::fs::write(dir.join(format!("{id}.m4a")), b"audio-bytes").unwrap();
    assert_eq!(cached_in(&dir, id), Some(dir.join(format!("{id}.m4a"))));

    // Invalid ids never touch the filesystem (no path traversal).
    assert!(cached_in(&dir, "../x").is_none());
    assert!(cached_in(&dir, "i.abc").is_none());
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn clear_dir_removes_files_and_work_directories() {
    let dir = temp_dir("clear");
    std::fs::write(dir.join("1.m4a"), b"a").unwrap();
    std::fs::create_dir_all(dir.join(".work-2-x")).unwrap();
    std::fs::write(dir.join(".work-2-x").join("t.part"), b"a").unwrap();
    assert_eq!(clear_dir(&dir), 2);
    assert_eq!(clear_dir(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[tokio::test]
  async fn prepare_rejects_invalid_id_before_touching_disk() {
    let err = prepare_song_audio("not-a-song").await.unwrap_err();
    assert!(matches!(err, ApiError::Invalid(_)));
  }
}
