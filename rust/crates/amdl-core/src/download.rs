//! End-to-end single-song download pipeline (M3).
//!
//! Flow: metadata -> tags/lyrics/cover -> stream selection -> HLS download ->
//! decrypt & mux -> tag the MP4 -> write sidecar lyrics/cover files. Mirrors
//! gamdl's `AppleMusicSongDownloader` + `AppleMusicDownloader`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::cover;
use crate::duration::{self, DurationVerdict};
use crate::enums::{MusicVideoCodec, SongCodec, UploadedVideoQuality};
use crate::error::ApiError;
use crate::hls::{self, HlsProgress};
use crate::interface::{
    get_music_video_stream_info, get_stream_info, get_widevine_decryption_key, MediaFileFormat,
    WidevineCdm,
};
use crate::lyrics::{fetch_song_lyrics, Lyrics};
use crate::native_lite::{self, NativeLiteClient};
use crate::options::DownloadOptions;
use crate::tagging::{CoverArt, MediaTags};
use crate::template::{self, PlaylistTags};
use crate::wrapper::WrapperApi;

/// Metadata needed to name the output file and report progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongMeta {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_number: u32,
    pub disc_number: u32,
    pub disc_total: u32,
    pub release_date: Option<String>,
    pub isrc: Option<String>,
    /// Raw artwork template URL (`{w}x{h}bb.jpg` placeholder intact).
    pub artwork_url: Option<String>,
}

/// Result of a completed song download.
#[derive(Debug, Clone)]
pub struct DownloadedSong {
    pub path: PathBuf,
    pub meta: SongMeta,
    pub codec: String,
    pub segments: usize,
    pub bytes: u64,
    pub synced_lyrics_path: Option<PathBuf>,
    pub cover_path: Option<PathBuf>,
    /// Existing file was kept because `overwrite` is off.
    pub skipped_existing: bool,
    /// Only the sidecar lyrics were written (`synced_lyrics_only`).
    pub lyrics_only: bool,
}

/// Extract the fields we need from an AMP `/v1/catalog/{sf}/songs/{id}` payload.
pub fn parse_song_meta(song_json: &Value) -> Result<SongMeta, ApiError> {
    let data = song_json
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| ApiError::Invalid("song response has no data[0]".into()))?;
    let attrs = data
        .get("attributes")
        .ok_or_else(|| ApiError::Invalid("song response has no attributes".into()))?;

    let str_field = |key: &str| -> String {
        attrs
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let num_field =
        |key: &str| -> u32 { attrs.get(key).and_then(|v| v.as_u64()).unwrap_or(0) as u32 };
    let disc_total = data
        .get("relationships")
        .and_then(|r| r.get("albums"))
        .and_then(|a| a.get("data"))
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .and_then(|album| album.get("attributes"))
        .and_then(|a| a.get("discCount"))
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;

    let artist = str_field("artistName");
    let album_artist = {
        let value = str_field("albumArtistName");
        if value.is_empty() {
            artist.clone()
        } else {
            value
        }
    };

    let artwork_url = attrs
        .get("artwork")
        .and_then(|a| a.get("url"))
        .and_then(|u| u.as_str())
        .map(|u| u.to_string());

    Ok(SongMeta {
        id: data
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        title: str_field("name"),
        artist,
        album_artist,
        album: str_field("albumName"),
        track_number: num_field("trackNumber"),
        disc_number: num_field("discNumber").max(1),
        disc_total: disc_total.max(1),
        release_date: attrs
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        isrc: attrs
            .get("isrc")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        artwork_url,
    })
}

/// Optional context for decrypting the stream (owned so download futures are
/// `'static` and can run concurrently).
#[derive(Clone, Default)]
pub struct DownloadContext {
    pub cdm: Option<Arc<dyn WidevineCdm>>,
    pub wrapper: Option<Arc<WrapperApi>>,
    /// macOS native-lite backend (no Docker/Linux): supplies a self-verified
    /// AES-128-CBC `(key, iv)` so dual-key FairPlay decryption runs locally.
    pub native: Option<Arc<NativeLiteClient>>,
}

/// Per-song parameters (codec, output options, library/playlist context).
pub struct DownloadRequest<'a> {
    pub codec: SongCodec,
    pub options: &'a DownloadOptions,
    pub is_library: bool,
    pub playlist: Option<&'a PlaylistTags>,
}

/// Per-music-video parameters.
pub struct MusicVideoRequest<'a> {
    pub codec: MusicVideoCodec,
    pub options: &'a DownloadOptions,
    pub is_library: bool,
    pub playlist: Option<&'a PlaylistTags>,
}

/// Per-uploaded-video (`post`) parameters.
pub struct UploadedVideoRequest<'a> {
    pub quality: UploadedVideoQuality,
    pub options: &'a DownloadOptions,
    pub playlist: Option<&'a PlaylistTags>,
}

/// Uploaded-video quality order, mirroring gamdl's
/// `UPLOADED_VIDEO_QUALITY_RANK`.
pub const UPLOADED_VIDEO_QUALITY_RANK: &[&str] = &[
    "1080pHdVideo",
    "720pHdVideo",
    "sdVideoWithPlusAudio",
    "sdVideo",
    "sd480pVideo",
    "provisionalUploadVideo",
];

/// Progress snapshot handed to the engine for `item_progress` broadcasts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub title: String,
    pub completed_segments: u64,
    pub total_segments: u64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Resolve song metadata, converting library items to their catalog entry when
/// available (library-only songs keep `is_library = true`).
async fn resolve_song_json(
    api: &AppleMusicApi,
    song_id: &str,
    is_library: bool,
) -> Result<(Value, bool, String), ApiError> {
    if !is_library {
        return Ok((api.get_song(song_id).await?, false, song_id.to_string()));
    }
    let library = api.get_library_song(song_id).await?;
    let data = library.pointer("/data/0");
    let is_library_item = data
        .and_then(|d| d.pointer("/attributes/playParams/isLibrary"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if is_library_item {
        if let Some(catalog) = data.and_then(|d| d.pointer("/relationships/catalog/data/0")) {
            let catalog_id = catalog
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or(song_id)
                .to_string();
            return Ok((serde_json::json!({ "data": [catalog] }), false, catalog_id));
        }
    }
    Ok((library, true, song_id.to_string()))
}

fn asset_metadata(webplayback: &Value) -> Option<&Value> {
    let metadata = webplayback.pointer("/songList/0/assets/0/metadata")?;
    metadata.as_object().map(|_| metadata)
}

/// Playback payloads resolved before tags and stream selection.
struct PlaybackSources {
    /// Wrapper-v2 `/playback` payload (catalog tracks, wrapper configured).
    wrapper: Option<Value>,
    /// Apple Music webplayback payload (fallback, web codecs, library items).
    webplayback: Option<Value>,
}

impl PlaybackSources {
    /// Asset metadata used for tags: wrapper `/playback` first, then
    /// `webplayback` (mirrors the patched gamdl `get_media` chain).
    fn asset_metadata(&self) -> Option<&Value> {
        self.wrapper
            .as_ref()
            .and_then(asset_metadata)
            .or_else(|| self.webplayback.as_ref().and_then(asset_metadata))
    }
}

/// HLS master playlist URL carried by a playback payload.
fn hls_playlist_url(playback: Option<&Value>) -> Option<&str> {
    playback?.pointer("/songList/0/hls-playlist-url")?.as_str()
}

/// Master playlist URL for a music video: `webplayback` first, wrapper
/// `/playback` as fallback.
fn music_video_playlist_url<'a>(
    webplayback: Option<&'a Value>,
    wrapper: Option<&'a Value>,
) -> Option<&'a str> {
    hls_playlist_url(webplayback).or_else(|| hls_playlist_url(wrapper))
}

/// Fetch wrapper-v2 `/playback` for catalog tracks when a wrapper is
/// configured. Library items are not addressable by adam id, so they always
/// use `webplayback`. Errors are swallowed so the caller can fall back.
async fn wrapper_playback_for(
    ctx: &DownloadContext,
    media_id: &str,
    is_library: bool,
) -> Option<Value> {
    match (ctx.wrapper.as_ref(), is_library) {
        (Some(wrapper), false) => wrapper.get_playback(media_id).await.ok(),
        _ => None,
    }
}

/// Resolve playback payloads for a catalog song.
///
/// Mirrors gamdl's `AppleMusicSongInterface.get_media`:
/// - with a wrapper configured, catalog tracks try `/playback` first;
/// - `webplayback` is only needed for library items, web (DRM) codecs, or
///   when `/playback` failed — otherwise wrapper playback is authoritative;
/// - without a wrapper the legacy path (always `webplayback`) is unchanged.
async fn fetch_playback_sources(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    media_id: &str,
    is_library: bool,
    codec_is_web: bool,
) -> PlaybackSources {
    let wrapper = wrapper_playback_for(ctx, media_id, is_library).await;
    let needs_webplayback =
        ctx.wrapper.is_none() || is_library || codec_is_web || wrapper.is_none();
    let webplayback = if needs_webplayback {
        api.get_webplayback(media_id, is_library).await.ok()
    } else {
        None
    };
    PlaybackSources {
        wrapper,
        webplayback,
    }
}

async fn write_sidecar(path: &Path, data: &[u8]) -> Result<(), ApiError> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(path, data).await?;
    Ok(())
}

/// Download one song: metadata, tags, lyrics, cover, stream selection, HLS
/// fetch, decrypt, mux and tagging.
///
/// `on_progress` reports HLS segment/byte progress.
/// Decode the final audio file once with `ffmpeg` to catch decryption/muxing
/// corruption that is not visible in the MP4 sample table (e.g. ALAC dual-key
/// streams). Skipped when `ffmpeg` is unavailable so downloads are not blocked
/// on hosts without it.
async fn validate_decoded_audio(path: &Path, ffmpeg_path: &str) -> Result<(), ApiError> {
    let ffmpeg = if ffmpeg_path.trim().is_empty() {
        "ffmpeg"
    } else {
        ffmpeg_path.trim()
    };
    if tokio::process::Command::new(ffmpeg)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_err()
    {
        return Ok(());
    }
    let output = tokio::process::Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "null", "-"])
        .output()
        .await?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_error = stderr
        .lines()
        .find(|line| line.to_ascii_lowercase().contains("error"))
        .map(str::trim);
    if let Some(err) = first_error {
        return Err(ApiError::Invalid(format!(
            "downloaded audio failed decode validation: {err}"
        )));
    }
    Ok(())
}

pub async fn download_song<F>(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    song_id: &str,
    req: &DownloadRequest<'_>,
    on_progress: F,
) -> Result<DownloadedSong, ApiError>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    let options = req.options;
    let (song_json, is_library, media_id) = resolve_song_json(api, song_id, req.is_library).await?;
    let meta = parse_song_meta(&song_json)?;

    // Playback sources: wrapper `/playback` is preferred for catalog tracks
    // when configured; `webplayback` covers library items, web codecs and the
    // fallback path. Both carry stream URLs and the asset metadata used for
    // tags (mirrors gamdl's `get_media`).
    let sources =
        fetch_playback_sources(api, ctx, &media_id, is_library, req.codec.is_web()).await;

    // TTML mode prefers Apple Music Sing syllable/localized TTML; all other
    // modes (and failures) use the standard catalog lyrics in the song JSON.
    let lyrics: Option<Lyrics> =
        fetch_song_lyrics(api, &song_json, options.synced_lyrics_format).await;

    let mut tags = match sources.asset_metadata() {
        Some(metadata) => MediaTags::from_asset_metadata(metadata, None, &options.template_date),
        None => MediaTags::from_song_json(&song_json, None, &options.template_date),
    };
    tags.lyrics = lyrics.as_ref().and_then(|l| l.unsynced.clone());

    let output_root = options.output_root();
    let final_path = template::final_path(&output_root, &tags, req.playlist, options);
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    // Sidecar lyrics (written even when the audio is skipped).
    let lrc_path = template::lyrics_path(&final_path, options.synced_lyrics_format);
    let mut synced_lyrics_path = None;
    if !options.no_synced_lyrics {
        if let Some(synced) = lyrics.as_ref().and_then(|l| l.synced.as_ref()) {
            if options.overwrite || !lrc_path.exists() {
                write_sidecar(&lrc_path, synced.as_bytes()).await?;
            }
            synced_lyrics_path = Some(lrc_path.clone());
        }
    }

    // Cover art: download once, embed into the MP4 and optionally save next to it.
    let cover_art = match meta.artwork_url.as_deref() {
        Some(template_url) if !template_url.is_empty() => {
            let url = cover::cover_url(template_url, options.cover_size, options.cover_format);
            match cover::fetch_cover(api, &url).await {
                Ok(Some(bytes)) => Some(CoverArt {
                    bytes,
                    format: options.cover_format,
                }),
                Ok(None) => None,
                Err(_) => None, // cover failures must never fail a download
            }
        }
        _ => None,
    };
    let mut cover_path = None;
    if options.save_cover {
        if let Some(art) = cover_art.as_ref() {
            let path = template::cover_path(&final_path, art.extension());
            if options.overwrite || !path.exists() {
                write_sidecar(&path, &art.bytes).await?;
            }
            cover_path = Some(path);
        }
    }

    if options.synced_lyrics_only {
        return Ok(DownloadedSong {
            path: lrc_path,
            meta,
            codec: "lyrics".into(),
            segments: 0,
            bytes: 0,
            synced_lyrics_path,
            cover_path,
            skipped_existing: false,
            lyrics_only: true,
        });
    }

    if final_path.exists() && !options.overwrite {
        let expected = duration::expected_duration_seconds(&song_json);
        let ffprobe = duration::resolve_ffprobe(&options.ffmpeg_path);
        match duration::validate_media_duration(&final_path, expected, &ffprobe).await {
            DurationVerdict::Verified(_) => {
                let bytes = tokio::fs::metadata(&final_path).await?.len();
                return Ok(DownloadedSong {
                    path: final_path,
                    meta,
                    codec: req.codec.as_str().into(),
                    segments: 0,
                    bytes,
                    synced_lyrics_path,
                    cover_path,
                    skipped_existing: true,
                    lyrics_only: false,
                });
            }
            DurationVerdict::Mismatch { .. } => {
                // Truncated/invalid existing file: replace it with a fresh download.
                let _ = tokio::fs::remove_file(&final_path).await;
            }
            DurationVerdict::Unverifiable(message) => {
                return Err(ApiError::Invalid(format!(
                    "existing \"{}\" cannot be verified; not treating it as successful: {message}",
                    final_path.display()
                )));
            }
        }
    }

    let stream = get_stream_info(
        api,
        &media_id,
        is_library,
        req.codec,
        sources.webplayback.as_ref(),
        sources.wrapper.as_ref(),
    )
    .await?;

    // Decide how the stream will be decrypted *before* downloading so a
    // missing CDM / wrapper fails fast instead of after a full transfer.
    enum DecryptPlan {
        DrmFree,
        Widevine { pssh: String },
        FairPlay { key: String },
    }
    // Enhanced HLS variants (Atmos / ALAC / etc.) are dual-key streams: the
    // first ~15s prefetch segment is encrypted with the Widevine default key,
    // while the rest requires the FairPlay content key via wrapper-v2. Choosing
    // Widevine in that case decrypts only the prefetch and silently corrupts
    // the licensed segments, so fail fast and let the codec fallback chain pick
    // a fully decryptable variant when no wrapper is available.
    let plan = if stream.drm_free {
        DecryptPlan::DrmFree
    } else if let Some(key) = stream.fairplay_key.clone() {
        if ctx.native.is_none() && ctx.wrapper.is_none() {
            return Err(ApiError::Invalid(
                "format requires native-lite or wrapper-v2 for FairPlay content key (dual-key stream); enable macOS native Atmos or configure AMDL_WRAPPER_URL"
                    .into(),
            ));
        }
        if stream.widevine_pssh.is_some() && ctx.cdm.is_none() {
            return Err(ApiError::Invalid(
                "stream is Widevine protected but no CDM (.wvd) was configured".into(),
            ));
        }
        DecryptPlan::FairPlay { key }
    } else if let Some(pssh) = stream.widevine_pssh.clone() {
        if ctx.cdm.is_none() {
            return Err(ApiError::Invalid(
                "stream is Widevine protected but no CDM (.wvd) was configured".into(),
            ));
        }
        DecryptPlan::Widevine { pssh }
    } else {
        return Err(ApiError::Invalid(
            "stream is encrypted but carries no Widevine PSSH or FairPlay key".into(),
        ));
    };

    // Stage the downloaded (possibly encrypted) stream next to the target so
    // the final move is atomic and the temp file is easy to clean up.
    let staging = final_path.with_extension(format!("{}.part", req.codec.as_str()));
    let progress = Arc::new(on_progress);
    let progress_title = tags.title.clone().unwrap_or_else(|| meta.title.clone());
    let progress_cb = {
        let progress = Arc::clone(&progress);
        let title = progress_title.clone();
        move |p: HlsProgress| {
            progress(DownloadProgress {
                title: title.clone(),
                completed_segments: p.completed_segments,
                total_segments: p.total_segments,
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: p.total_bytes,
            })
        }
    };

    let summary =
        hls::download_stream(api.client(), &stream.stream_url, &staging, 8, progress_cb).await?;

    if matches!(plan, DecryptPlan::DrmFree) {
        tokio::fs::rename(&staging, &final_path).await?;
    } else {
        let staging_str = staging.to_string_lossy().to_string();
        let final_str = final_path.to_string_lossy().to_string();

        match plan {
            DecryptPlan::DrmFree => unreachable!(),
            DecryptPlan::Widevine { pssh } => {
                let cdm = ctx.cdm.as_deref().expect("cdm checked above");
                let key =
                    get_widevine_decryption_key(api, cdm, &pssh, &media_id, is_library).await?;
                let use_cenc = stream.use_cenc;
                let single_key = stream.use_single_content_key;
                let staging_clone = staging_str.clone();
                let final_clone = final_str.clone();
                let key_hex = key.key.clone();
                tokio::task::spawn_blocking(move || {
                    amdl_mux::decrypt_and_mux_hex(
                        key_hex,
                        staging_clone,
                        final_clone,
                        None,
                        None,
                        use_cenc,
                        single_key,
                        false,
                    )
                })
                .await
                .map_err(|e| ApiError::Invalid(format!("decrypt task panicked: {e}")))?
                .map_err(|e| ApiError::Invalid(format!("decrypt/mux failed: {e}")))?;
            }
            DecryptPlan::FairPlay { key } => {
                let single_key = stream.use_single_content_key;
                let staging_clone = staging_str.clone();
                let final_clone = final_str.clone();
                if let Some(native) = ctx.native.clone() {
                    // Native macOS path: one HTTP call yields the verified
                    // AES-128-CBC (key, iv), then decrypt/mux locally in-process.
                    let aes = native.key(&media_id, &key).await?;
                    let key_hex = native_lite::hex(&aes.key);
                    let iv_hex = native_lite::hex(&aes.iv);
                    tokio::task::spawn_blocking(move || {
                        amdl_mux::decrypt_and_mux_native_key(
                            key_hex,
                            iv_hex,
                            staging_clone,
                            final_clone,
                            single_key,
                            false,
                        )
                    })
                    .await
                    .map_err(|e| ApiError::Invalid(format!("decrypt task panicked: {e}")))?
                    .map_err(|e| ApiError::Invalid(format!("decrypt/mux failed: {e}")))?;
                } else {
                    let wrapper = ctx.wrapper.as_ref().expect("wrapper checked above");
                    let host = wrapper.decrypt_host.clone();
                    let port = wrapper.decrypt_port;
                    let track_id = media_id.clone();
                    tokio::task::spawn_blocking(move || {
                        amdl_mux::decrypt_and_mux_wrapper(
                            host,
                            port,
                            track_id,
                            staging_clone,
                            final_clone,
                            key,
                            None,
                            None,
                            single_key,
                            false,
                        )
                    })
                    .await
                    .map_err(|e| ApiError::Invalid(format!("decrypt task panicked: {e}")))?
                    .map_err(|e| ApiError::Invalid(format!("decrypt/mux failed: {e}")))?;
                }
            }
        }
        let _ = tokio::fs::remove_file(&staging).await;
    }

    // Catch any remaining decrypt/mux corruption (e.g. ALAC dual-key streams)
    // before the file is reported as downloaded.
    validate_decoded_audio(&final_path, &options.ffmpeg_path).await?;

    // Write iTunes-style tags (title/artist/album/track/lyrics/cover/ids).
    let atoms = tags.to_atoms(cover_art.as_ref(), options.exclude_tags.as_deref());
    if !atoms.is_empty() {
        let path_clone = final_path.clone();
        tokio::task::spawn_blocking(move || amdl_mux::apply_tags(&path_clone, &atoms))
            .await
            .map_err(|e| ApiError::Invalid(format!("tag task panicked: {e}")))?
            .map_err(|e| ApiError::Invalid(format!("tagging failed: {e}")))?;
    }

    let bytes = tokio::fs::metadata(&final_path).await?.len();

    Ok(DownloadedSong {
        path: final_path,
        meta,
        codec: stream.codec.clone(),
        segments: summary.segments,
        bytes,
        synced_lyrics_path,
        cover_path,
        skipped_existing: false,
        lyrics_only: false,
    })
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// Pick the stream URL from `attributes.assetTokens` using gamdl's quality
/// rank. `quality_post = ask` needs an interactive prompt, which the native
/// engine does not provide, so it fails with an explicit message.
pub fn uploaded_video_stream_url(
    metadata: &Value,
    video_id: &str,
    quality: UploadedVideoQuality,
) -> Result<String, ApiError> {
    if quality == UploadedVideoQuality::Ask {
        return Err(ApiError::Invalid(
            "uploaded video quality `ask` requires interactive selection, which the native engine does not support; use `best`"
                .into(),
        ));
    }
    let tokens = metadata
        .pointer("/attributes/assetTokens")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            ApiError::Invalid(format!(
                "uploaded video {video_id} has no assetTokens in its metadata"
            ))
        })?;
    for quality_key in UPLOADED_VIDEO_QUALITY_RANK {
        if let Some(url) = tokens
            .get(*quality_key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return Ok(url.to_string());
        }
    }
    Err(ApiError::NotFound(format!(
        "no downloadable format available for uploaded video {video_id}"
    )))
}

/// Extract the fields we need from a `/v1/catalog/{sf}/uploaded-videos/{id}`
/// payload.
pub fn parse_uploaded_video_meta(video_json: &Value, video_id: &str) -> Result<SongMeta, ApiError> {
    let data = video_json
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "uploaded video {video_id} not found (it may have been deleted or is unavailable in this storefront)"
            ))
        })?;
    let attrs = data
        .get("attributes")
        .ok_or_else(|| ApiError::Invalid("uploaded video response has no attributes".into()))?;
    let str_field = |key: &str| -> String {
        attrs
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let artist = str_field("artistName");
    let artwork_url = attrs
        .get("artwork")
        .and_then(|a| a.get("url"))
        .and_then(|u| u.as_str())
        .filter(|s| !s.is_empty())
        .map(|u| u.to_string());
    Ok(SongMeta {
        id: data
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or(video_id)
            .to_string(),
        title: str_field("name"),
        artist: artist.clone(),
        album_artist: artist,
        album: String::new(),
        track_number: 0,
        disc_number: 1,
        disc_total: 1,
        release_date: attrs
            .get("uploadDate")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        isrc: None,
        artwork_url,
    })
}

/// Download one uploaded video (`post`): metadata, cover/tags, direct stream
/// download and MP4 tagging. Streams are DRM-free and named `.m4v`;
/// `quality_post` selects the rendition from `assetTokens`.
pub async fn download_uploaded_video<F>(
    api: &AppleMusicApi,
    video_id: &str,
    req: &UploadedVideoRequest<'_>,
    on_progress: F,
) -> Result<DownloadedSong, ApiError>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    let options = req.options;
    if req.quality == UploadedVideoQuality::Ask {
        return Err(ApiError::Invalid(
            "uploaded video quality `ask` requires interactive selection, which the native engine does not support; use `best`"
                .into(),
        ));
    }
    let video_json = api.get_uploaded_video(video_id).await.map_err(|err| match err {
        ApiError::Status { status: 404, .. } => ApiError::NotFound(format!(
            "uploaded video {video_id} not found (it may have been deleted or is unavailable in this storefront)"
        )),
        other => other,
    })?;
    let data = video_json
        .pointer("/data/0")
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "uploaded video {video_id} not found (it may have been deleted or is unavailable in this storefront)"
            ))
        })?;
    let streamable = data
        .pointer("/attributes/playParams")
        .map(is_truthy)
        .unwrap_or(false);
    if !streamable {
        return Err(ApiError::Invalid(format!(
            "uploaded video {video_id} is not streamable (no playParams)"
        )));
    }
    let meta = parse_uploaded_video_meta(&video_json, video_id)?;
    let stream_url = uploaded_video_stream_url(data, video_id, req.quality)?;
    let tags = MediaTags::from_uploaded_video_json(data, &options.template_date);

    let output_root = options.output_root();
    let final_path =
        template::final_path_with_ext(&output_root, &tags, req.playlist, options, ".m4v");
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    if final_path.exists() && !options.overwrite {
        let expected = duration::expected_duration_seconds(&video_json);
        let ffprobe = duration::resolve_ffprobe(&options.ffmpeg_path);
        match duration::validate_media_duration(&final_path, expected, &ffprobe).await {
            DurationVerdict::Verified(_) => {
                let bytes = tokio::fs::metadata(&final_path).await?.len();
                return Ok(DownloadedSong {
                    path: final_path,
                    meta,
                    codec: "uploaded-video".into(),
                    segments: 0,
                    bytes,
                    synced_lyrics_path: None,
                    cover_path: None,
                    skipped_existing: true,
                    lyrics_only: false,
                });
            }
            DurationVerdict::Mismatch { .. } => {
                let _ = tokio::fs::remove_file(&final_path).await;
            }
            DurationVerdict::Unverifiable(message) => {
                return Err(ApiError::Invalid(format!(
                    "existing \"{}\" cannot be verified; not treating it as successful: {message}",
                    final_path.display()
                )));
            }
        }
    }

    // Cover art (embedded + optional sidecar), failures never fail download.
    let cover_art = match meta.artwork_url.as_deref() {
        Some(template_url) if !template_url.is_empty() => {
            let url = cover::cover_url(template_url, options.cover_size, options.cover_format);
            match cover::fetch_cover(api, &url).await {
                Ok(Some(bytes)) => Some(CoverArt {
                    bytes,
                    format: options.cover_format,
                }),
                _ => None,
            }
        }
        _ => None,
    };
    let mut cover_path = None;
    if options.save_cover {
        if let Some(art) = cover_art.as_ref() {
            let path = template::cover_path(&final_path, art.extension());
            if options.overwrite || !path.exists() {
                write_sidecar(&path, &art.bytes).await?;
            }
            cover_path = Some(path);
        }
    }

    let staging = final_path.with_extension("m4v.part");
    let progress = Arc::new(on_progress);
    let progress_title = tags.title.clone().unwrap_or_else(|| meta.title.clone());
    let progress_cb = {
        let progress = Arc::clone(&progress);
        let title = progress_title.clone();
        move |p: HlsProgress| {
            progress(DownloadProgress {
                title: title.clone(),
                completed_segments: p.completed_segments,
                total_segments: p.total_segments,
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: p.total_bytes,
            })
        }
    };
    let summary = hls::download_stream(api.client(), &stream_url, &staging, 1, progress_cb).await?;
    tokio::fs::rename(&staging, &final_path).await?;

    let atoms = tags.to_atoms(cover_art.as_ref(), options.exclude_tags.as_deref());
    if !atoms.is_empty() {
        let path_clone = final_path.clone();
        tokio::task::spawn_blocking(move || amdl_mux::apply_tags(&path_clone, &atoms))
            .await
            .map_err(|e| ApiError::Invalid(format!("tag task panicked: {e}")))?
            .map_err(|e| ApiError::Invalid(format!("tagging failed: {e}")))?;
    }

    let bytes = tokio::fs::metadata(&final_path).await?.len();
    Ok(DownloadedSong {
        path: final_path,
        meta,
        codec: "uploaded-video".into(),
        segments: summary.segments,
        bytes,
        synced_lyrics_path: None,
        cover_path,
        skipped_existing: false,
        lyrics_only: false,
    })
}

async fn resolve_music_video_json(
    api: &AppleMusicApi,
    video_id: &str,
    is_library: bool,
) -> Result<(Value, String), ApiError> {
    if !is_library {
        return Ok((api.get_music_video(video_id).await?, video_id.to_string()));
    }
    let library = api.get_library_music_video(video_id).await?;
    if let Some(catalog) = library.pointer("/data/0/relationships/catalog/data/0") {
        let catalog_id = catalog
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or(video_id)
            .to_string();
        return Ok((serde_json::json!({ "data": [catalog] }), catalog_id));
    }
    Err(ApiError::Invalid(format!(
        "library music video {video_id} has no catalog counterpart and is not streamable"
    )))
}

/// Download one music video: metadata, tags, cover, video+audio stream
/// selection, HLS download of both tracks, decrypt, mux and tag.
pub async fn download_music_video<F>(
    api: &AppleMusicApi,
    ctx: &DownloadContext,
    video_id: &str,
    req: &MusicVideoRequest<'_>,
    on_progress: F,
) -> Result<DownloadedSong, ApiError>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    let options = req.options;
    let (video_json, media_id) = resolve_music_video_json(api, video_id, req.is_library).await?;
    let data = video_json
        .pointer("/data/0")
        .ok_or_else(|| ApiError::Invalid("music video response has no data[0]".into()))?;
    let streamable = data
        .pointer("/attributes/playParams")
        .map(|v| !v.is_null())
        .unwrap_or(false);
    if !streamable {
        return Err(ApiError::Invalid(format!(
            "music video {media_id} is not streamable (no playParams)"
        )));
    }
    let meta = parse_song_meta(&video_json)?;

    // Wrapper `/playback` is the preferred tag source for catalog music
    // videos (mirrors gamdl's AppleMusicMusicVideoInterface.get_media);
    // `webplayback` remains the stream-URL source and fallback.
    let wrapper_playback = wrapper_playback_for(ctx, &media_id, req.is_library).await;
    let webplayback = api.get_webplayback(&media_id, false).await.ok();
    let playback_sources = PlaybackSources {
        wrapper: wrapper_playback.clone(),
        webplayback: webplayback.clone(),
    };
    let mut tags = match playback_sources.asset_metadata() {
        Some(metadata) => MediaTags::from_asset_metadata(metadata, None, &options.template_date),
        None => MediaTags::from_song_json(&video_json, None, &options.template_date),
    };
    tags.media_type = Some(6);
    tags.lyrics = None;

    let master_url = music_video_playlist_url(webplayback.as_ref(), wrapper_playback.as_ref())
        .map(str::to_string)
        .ok_or_else(|| {
            ApiError::NotFound(format!("no HLS master URL for music video {media_id}"))
        })?;

    let max_resolution = req.options.music_video_resolution.unwrap_or(1080);
    let stream = get_music_video_stream_info(api, &master_url, req.codec, max_resolution).await?;
    let (file_ext, m4v_brand) = match stream.file_format {
        MediaFileFormat::Mp4 => (".mp4", false),
        _ => (".m4v", true),
    };

    let output_root = options.output_root();
    let final_path =
        template::final_path_with_ext(&output_root, &tags, req.playlist, options, file_ext);
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    if final_path.exists() && !options.overwrite {
        let expected = duration::expected_duration_seconds(&video_json);
        let ffprobe = duration::resolve_ffprobe(&options.ffmpeg_path);
        match duration::validate_media_duration(&final_path, expected, &ffprobe).await {
            DurationVerdict::Verified(_) => {
                let bytes = tokio::fs::metadata(&final_path).await?.len();
                return Ok(DownloadedSong {
                    path: final_path,
                    meta,
                    codec: stream.video.codec.clone(),
                    segments: 0,
                    bytes,
                    synced_lyrics_path: None,
                    cover_path: None,
                    skipped_existing: true,
                    lyrics_only: false,
                });
            }
            DurationVerdict::Mismatch { .. } => {
                let _ = tokio::fs::remove_file(&final_path).await;
            }
            DurationVerdict::Unverifiable(message) => {
                return Err(ApiError::Invalid(format!(
                    "existing \"{}\" cannot be verified; not treating it as successful: {message}",
                    final_path.display()
                )));
            }
        }
    }

    // Cover art (embedded + optional sidecar), same as songs.
    let cover_art = match meta.artwork_url.as_deref() {
        Some(template_url) if !template_url.is_empty() => {
            let url = cover::cover_url(template_url, options.cover_size, options.cover_format);
            match cover::fetch_cover(api, &url).await {
                Ok(Some(bytes)) => Some(CoverArt {
                    bytes,
                    format: options.cover_format,
                }),
                _ => None,
            }
        }
        _ => None,
    };
    let mut cover_path = None;
    if options.save_cover {
        if let Some(art) = cover_art.as_ref() {
            let path = template::cover_path(&final_path, art.extension());
            if options.overwrite || !path.exists() {
                write_sidecar(&path, &art.bytes).await?;
            }
            cover_path = Some(path);
        }
    }

    enum MvPlan {
        Widevine {
            video_pssh: String,
            audio_pssh: String,
        },
        FairPlay {
            video_key: String,
            audio_key: String,
        },
    }
    let widevine_pssh = stream
        .video
        .widevine_pssh
        .clone()
        .zip(stream.audio.widevine_pssh.clone());
    let fairplay_keys = stream
        .video
        .fairplay_key
        .clone()
        .zip(stream.audio.fairplay_key.clone());
    let plan = match (widevine_pssh, fairplay_keys) {
        (Some((video_pssh, audio_pssh)), _) if ctx.cdm.is_some() => MvPlan::Widevine {
            video_pssh,
            audio_pssh,
        },
        (Some(_), _) => {
            return Err(ApiError::Invalid(
                "stream is Widevine protected but no CDM (.wvd) was configured".into(),
            ));
        }
        (None, Some((video_key, audio_key))) if ctx.wrapper.is_some() => MvPlan::FairPlay {
            video_key,
            audio_key,
        },
        (None, Some(_)) => {
            return Err(ApiError::Invalid(
                "stream is FairPlay protected but no wrapper was configured".into(),
            ));
        }
        (None, None) => {
            return Err(ApiError::Invalid(
                "music video stream is encrypted but carries no Widevine PSSH or FairPlay key"
                    .into(),
            ));
        }
    };

    let video_staging = PathBuf::from(format!("{}.video.part", final_path.display()));
    let audio_staging = PathBuf::from(format!("{}.audio.part", final_path.display()));
    let progress = Arc::new(on_progress);
    let progress_title = tags.title.clone().unwrap_or_else(|| meta.title.clone());

    let video_total_segments = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let video_total_bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let video_cb = {
        let progress = Arc::clone(&progress);
        let title = progress_title.clone();
        let total_segments = Arc::clone(&video_total_segments);
        let total_bytes = Arc::clone(&video_total_bytes);
        move |p: HlsProgress| {
            total_segments.store(p.total_segments, std::sync::atomic::Ordering::SeqCst);
            total_bytes.store(p.total_bytes, std::sync::atomic::Ordering::SeqCst);
            progress(DownloadProgress {
                title: title.clone(),
                completed_segments: p.completed_segments,
                total_segments: p.total_segments * 2,
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: if p.total_bytes > 0 {
                    p.total_bytes * 2
                } else {
                    0
                },
            })
        }
    };
    let video_summary = hls::download_stream(
        api.client(),
        &stream.video.stream_url,
        &video_staging,
        8,
        video_cb,
    )
    .await?;

    let v_segments = video_total_segments.load(std::sync::atomic::Ordering::SeqCst);
    let v_bytes = video_summary.bytes;
    let v_total_bytes = video_total_bytes.load(std::sync::atomic::Ordering::SeqCst);
    let audio_cb = {
        let progress = Arc::clone(&progress);
        let title = progress_title.clone();
        move |p: HlsProgress| {
            progress(DownloadProgress {
                title: title.clone(),
                completed_segments: v_segments + p.completed_segments,
                total_segments: v_segments + p.total_segments,
                downloaded_bytes: v_bytes + p.downloaded_bytes,
                total_bytes: if v_total_bytes > 0 && p.total_bytes > 0 {
                    v_total_bytes + p.total_bytes
                } else {
                    0
                },
            })
        }
    };
    let audio_summary = hls::download_stream(
        api.client(),
        &stream.audio.stream_url,
        &audio_staging,
        8,
        audio_cb,
    )
    .await?;

    let audio_path = audio_staging.to_string_lossy().to_string();
    let video_path = video_staging.to_string_lossy().to_string();
    let final_str = final_path.to_string_lossy().to_string();
    match plan {
        MvPlan::Widevine {
            video_pssh,
            audio_pssh,
        } => {
            let cdm = ctx.cdm.as_deref().expect("cdm checked above");
            let video_key =
                get_widevine_decryption_key(api, cdm, &video_pssh, &media_id, false).await?;
            let audio_key =
                get_widevine_decryption_key(api, cdm, &audio_pssh, &media_id, false).await?;
            tokio::task::spawn_blocking(move || {
                amdl_mux::decrypt_and_mux_hex(
                    audio_key.key,
                    audio_path,
                    final_str,
                    Some(video_key.key),
                    Some(video_path),
                    false,
                    false,
                    m4v_brand,
                )
            })
            .await
            .map_err(|e| ApiError::Invalid(format!("decrypt task panicked: {e}")))?
            .map_err(|e| ApiError::Invalid(format!("decrypt/mux failed: {e}")))?;
        }
        MvPlan::FairPlay {
            video_key,
            audio_key,
        } => {
            let wrapper = ctx.wrapper.as_ref().expect("wrapper checked above");
            let host = wrapper.decrypt_host.clone();
            let port = wrapper.decrypt_port;
            let track_id = media_id.clone();
            tokio::task::spawn_blocking(move || {
                amdl_mux::decrypt_and_mux_wrapper(
                    host,
                    port,
                    track_id,
                    audio_path,
                    final_str,
                    audio_key,
                    Some(video_path),
                    Some(video_key),
                    false,
                    m4v_brand,
                )
            })
            .await
            .map_err(|e| ApiError::Invalid(format!("decrypt task panicked: {e}")))?
            .map_err(|e| ApiError::Invalid(format!("decrypt/mux failed: {e}")))?;
        }
    }
    let _ = tokio::fs::remove_file(&video_staging).await;
    let _ = tokio::fs::remove_file(&audio_staging).await;

    let atoms = tags.to_atoms(cover_art.as_ref(), options.exclude_tags.as_deref());
    if !atoms.is_empty() {
        let path_clone = final_path.clone();
        tokio::task::spawn_blocking(move || amdl_mux::apply_tags(&path_clone, &atoms))
            .await
            .map_err(|e| ApiError::Invalid(format!("tag task panicked: {e}")))?
            .map_err(|e| ApiError::Invalid(format!("tagging failed: {e}")))?;
    }

    let bytes = tokio::fs::metadata(&final_path).await?.len();
    Ok(DownloadedSong {
        path: final_path,
        meta,
        codec: stream.video.codec.clone(),
        segments: video_summary.segments + audio_summary.segments,
        bytes,
        synced_lyrics_path: None,
        cover_path,
        skipped_existing: false,
        lyrics_only: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_song() -> Value {
        json!({
            "data": [{
                "id": "535824738",
                "attributes": {
                    "name": "晴天",
                    "artistName": "周杰伦",
                    "albumArtistName": "周杰伦",
                    "albumName": "叶惠美",
                    "trackNumber": 3,
                    "discNumber": 1,
                    "releaseDate": "2003-07-31",
                    "isrc": "TWK970300503",
                    "artwork": {"url": "https://is1-ssl.mzstatic.com/image/thumb/x/{w}x{h}bb.jpg"}
                },
                "relationships": {
                    "albums": {"data": [{"attributes": {"discCount": 1}}]}
                }
            }]
        })
    }

    #[test]
    fn parses_song_metadata() {
        let meta = parse_song_meta(&sample_song()).unwrap();
        assert_eq!(meta.id, "535824738");
        assert_eq!(meta.title, "晴天");
        assert_eq!(meta.artist, "周杰伦");
        assert_eq!(meta.album_artist, "周杰伦");
        assert_eq!(meta.album, "叶惠美");
        assert_eq!(meta.track_number, 3);
        assert_eq!(meta.disc_total, 1);
        assert_eq!(
            meta.artwork_url.as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/x/{w}x{h}bb.jpg")
        );
    }

    #[test]
    fn falls_back_to_artist_when_album_artist_missing() {
        let mut song = sample_song();
        song["data"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("albumArtistName");
        let meta = parse_song_meta(&song).unwrap();
        assert_eq!(meta.album_artist, "周杰伦");
    }

    #[test]
    fn rejects_payload_without_data() {
        let err = parse_song_meta(&json!({"data": []})).unwrap_err();
        assert!(err.to_string().contains("no data[0]"));
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_hls_download_aac_web() {
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();
        let webplayback = api
            .get_webplayback(&song_id, false)
            .await
            .expect("webplayback");
        let stream = get_stream_info(
            &api,
            &song_id,
            false,
            SongCodec::AacWeb,
            Some(&webplayback),
            None,
        )
        .await
        .expect("stream info");

        let out_dir = std::env::temp_dir().join(format!("amdl-hls-test-{}", uuid::Uuid::new_v4()));
        let out = out_dir.join("stream.m4a");
        let summary = hls::download_stream(api.client(), &stream.stream_url, &out, 8, |_| {})
            .await
            .expect("hls download");
        println!(
            "downloaded segments={} bytes={} playlist={} url={}",
            summary.segments, summary.bytes, summary.playlist, stream.stream_url
        );
        let data = std::fs::read(&out).expect("read downloaded file");
        assert!(summary.playlist, "aac-web stream should be an HLS playlist");
        assert!(summary.segments > 1, "expected multiple segments");
        assert!(data.len() as u64 == summary.bytes);
        // fMP4: starts with an ftyp box and contains moov + moof boxes.
        assert_eq!(&data[4..8], b"ftyp", "init segment must start with ftyp");
        let has = |needle: &[u8]| data.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"moov"), "downloaded stream must contain moov");
        assert!(has(b"moof"), "downloaded stream must contain moof");
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_song_requires_cdm_fails_before_download() {
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();
        let out_dir = std::env::temp_dir().join(format!("amdl-nocdm-{}", uuid::Uuid::new_v4()));
        let options = DownloadOptions {
            output_path: out_dir.to_string_lossy().to_string(),
            overwrite: true,
            ..Default::default()
        };
        let ctx = DownloadContext::default();
        let req = DownloadRequest {
            codec: SongCodec::AacWeb,
            options: &options,
            is_library: false,
            playlist: None,
        };
        let err = download_song(&api, &ctx, &song_id, &req, |_| {})
            .await
            .expect_err("download without CDM must fail");
        println!("no-cdm error: {err}");
        assert!(err.to_string().contains("no CDM"), "{err}");
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES, AMDL_TEST_WVD and live Apple Music access"]
    async fn live_song_download_end_to_end_with_tags() {
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let wvd = std::env::var("AMDL_TEST_WVD").expect("set AMDL_TEST_WVD to a .wvd file");
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let cdm = crate::widevine_cdm::WvdCdm::from_wvd_file(&wvd).expect("load wvd");
        let ctx = DownloadContext {
            cdm: Some(Arc::new(cdm)),
            ..Default::default()
        };
        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();
        let out_dir = std::env::temp_dir().join(format!("amdl-e2e-{}", uuid::Uuid::new_v4()));
        let options = DownloadOptions {
            output_path: out_dir.to_string_lossy().to_string(),
            overwrite: true,
            save_cover: true,
            ..Default::default()
        };
        let req = DownloadRequest {
            codec: SongCodec::AacWeb,
            options: &options,
            is_library: false,
            playlist: None,
        };
        let progress = Arc::new(std::sync::Mutex::new(Vec::new()));
        let progress_sink = Arc::clone(&progress);
        let song = download_song(&api, &ctx, &song_id, &req, move |p| {
            progress_sink.lock().expect("progress lock").push(p);
        })
        .await
        .expect("download with CDM");
        println!(
            "downloaded {} bytes -> {} (segments={}, codec={}, lyrics={:?}, cover={:?})",
            song.bytes,
            song.path.display(),
            song.segments,
            song.codec,
            song.synced_lyrics_path,
            song.cover_path
        );
        let events = progress.lock().expect("progress lock");
        println!("progress events: {}", events.len());
        assert!(!events.is_empty(), "expected item progress callbacks");
        assert_eq!(
            events
                .last()
                .map(|p| (p.completed_segments, p.total_segments)),
            Some((
                events.last().unwrap().total_segments,
                events.last().unwrap().total_segments
            ))
        );
        assert!(song.path.exists());
        assert!(song.bytes > 100_000);
        let lrc = song
            .synced_lyrics_path
            .as_ref()
            .expect("synced lyrics path");
        assert!(lrc.exists());
        let lyrics = std::fs::read_to_string(lrc).expect("read lrc");
        assert!(lyrics.starts_with('['), "{lyrics}");
        assert!(song.cover_path.as_ref().is_some_and(|p| p.exists()));
        let tags = amdl_mux::read_tags(&song.path).expect("read tags");
        let fourccs: Vec<&str> = tags.iter().map(|t| t.fourcc.as_str()).collect();
        println!("tags: {fourccs:?}");
        assert!(fourccs.contains(&"©nam"), "title tag missing");
        assert!(fourccs.contains(&"©ART"), "artist tag missing");
        assert!(fourccs.contains(&"covr"), "cover tag missing");
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_song_metadata_tags_and_lyrics() {
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();
        let song = api.get_song(&song_id).await.expect("get_song");
        let webplayback = api
            .get_webplayback(&song_id, false)
            .await
            .expect("webplayback");
        let metadata = asset_metadata(&webplayback).expect("asset metadata");
        let tags = MediaTags::from_asset_metadata(metadata, None, "%Y-%m-%dT%H:%M:%SZ");
        println!(
            "tags: title={:?} artist={:?} album={:?} track={:?}/{:?}",
            tags.title, tags.artist, tags.album, tags.track, tags.track_total
        );
        assert!(tags.title.is_some());
        assert!(tags.album.is_some());
        let ttml = crate::lyrics::lyrics_ttml_from_song(&song);
        println!("ttml present: {}", ttml.is_some());
        if let Some(ttml) = ttml {
            let lyrics = crate::lyrics::parse_ttml(ttml, crate::enums::SyncedLyricsFormat::Lrc);
            let synced = lyrics.synced.expect("synced lyrics");
            assert!(synced.starts_with('['), "{synced}");
            println!(
                "lyrics: synced_lines={} unsynced_len={}",
                synced.lines().count(),
                lyrics.unsynced.map(|u| u.len()).unwrap_or(0)
            );
        }
        let artwork = song
            .pointer("/data/0/attributes/artwork/url")
            .and_then(|v| v.as_str())
            .expect("artwork");
        let cover_url = cover::cover_url(artwork, 300, crate::enums::CoverFormat::Jpg);
        let bytes = cover::fetch_cover(&api, &cover_url)
            .await
            .expect("cover fetch")
            .expect("cover bytes");
        println!("cover: {} bytes", bytes.len());
        assert!(bytes.len() > 1000);
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "cover should be JPEG");
    }

    // ── wrapper `/playback` wiring (G-10) ───────────────────────────────

    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Minimal HTTP stub that records request lines and answers by path.
    struct StubServer {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl StubServer {
        async fn start(routes: Vec<(&str, &str, String)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
            let addr = listener.local_addr().expect("addr");
            let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&requests);
            let routes: Vec<(String, String, String)> = routes
                .into_iter()
                .map(|(path, status, body)| (path.to_string(), status.to_string(), body))
                .collect();
            let handle = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let routes = routes.clone();
                    let seen = Arc::clone(&seen);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 2048];
                        let mut body_start = None;
                        loop {
                            let Ok(n) = socket.read(&mut chunk).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&chunk[..n]);
                            if body_start.is_none() {
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    body_start = Some(pos + 4);
                                }
                            }
                            if let Some(start) = body_start {
                                let head = String::from_utf8_lossy(&buf[..start]).to_ascii_lowercase();
                                let content_length = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                if buf.len() >= start + content_length {
                                    break;
                                }
                            }
                        }
                        let start = body_start.unwrap_or(buf.len());
                        let head = String::from_utf8_lossy(&buf[..start]).to_string();
                        let request_line = head.lines().next().unwrap_or_default().to_string();
                        let mut parts = request_line.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_string();
                        let target = parts.next().unwrap_or_default().to_string();
                        let path = target.split('?').next().unwrap_or_default().to_string();
                        seen.lock()
                            .unwrap()
                            .push(format!("{method} {target}"));
                        let (status, body) = routes
                            .iter()
                            .find(|(route, _, _)| *route == path)
                            .map(|(_, status, body)| (status.as_str(), body.clone()))
                            .unwrap_or(("404 Not Found", "{\"detail\":\"not found\"}".to_string()));
                        let response = format!(
                            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    });
                }
            });
            Self {
                base: format!("http://{addr}"),
                requests,
                handle,
            }
        }

        fn base(&self) -> &str {
            &self.base
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for StubServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    const WRAPPER_ME: &str = r#"{"version":"0.0.2","auth":{"state":"logged_in","music_user_token":"mut","dev_token":"dev"}}"#;

    async fn wrapper_stub(playback_status: &str, playback_body: String) -> StubServer {
        StubServer::start(vec![
            ("/me", "200 OK", WRAPPER_ME.to_string()),
            ("/playback", playback_status, playback_body),
        ])
        .await
    }

    async fn wrapper_ctx(stub: &StubServer) -> DownloadContext {
        let wrapper = WrapperApi::create(stub.base(), "127.0.0.1", 10020, None, None)
            .await
            .expect("wrapper client");
        DownloadContext {
            wrapper: Some(Arc::new(wrapper)),
            ..Default::default()
        }
    }

    #[test]
    fn playback_sources_prefer_wrapper_metadata() {
        let wrapper = json!({"songList": [{"assets": [{"metadata": {"name": "W"}}]}]});
        let web = json!({"songList": [{"assets": [{"metadata": {"name": "WP"}}]}]});

        let both = PlaybackSources {
            wrapper: Some(wrapper.clone()),
            webplayback: Some(web.clone()),
        };
        assert_eq!(both.asset_metadata().unwrap()["name"], "W");

        // Wrapper payload without asset metadata falls back to webplayback.
        let wrapper_no_meta = PlaybackSources {
            wrapper: Some(json!({"songList": []})),
            webplayback: Some(web),
        };
        assert_eq!(wrapper_no_meta.asset_metadata().unwrap()["name"], "WP");

        let none = PlaybackSources {
            wrapper: Some(json!({})),
            webplayback: None,
        };
        assert!(none.asset_metadata().is_none());
    }

    #[test]
    fn music_video_playlist_url_prefers_webplayback_then_wrapper() {
        let web = json!({"songList": [{"hls-playlist-url": "http://a/web.m3u8"}]});
        let wrapper = json!({"songList": [{"hls-playlist-url": "http://a/wrapper.m3u8"}]});
        assert_eq!(
            music_video_playlist_url(Some(&web), Some(&wrapper)),
            Some("http://a/web.m3u8")
        );
        assert_eq!(
            music_video_playlist_url(Some(&json!({"songList": []})), Some(&wrapper)),
            Some("http://a/wrapper.m3u8")
        );
        assert_eq!(music_video_playlist_url(None, Some(&wrapper)), Some("http://a/wrapper.m3u8"));
        assert_eq!(music_video_playlist_url(None, None), None);
    }

    #[tokio::test]
    async fn wrapper_playback_supplies_tags_and_stream_without_webplayback() {
        let api_stub = StubServer::start(vec![
            (
                "/master.m3u8",
                "200 OK",
                "#EXTM3U\n\
                 #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-44100-16\",NAME=\"songEnhanced\"\n\
                 #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=900000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-44100-16\"\n\
                 alac.m3u8\n"
                    .to_string(),
            ),
            (
                "/alac.m3u8",
                "200 OK",
                "#EXTM3U\n\
                 #EXT-X-TARGETDURATION:10\n\
                 #EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://wrapper-key\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n\
                 #EXTINF:10,\n\
                 seg.m4s\n"
                    .to_string(),
            ),
            (
                "/",
                "200 OK",
                r#"{"songList":[{"assets":[{"metadata":{"name":"Web Fallback"}}]}]}"#.to_string(),
            ),
        ])
        .await;

        let playback_body = json!({
            "songList": [{
                "assets": [{"metadata": {"name": "Wrapper Title", "artistName": "Wrapper Artist"}}],
                "hls-playlist-url": format!("{}/master.m3u8", api_stub.base()),
            }]
        })
        .to_string();
        let wrapper_stub = wrapper_stub("200 OK", playback_body).await;
        let ctx = wrapper_ctx(&wrapper_stub).await;
        let api = AppleMusicApi::for_test(api_stub.base());

        let sources = fetch_playback_sources(&api, &ctx, "123", false, false).await;
        assert!(sources.wrapper.is_some(), "wrapper /playback should be used");
        assert!(
            sources.webplayback.is_none(),
            "webplayback must be skipped when wrapper playback succeeded"
        );
        assert!(
            wrapper_stub
                .requests()
                .iter()
                .any(|request| request == "GET /playback?adam_id=123"),
            "{:?}",
            wrapper_stub.requests()
        );
        assert!(
            api_stub
                .requests()
                .iter()
                .all(|request| !request.starts_with("POST ")),
            "no webplayback POST expected: {:?}",
            api_stub.requests()
        );
        assert_eq!(
            sources.asset_metadata().expect("tag metadata")["name"],
            "Wrapper Title"
        );

        // The wrapper payload's hls-playlist-url drives stream selection and
        // no /v1/play/assets lookup is needed.
        let stream = get_stream_info(
            &api,
            "123",
            false,
            SongCodec::Alac,
            sources.webplayback.as_ref(),
            sources.wrapper.as_ref(),
        )
        .await
        .expect("stream info from wrapper playback");
        assert_eq!(stream.codec, "alac");
        assert_eq!(stream.fairplay_key.as_deref(), Some("skd://wrapper-key"));
        let api_requests = api_stub.requests();
        assert!(api_requests.iter().any(|r| r == "GET /master.m3u8"), "{api_requests:?}");
        assert!(api_requests.iter().any(|r| r == "GET /alac.m3u8"), "{api_requests:?}");
        assert!(
            api_requests.iter().all(|r| !r.contains("/v1/play/assets")),
            "assets endpoint must not be queried when playback carries a master URL"
        );
    }

    #[tokio::test]
    async fn wrapper_playback_failure_falls_back_to_webplayback() {
        let api_stub = StubServer::start(vec![(
            "/",
            "200 OK",
            r#"{"songList":[{"assets":[{"metadata":{"name":"Web Title"}}]}]}"#.to_string(),
        )])
        .await;
        let wrapper_stub = wrapper_stub("500 Internal Server Error", "{}".to_string()).await;
        let ctx = wrapper_ctx(&wrapper_stub).await;
        let api = AppleMusicApi::for_test(api_stub.base());

        let sources = fetch_playback_sources(&api, &ctx, "123", false, false).await;
        assert!(sources.wrapper.is_none(), "failed /playback must not surface");
        assert!(sources.webplayback.is_some(), "fallback must fetch webplayback");
        assert_eq!(
            sources.asset_metadata().expect("tag metadata")["name"],
            "Web Title"
        );
        assert!(wrapper_stub
            .requests()
            .iter()
            .any(|r| r == "GET /playback?adam_id=123"));
        assert!(api_stub
            .requests()
            .iter()
            .any(|r| r.starts_with("POST ")));
    }

    #[tokio::test]
    async fn missing_wrapper_keeps_webplayback_path() {
        let api_stub = StubServer::start(vec![(
            "/",
            "200 OK",
            r#"{"songList":[{"assets":[{"metadata":{"name":"Web Title"}}]}]}"#.to_string(),
        )])
        .await;
        let ctx = DownloadContext::default();
        let api = AppleMusicApi::for_test(api_stub.base());

        let sources = fetch_playback_sources(&api, &ctx, "123", false, false).await;
        assert!(sources.wrapper.is_none());
        assert!(sources.webplayback.is_some());
        assert_eq!(
            sources.asset_metadata().expect("tag metadata")["name"],
            "Web Title"
        );
    }

    #[tokio::test]
    async fn web_codecs_keep_fetching_webplayback_with_wrapper() {
        let api_stub = StubServer::start(vec![(
            "/",
            "200 OK",
            r#"{"songList":[{"assets":[{"metadata":{"name":"Web Title"}}]}]}"#.to_string(),
        )])
        .await;
        let wrapper_stub = wrapper_stub(
            "200 OK",
            r#"{"songList":[{"assets":[{"metadata":{"name":"Wrapper Title"}}]}]}"#.to_string(),
        )
        .await;
        let ctx = wrapper_ctx(&wrapper_stub).await;
        let api = AppleMusicApi::for_test(api_stub.base());

        let sources = fetch_playback_sources(&api, &ctx, "123", false, true).await;
        assert!(sources.wrapper.is_some());
        assert!(sources.webplayback.is_some(), "web codecs need webplayback flavors");
        assert_eq!(
            sources.asset_metadata().expect("tag metadata")["name"],
            "Wrapper Title"
        );
    }

    #[tokio::test]
    async fn library_items_skip_wrapper_playback() {
        let api_stub = StubServer::start(vec![(
            "/",
            "200 OK",
            r#"{"songList":[{"assets":[{"metadata":{"name":"Library Title"}}]}]}"#.to_string(),
        )])
        .await;
        let wrapper_stub = StubServer::start(vec![("/me", "200 OK", WRAPPER_ME.to_string())]).await;
        let ctx = wrapper_ctx(&wrapper_stub).await;
        let api = AppleMusicApi::for_test(api_stub.base());

        let sources = fetch_playback_sources(&api, &ctx, "lib-1", true, false).await;
        assert!(sources.wrapper.is_none());
        assert!(sources.webplayback.is_some());
        assert!(
            wrapper_stub
                .requests()
                .iter()
                .all(|r| !r.contains("/playback")),
            "library items must not call wrapper /playback: {:?}",
            wrapper_stub.requests()
        );
    }

    #[test]
    fn uploaded_video_stream_url_uses_gamdl_quality_rank() {
        let meta = json!({
            "id": "111",
            "attributes": {"assetTokens": {
                "720pHdVideo": "http://x/720.m4v",
                "sd480pVideo": "http://x/480.m4v",
                "provisionalUploadVideo": "http://x/prov.m4v"
            }}
        });
        assert_eq!(
            uploaded_video_stream_url(&meta, "111", UploadedVideoQuality::Best).unwrap(),
            "http://x/720.m4v"
        );
        let meta = json!({
            "id": "111",
            "attributes": {"assetTokens": {
                "1080pHdVideo": "http://x/1080.m4v",
                "720pHdVideo": "http://x/720.m4v"
            }}
        });
        assert_eq!(
            uploaded_video_stream_url(&meta, "111", UploadedVideoQuality::Best).unwrap(),
            "http://x/1080.m4v"
        );
        let err = uploaded_video_stream_url(&meta, "111", UploadedVideoQuality::Ask)
            .unwrap_err()
            .to_string();
        assert!(err.contains("ask"), "{err}");
        let empty = json!({"id": "111", "attributes": {"assetTokens": {}}});
        let err = uploaded_video_stream_url(&empty, "111", UploadedVideoQuality::Best)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no downloadable format"), "{err}");
    }

    #[test]
    fn uploaded_video_tags_use_artist_title_and_upload_date() {
        let meta = json!({
            "id": "111",
            "type": "uploaded-videos",
            "attributes": {
                "name": "My Post",
                "artistName": "Post Artist",
                "uploadDate": "2024-05-06T07:08:09Z"
            }
        });
        let tags = MediaTags::from_uploaded_video_json(&meta, "%Y-%m-%dT%H:%M:%SZ");
        assert_eq!(tags.title.as_deref(), Some("My Post"));
        assert_eq!(tags.artist.as_deref(), Some("Post Artist"));
        assert_eq!(tags.date.as_deref(), Some("2024-05-06T07:08:09Z"));
        assert_eq!(tags.title_id, Some(111));
        assert!(tags.album.is_none());
        let atoms = tags.to_atoms(None, None);
        assert!(atoms.iter().any(|a| a.fourcc == *b"\xa9ART"));
        assert!(atoms.iter().any(|a| a.fourcc == *b"\xa9nam"));
        assert!(atoms.iter().any(|a| a.fourcc == *b"\xa9day"));
    }

    #[tokio::test]
    async fn download_uploaded_video_from_stub_writes_and_skips_existing() {
        let video_stub = StubServer::start(vec![
            ("/video.m4v", "200 OK", "FAKE_UPLOADED_VIDEO_BYTES".to_string()),
        ])
        .await;
        let api_stub = StubServer::start(vec![(
            "/v1/catalog/us/uploaded-videos/111",
            "200 OK",
            json!({
                "data": [{
                    "id": "111",
                    "type": "uploaded-videos",
                    "attributes": {
                        "name": "My Post",
                        "artistName": "Post Artist",
                        "uploadDate": "2024-05-06T07:08:09Z",
                        "playParams": {"id": "111"},
                        "assetTokens": {
                            "720pHdVideo": format!("{}/video.m4v", video_stub.base())
                        }
                    }
                }]
            })
            .to_string(),
        )])
        .await;
        let api = AppleMusicApi::for_test(api_stub.base());
        let out_dir = std::env::temp_dir().join(format!("amdl-post-{}", uuid::Uuid::new_v4()));
        let options = DownloadOptions {
            output_path: out_dir.to_string_lossy().to_string(),
            overwrite: true,
            exclude_tags: Some("all".into()),
            ..Default::default()
        };
        let req = UploadedVideoRequest {
            quality: UploadedVideoQuality::Best,
            options: &options,
            playlist: None,
        };
        let progress_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&progress_seen);
        let result = download_uploaded_video(&api, "111", &req, move |_p| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
        .await
        .expect("uploaded video download");
        assert_eq!(
            result.path,
            out_dir.join("Post Artist").join("Unknown Album").join("My Post.m4v")
        );
        assert_eq!(result.meta.artist, "Post Artist");
        assert_eq!(result.meta.title, "My Post");
        assert_eq!(result.codec, "uploaded-video");
        assert_eq!(
            std::fs::read(&result.path).unwrap(),
            b"FAKE_UPLOADED_VIDEO_BYTES"
        );
        assert!(progress_seen.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        assert!(video_stub
            .requests()
            .iter()
            .any(|r| r.starts_with("GET /video.m4v")));
        assert!(api_stub
            .requests()
            .iter()
            .any(|r| r.starts_with("GET /v1/catalog/us/uploaded-videos/111")));

        // Second run with overwrite off keeps the existing file and does not
        // download the stream again.
        let no_overwrite = DownloadOptions {
            overwrite: false,
            ..options
        };
        let req = UploadedVideoRequest {
            quality: UploadedVideoQuality::Best,
            options: &no_overwrite,
            playlist: None,
        };
        let skipped = download_uploaded_video(&api, "111", &req, |_| {})
            .await
            .expect("skipped existing");
        assert!(skipped.skipped_existing);
        assert_eq!(video_stub.requests().len(), 1);

        // `ask` is rejected before any request.
        let ask_options = DownloadOptions {
            output_path: std::env::temp_dir().to_string_lossy().to_string(),
            ..DownloadOptions::default()
        };
        let req = UploadedVideoRequest {
            quality: UploadedVideoQuality::Ask,
            options: &ask_options,
            playlist: None,
        };
        let requests_before = api_stub.requests().len();
        let err = download_uploaded_video(&api, "111", &req, |_| {})
            .await
            .expect_err("ask must fail");
        assert!(err.to_string().contains("ask"), "{err}");
        assert_eq!(api_stub.requests().len(), requests_before);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES, AMDL_TEST_WRAPPER_URL (wrapper-v2) and live network"]
    async fn live_wrapper_playback_feeds_song_flow() {
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let wrapper_url =
            std::env::var("AMDL_TEST_WRAPPER_URL").expect("set AMDL_TEST_WRAPPER_URL");
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let wrapper = WrapperApi::create(&wrapper_url, "127.0.0.1", 10020, None, None)
            .await
            .expect("wrapper");
        let ctx = DownloadContext {
            wrapper: Some(Arc::new(wrapper)),
            ..Default::default()
        };
        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();

        let sources = fetch_playback_sources(&api, &ctx, &song_id, false, false).await;
        let playback = sources.wrapper.expect("wrapper /playback payload");
        assert!(
            playback.pointer("/songList/0/assets/0/metadata").is_some(),
            "wrapper playback must carry asset metadata"
        );
        assert!(
            hls_playlist_url(Some(&playback)).is_some(),
            "wrapper playback must carry hls-playlist-url"
        );
        let stream = get_stream_info(
            &api,
            &song_id,
            false,
            SongCodec::Alac,
            sources.webplayback.as_ref(),
            Some(&playback),
        )
        .await
        .expect("alac stream info from wrapper playback");
        assert!(stream.stream_url.starts_with("http"));
        println!(
            "wrapper playback ok: song={song_id} stream={} fairplay={} widevine={}",
            stream.codec,
            stream.fairplay_key.is_some(),
            stream.widevine_pssh.is_some()
        );
    }
}
