//! Stream selection and DRM parameter extraction (mirrors
//! `gamdl.interface.song.AppleMusicSongInterface` stream-info logic).

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::enums::{MusicVideoCodec, SongCodec};
use crate::error::ApiError;
use crate::m3u8;

pub const WIDEVINE_KEYFORMAT: &str = "urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed";
pub const PLAYREADY_KEYFORMAT: &str = "com.microsoft.playready";
pub const FAIRPLAY_KEYFORMAT: &str = "com.apple.streamingkeydelivery";

const WIDEVINE_DEFAULT_KEY: &str =
    "data:text/plain;base64,AAAAOHBzc2gAAAAA7e+LqXnWSs6jyCfc1R0h7QAAABgSEAAAAAA";
const PLAYREADY_DEFAULT_KEY: &str = "data:text/plain;charset=UTF-16;base64,vgEAAAEAAQC0ATwA";
const FAIRPLAY_DEFAULT_KEY: &str = "skd://itunes.apple.com/P000000000/s1/e1";

const MP4_FORMAT_CODECS: &[&str] = &["ec-3", "hvc1", "audio-atmos", "audio-ec3"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFileFormat {
    Mp4,
    M4v,
    M4a,
}

/// A resolved audio/video stream with its DRM parameters.
#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub media_id: Option<String>,
    pub stream_url: String,
    pub codec: String,
    pub widevine_pssh: Option<String>,
    pub playready_pssh: Option<String>,
    pub fairplay_key: Option<String>,
    pub use_cenc: bool,
    pub use_single_content_key: bool,
    pub drm_free: bool,
    pub file_format: MediaFileFormat,
}

/// Flavor identifier for web (DRM) codecs.
pub fn codec_flavor(codec: SongCodec) -> Option<&'static str> {
    match codec {
        SongCodec::AacWeb => Some("28:ctrp256"),
        SongCodec::AacHeWeb => Some("32:ctrp64"),
        _ => None,
    }
}

pub fn codec_is_cenc(codec: SongCodec) -> bool {
    codec_flavor(codec).is_some_and(|f| f.contains("ctrp"))
}

/// Enhanced-HLS `AUDIO` attribute regex for a codec.
pub fn song_codec_regex(codec: SongCodec) -> Option<&'static str> {
    match codec {
        SongCodec::Aac => Some(r"audio-stereo-\d+"),
        SongCodec::AacHe => Some(r"audio-HE-stereo-\d+"),
        SongCodec::AacBinaural => Some(r"audio-stereo-\d+-binaural"),
        SongCodec::AacDownmix => Some(r"audio-stereo-\d+-downmix"),
        SongCodec::AacHeBinaural => Some(r"audio-HE-stereo-\d+-binaural"),
        SongCodec::AacHeDownmix => Some(r"audio-HE-stereo-\d+-downmix"),
        SongCodec::Atmos => Some(r"audio-atmos-.*"),
        SongCodec::Ac3 => Some(r"audio-ac3-.*"),
        SongCodec::Alac => Some(r"audio-alac-.*"),
        _ => None,
    }
}

/// `P000000000_lang.m3u8` → `P000000000_default.m3u8`.
pub fn switch_m3u8_master_url_to_default(url: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(P\d+)_[^/]+(\.m3u8)").expect("valid regex"));
    re.replace_all(url, "${1}_default${2}").to_string()
}

fn drm_default_uri(keyformat: Option<&str>) -> Option<&'static str> {
    match keyformat {
        Some(WIDEVINE_KEYFORMAT) => Some(WIDEVINE_DEFAULT_KEY),
        Some(PLAYREADY_KEYFORMAT) => Some(PLAYREADY_DEFAULT_KEY),
        Some(FAIRPLAY_KEYFORMAT) => Some(FAIRPLAY_DEFAULT_KEY),
        _ => None,
    }
}

/// Find the first `#EXT-X-KEY` URI for `keyformat` that is not the Apple
/// placeholder value. `None` matches keys without a `KEYFORMAT` attribute.
pub fn get_drm_uri_from_m3u8_keys(
    playlist: &m3u8::M3u8,
    keyformat: Option<&str>,
) -> Option<String> {
    let default_uri = drm_default_uri(keyformat);
    playlist
        .keys
        .iter()
        .find(|key| {
            key.keyformat.as_deref() == keyformat
                && key.uri.is_some()
                && key.uri.as_deref() != default_uri
        })
        .and_then(|key| key.uri.clone())
}

fn is_enhanced_master(playlist: &m3u8::M3u8) -> bool {
    playlist.variants.iter().any(|v| v.audio.is_some())
}

/// Pick the highest-bandwidth variant whose `audio` matches `codec`.
fn pick_enhanced_variant<'a>(
    playlist: &'a m3u8::M3u8,
    codec: SongCodec,
) -> Option<&'a m3u8::Variant> {
    let pattern = song_codec_regex(codec)?;
    let full = Regex::new(&format!("^(?:{pattern})$")).ok()?;
    playlist
        .variants
        .iter()
        .filter(|v| v.audio.as_deref().is_some_and(|a| full.is_match(a)))
        .max_by_key(|v| v.average_bandwidth.unwrap_or(0))
}

/// Pick the highest-bandwidth variant whose `codecs` matches a non-enhanced
/// codec (`aac` → mp4a.40.2, `aac-he` → mp4a.40.5).
fn pick_nonenhanced_variant<'a>(
    playlist: &'a m3u8::M3u8,
    codec: SongCodec,
) -> Option<&'a m3u8::Variant> {
    let codec_values: &[&str] = match codec {
        SongCodec::Aac => &["mp4a.40.2"],
        SongCodec::AacHe => &["mp4a.40.5"],
        _ => return None,
    };
    playlist
        .variants
        .iter()
        .filter(|v| {
            v.codecs
                .as_deref()
                .is_some_and(|c| codec_values.contains(&c))
        })
        .max_by_key(|v| v.average_bandwidth.unwrap_or(0))
}

async fn stream_info_from_playlist(
    api: &AppleMusicApi,
    m3u8_master_url: &str,
    variant: &m3u8::Variant,
    use_single_content_key: bool,
) -> Result<StreamInfo, ApiError> {
    let base = m3u8_master_url
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let stream_url = format!("{base}/{}", variant.uri);
    let codec = variant.codecs.clone().unwrap_or_default();
    let is_mp4 = MP4_FORMAT_CODECS
        .iter()
        .any(|prefix| codec.starts_with(prefix));

    let media_text = api.fetch_text(&stream_url).await?;
    let media = m3u8::parse(&media_text);

    Ok(StreamInfo {
        media_id: None,
        stream_url,
        codec,
        widevine_pssh: get_drm_uri_from_m3u8_keys(&media, Some(WIDEVINE_KEYFORMAT)),
        playready_pssh: get_drm_uri_from_m3u8_keys(&media, Some(PLAYREADY_KEYFORMAT)),
        fairplay_key: get_drm_uri_from_m3u8_keys(&media, Some(FAIRPLAY_KEYFORMAT)),
        use_cenc: false,
        use_single_content_key,
        drm_free: false,
        file_format: if is_mp4 {
            MediaFileFormat::Mp4
        } else {
            MediaFileFormat::M4a
        },
    })
}

async fn get_m3u8_master_url_from_assets(
    api: &AppleMusicApi,
    media_id: &str,
) -> Result<Option<String>, ApiError> {
    let assets = api.get_assets(media_id, "song").await?;
    let url = assets
        .get("results")
        .and_then(|r| r.get("assets"))
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find_map(|a| a.get("url").and_then(|u| u.as_str()))
        })
        .map(|u| switch_m3u8_master_url_to_default(u));
    Ok(url)
}

async fn get_m3u8_master_url(
    api: &AppleMusicApi,
    media_id: &str,
    playback: Option<&Value>,
) -> Result<Option<String>, ApiError> {
    if let Some(playback) = playback {
        if let Some(url) = playback
            .get("songList")
            .and_then(|s| s.get(0))
            .and_then(|s| s.get("hls-playlist-url"))
            .and_then(|u| u.as_str())
        {
            return Ok(Some(switch_m3u8_master_url_to_default(url)));
        }
    }
    get_m3u8_master_url_from_assets(api, media_id).await
}

async fn get_web_stream_info(
    api: &AppleMusicApi,
    webplayback: &Value,
    codec: SongCodec,
) -> Result<Option<StreamInfo>, ApiError> {
    let Some(flavor) = codec_flavor(codec) else {
        return Ok(None);
    };
    let song = webplayback.get("songList").and_then(|s| s.get(0));
    let Some(song) = song else {
        return Ok(None);
    };
    let asset = song
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|a| a.get("flavor").and_then(|f| f.as_str()) == Some(flavor))
        });
    let Some(asset) = asset else {
        return Ok(None);
    };
    let Some(stream_url) = asset.get("URL").and_then(|u| u.as_str()) else {
        return Ok(None);
    };

    let media_text = api.fetch_text(stream_url).await?;
    let media = m3u8::parse(&media_text);

    let use_cenc = codec_is_cenc(codec);
    let mut info = StreamInfo {
        media_id: song
            .get("songId")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string()),
        stream_url: stream_url.to_string(),
        codec: flavor.to_string(),
        widevine_pssh: None,
        playready_pssh: None,
        fairplay_key: None,
        use_cenc,
        use_single_content_key: false,
        drm_free: false,
        file_format: MediaFileFormat::M4a,
    };

    if use_cenc {
        let untyped = get_drm_uri_from_m3u8_keys(&media, None);
        info.widevine_pssh = get_drm_uri_from_m3u8_keys(&media, Some(WIDEVINE_KEYFORMAT))
            .or_else(|| untyped.clone());
        info.playready_pssh =
            get_drm_uri_from_m3u8_keys(&media, Some(PLAYREADY_KEYFORMAT)).or(untyped);
    } else {
        info.fairplay_key = get_drm_uri_from_m3u8_keys(&media, Some(FAIRPLAY_KEYFORMAT));
    }
    Ok(Some(info))
}

fn get_library_stream_info(webplayback: &Value) -> Option<StreamInfo> {
    let song = webplayback.get("songList").and_then(|s| s.get(0))?;
    let assets = song.get("assets")?.as_array()?;
    let asset = assets.first()?;
    let stream_url = asset.get("URL")?.as_str()?.to_string();
    Some(StreamInfo {
        media_id: song
            .get("songId")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string()),
        stream_url,
        codec: String::new(),
        widevine_pssh: None,
        playready_pssh: None,
        fairplay_key: None,
        use_cenc: false,
        use_single_content_key: false,
        drm_free: true,
        file_format: MediaFileFormat::M4a,
    })
}

/// Distinct `AUDIO` group ids advertised by a master playlist, in order.
fn available_audio_groups(playlist: &m3u8::M3u8) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for group in playlist
        .media
        .iter()
        .filter(|m| m.media_type.as_deref() == Some("AUDIO"))
        .filter_map(|m| m.group_id.as_deref())
        .chain(playlist.variants.iter().filter_map(|v| v.audio.as_deref()))
    {
        if !groups.iter().any(|known| known == group) {
            groups.push(group.to_string());
        }
    }
    groups
}

fn codec_not_available(codec: SongCodec, playlist: Option<&m3u8::M3u8>) -> ApiError {
    let groups = playlist.and_then(|p| {
        let groups = available_audio_groups(p);
        (!groups.is_empty()).then_some(groups)
    });
    match groups {
        Some(groups) => ApiError::NotFound(format!(
            "format not available for codec {}; available audio groups: {}",
            codec.as_str(),
            groups.join(", ")
        )),
        None => ApiError::NotFound(format!(
            "format not available for codec {}",
            codec.as_str()
        )),
    }
}

async fn get_stream_info_nonweb(
    api: &AppleMusicApi,
    m3u8_master_url: Option<&str>,
    codec: SongCodec,
) -> Result<StreamInfo, ApiError> {
    let Some(master_url) = m3u8_master_url else {
        return Err(codec_not_available(codec, None));
    };
    let master_text = api.fetch_text(master_url).await?;
    let master = m3u8::parse(&master_text);

    if is_enhanced_master(&master) {
        let Some(variant) = pick_enhanced_variant(&master, codec) else {
            return Err(codec_not_available(codec, Some(&master)));
        };
        stream_info_from_playlist(api, master_url, variant, false).await
    } else {
        let Some(variant) = pick_nonenhanced_variant(&master, codec) else {
            return Err(codec_not_available(codec, Some(&master)));
        };
        stream_info_from_playlist(api, master_url, variant, true).await
    }
}

/// Resolve the best stream for `codec` (web or non-web, catalog or library).
pub async fn get_stream_info(
    api: &AppleMusicApi,
    media_id: &str,
    is_library: bool,
    codec: SongCodec,
    webplayback: Option<&Value>,
    playback: Option<&Value>,
) -> Result<StreamInfo, ApiError> {
    if is_library {
        let Some(webplayback) = webplayback else {
            return Err(ApiError::NotFound("no webplayback for library item".into()));
        };
        return get_library_stream_info(webplayback)
            .ok_or_else(|| ApiError::NotFound("no matching library asset".into()));
    }

    if codec.is_web() {
        let Some(webplayback) = webplayback else {
            return Err(ApiError::NotFound("no webplayback for web codec".into()));
        };
        if let Some(info) = get_web_stream_info(api, webplayback, codec).await? {
            return Ok(info);
        }
        return Err(ApiError::NotFound(format!(
            "format not available for codec {}",
            codec.as_str()
        )));
    }

    let master_url = get_m3u8_master_url(api, media_id, playback).await?;
    get_stream_info_nonweb(api, master_url.as_deref(), codec).await
}

// ── Music videos ────────────────────────────────────────────────────────

/// Audio rendition priority for music-video masters (gamdl parity).
const MUSIC_VIDEO_STEREO_AUDIO_PRIORITY: &[&str] = &[
    "audio-stereo-256",
    "audio-stereo-128",
    "audio-HE-stereo-64",
    "audio-HE2-stereo-32",
];

/// Resolved video + audio tracks for a music video.
#[derive(Debug, Clone)]
pub struct StreamInfoAv {
    pub video: StreamInfo,
    pub audio: StreamInfo,
    pub file_format: MediaFileFormat,
}

fn music_video_fourcc(codec: MusicVideoCodec) -> Option<&'static str> {
    match codec {
        MusicVideoCodec::H264 => Some("avc1"),
        MusicVideoCodec::H265 => Some("hvc1"),
        MusicVideoCodec::Ask => None,
    }
}

/// Pick the video variant closest to `target_height` (gamdl's sort key:
/// prefer not exceeding the target, then closest height, then highest
/// resolution and bandwidth).
pub fn pick_video_variant<'a>(
    playlist: &'a m3u8::M3u8,
    codec: MusicVideoCodec,
    target_height: u32,
) -> Option<&'a m3u8::Variant> {
    let fourcc = music_video_fourcc(codec);
    let mut candidates: Vec<&m3u8::Variant> = playlist
        .variants
        .iter()
        .filter(|v| match (fourcc, v.codecs.as_deref()) {
            (Some(prefix), Some(codecs)) => codecs
                .split(',')
                .any(|part| part.trim().starts_with(prefix)),
            (Some(_), None) => false,
            (None, _) => true,
        })
        .collect();
    candidates.sort_by_key(|v| {
        let height = v.resolution.map(|(_, h)| h).unwrap_or(0);
        (
            height > target_height,
            height.abs_diff(target_height),
            std::cmp::Reverse(height),
            std::cmp::Reverse(v.bandwidth.unwrap_or(0)),
        )
    });
    candidates.into_iter().next()
}

/// Pick the best stereo audio rendition advertised in the master playlist.
pub fn pick_audio_media(playlist: &m3u8::M3u8) -> Option<&m3u8::Media> {
    MUSIC_VIDEO_STEREO_AUDIO_PRIORITY.iter().find_map(|group| {
        playlist.media.iter().find(|m| {
            m.group_id.as_deref() == Some(*group) && m.uri.as_deref().is_some_and(|u| !u.is_empty())
        })
    })
}

fn resolve_hls_url(base: &str, uri: &str) -> String {
    url::Url::parse(base)
        .and_then(|b| b.join(uri))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| uri.to_string())
}

async fn music_video_track_stream_info(
    api: &AppleMusicApi,
    stream_url: &str,
    codec: String,
) -> Result<StreamInfo, ApiError> {
    let text = api.fetch_text(stream_url).await?;
    let media = m3u8::parse(&text);
    let untyped = get_drm_uri_from_m3u8_keys(&media, None);
    Ok(StreamInfo {
        media_id: None,
        stream_url: stream_url.to_string(),
        codec,
        widevine_pssh: get_drm_uri_from_m3u8_keys(&media, Some(WIDEVINE_KEYFORMAT))
            .or_else(|| untyped.clone()),
        playready_pssh: get_drm_uri_from_m3u8_keys(&media, Some(PLAYREADY_KEYFORMAT)).or(untyped),
        fairplay_key: get_drm_uri_from_m3u8_keys(&media, Some(FAIRPLAY_KEYFORMAT)),
        use_cenc: false,
        use_single_content_key: false,
        drm_free: false,
        file_format: MediaFileFormat::M4v,
    })
}

/// Resolve video + audio streams for a music-video HLS master URL.
pub async fn get_music_video_stream_info(
    api: &AppleMusicApi,
    master_url: &str,
    codec: MusicVideoCodec,
    target_height: u32,
) -> Result<StreamInfoAv, ApiError> {
    let master_text = api.fetch_text(master_url).await?;
    let master = m3u8::parse(&master_text);

    let variant = pick_video_variant(&master, codec, target_height).ok_or_else(|| {
        ApiError::NotFound(format!(
            "format not available for music video codec {}",
            codec.as_str()
        ))
    })?;
    let video_url = resolve_hls_url(master_url, &variant.uri);
    let video_codec = variant.codecs.clone().unwrap_or_default();
    let video = music_video_track_stream_info(api, &video_url, video_codec).await?;

    let audio_media = pick_audio_media(&master).ok_or_else(|| {
        ApiError::NotFound("music video master has no stereo audio rendition".into())
    })?;
    let audio_url = resolve_hls_url(master_url, audio_media.uri.as_deref().unwrap_or_default());
    let audio_codec = audio_media.group_id.clone().unwrap_or_default();
    let audio = music_video_track_stream_info(api, &audio_url, audio_codec).await?;

    let use_mp4 = MP4_FORMAT_CODECS
        .iter()
        .any(|prefix| video.codec.starts_with(prefix))
        || MP4_FORMAT_CODECS
            .iter()
            .any(|prefix| audio.codec.starts_with(prefix));
    let file_format = if use_mp4 {
        MediaFileFormat::Mp4
    } else {
        MediaFileFormat::M4v
    };

    Ok(StreamInfoAv {
        video,
        audio,
        file_format,
    })
}

/// Rebuild the raw PSSH bytes the Widevine CDM expects.
///
/// Apple sometimes emits a bare 16-byte key id instead of a full PSSH box; in
/// that case a `WidevinePsshData{algorithm: AESCTR, key_id: [...]}` message is
/// encoded by hand (field 1 varint = 1, field 2 bytes = key id).
pub fn reconstruct_pssh(pssh: &str) -> Result<Vec<u8>, ApiError> {
    let payload = pssh.rsplit(',').next().unwrap_or(pssh).trim();
    let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, payload)
        .map_err(|e| ApiError::Invalid(format!("invalid PSSH base64: {e}")))?;
    if decoded.len() > 30 {
        return Ok(decoded);
    }
    let mut out = Vec::with_capacity(2 + 2 + decoded.len());
    out.push(0x08); // field 1, varint
    out.push(0x01); // Algorithm::AESCTR
    out.push(0x12); // field 2, length-delimited
    out.push(decoded.len() as u8);
    out.extend_from_slice(&decoded);
    Ok(out)
}

/// A content key returned by the CDM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptionKey {
    pub key: String,
    pub kid: String,
}

/// Widevine CDM abstraction so the license protocol can be tested without a
/// device certificate; a concrete implementation wraps a `.wvd` device.
#[async_trait::async_trait]
pub trait WidevineCdm: Send + Sync {
    /// Open a license session for the given raw PSSH bytes.
    async fn open(&self, pssh: &[u8]) -> Result<Box<dyn WidevineSession>, ApiError>;
}

/// One license exchange session; holds the CDM state between challenge and
/// license parsing.
#[async_trait::async_trait]
pub trait WidevineSession: Send {
    /// The license challenge bytes to send to the license server.
    fn challenge(&self) -> Vec<u8>;
    /// Parse the base64 license response and return the content keys.
    async fn parse_license(&self, license_b64: &str) -> Result<Vec<DecryptionKey>, ApiError>;
}

/// Run the full Widevine key-exchange flow against Apple's license endpoint.
pub async fn get_widevine_decryption_key(
    api: &AppleMusicApi,
    cdm: &dyn WidevineCdm,
    pssh: &str,
    track_id: &str,
    is_library: bool,
) -> Result<DecryptionKey, ApiError> {
    let reconstructed = reconstruct_pssh(pssh)?;
    let session = cdm.open(&reconstructed).await?;
    let challenge = session.challenge();
    let challenge_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &challenge);
    let license = api
        .get_license_exchange(
            track_id,
            pssh,
            &challenge_b64,
            "com.widevine.alpha",
            is_library,
        )
        .await?;
    let license_b64 = license
        .get("license")
        .and_then(|l| l.as_str())
        .ok_or_else(|| ApiError::Response("license exchange response has no license".into()))?;
    let keys = session.parse_license(license_b64).await?;
    keys.into_iter()
        .next()
        .ok_or_else(|| ApiError::Response("CDM returned no content keys".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_master_url_to_default() {
        assert_eq!(
            switch_m3u8_master_url_to_default(
                "https://audio-ssl.itunes.apple.com/P000000000_1234.m3u8"
            ),
            "https://audio-ssl.itunes.apple.com/P000000000_default.m3u8"
        );
    }

    #[test]
    fn picks_highest_bandwidth_matching_codec() {
        let master = m3u8::parse(
            "#EXTM3U\n\
#EXT-X-STREAM-INF:AUDIO=\"audio-stereo-256\",CODECS=\"mp4a.40.2\",AVERAGE-BANDWIDTH=256000\na.m3u8\n\
#EXT-X-STREAM-INF:AUDIO=\"audio-stereo-128\",CODECS=\"mp4a.40.2\",AVERAGE-BANDWIDTH=128000\nb.m3u8\n\
#EXT-X-STREAM-INF:AUDIO=\"audio-alac-stereo-48000-24\",CODECS=\"alac\",AVERAGE-BANDWIDTH=900000\nc.m3u8\n",
        );
        let v = pick_enhanced_variant(&master, SongCodec::Aac).unwrap();
        assert_eq!(v.uri, "a.m3u8");
        let v = pick_enhanced_variant(&master, SongCodec::Alac).unwrap();
        assert_eq!(v.uri, "c.m3u8");
        assert!(pick_enhanced_variant(&master, SongCodec::Atmos).is_none());
    }

    #[test]
    fn picks_nonenhanced_by_codecs() {
        let master = m3u8::parse(
            "#EXTM3U\n\
#EXT-X-STREAM-INF:CODECS=\"mp4a.40.5\",AVERAGE-BANDWIDTH=64000\nhe.m3u8\n\
#EXT-X-STREAM-INF:CODECS=\"mp4a.40.2\",AVERAGE-BANDWIDTH=256000\nstereo.m3u8\n",
        );
        assert_eq!(
            pick_nonenhanced_variant(&master, SongCodec::AacHe)
                .unwrap()
                .uri,
            "he.m3u8"
        );
        assert_eq!(
            pick_nonenhanced_variant(&master, SongCodec::Aac)
                .unwrap()
                .uri,
            "stereo.m3u8"
        );
    }

    #[test]
    fn picks_music_video_variant_and_audio() {
        let master = m3u8::parse(
            "#EXTM3U\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-256\",NAME=\"en\",URI=\"a256.m3u8\"\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-128\",NAME=\"en\",URI=\"a128.m3u8\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=8000000,RESOLUTION=1920x1080,CODECS=\"avc1.640028,mp4a.40.2\"\nv1080.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=4000000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"\nv720.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=9000000,RESOLUTION=1920x1080,CODECS=\"hvc1.1.6.L93.B0,mp4a.40.2\"\nh1080.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=3840x2160,CODECS=\"hvc1.1.6.L150.B0,mp4a.40.2\"\nh2160.m3u8\n",
        );
        let v = pick_video_variant(&master, MusicVideoCodec::H264, 1080).unwrap();
        assert_eq!(v.uri, "v1080.m3u8");
        let v = pick_video_variant(&master, MusicVideoCodec::H265, 1080).unwrap();
        assert_eq!(v.uri, "h1080.m3u8");
        let v = pick_video_variant(&master, MusicVideoCodec::H264, 720).unwrap();
        assert_eq!(v.uri, "v720.m3u8");
        let v = pick_video_variant(&master, MusicVideoCodec::Ask, 1080).unwrap();
        assert_eq!(v.uri, "h1080.m3u8");
        let audio = pick_audio_media(&master).unwrap();
        assert_eq!(audio.uri.as_deref(), Some("a256.m3u8"));
    }

    #[test]
    fn extracts_drm_uri_skipping_placeholder() {
        let playlist = m3u8::parse(
            "#EXTM3U\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://itunes.apple.com/P000000000/s1/e1\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://real-key\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n",
        );
        assert_eq!(
            get_drm_uri_from_m3u8_keys(&playlist, Some(FAIRPLAY_KEYFORMAT)).as_deref(),
            Some("skd://real-key")
        );
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_music_video_stream_info() {
        use crate::apple_music::AppleMusicApi;
        use std::path::PathBuf;

        let cookies_path = PathBuf::from(
            std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES to a cookies.txt"),
        );
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies_path, None, "en-US")
            .await
            .expect("create from cookies");
        // 周杰伦《最伟大的作品》音乐视频（中国区目录）。
        let mv_id = "1726905177".to_string();
        println!("music video id: {mv_id}");
        let video = api.get_music_video(&mv_id).await.expect("get_music_video");
        assert_eq!(
            video.pointer("/data/0/id").and_then(|v| v.as_str()),
            Some(mv_id.as_str())
        );
        let webplayback = api
            .get_webplayback(&mv_id, false)
            .await
            .expect("mv webplayback");
        let master_url = webplayback
            .pointer("/songList/0/hls-playlist-url")
            .and_then(|v| v.as_str())
            .expect("hls-playlist-url")
            .to_string();
        let info = get_music_video_stream_info(&api, &master_url, MusicVideoCodec::H264, 1080)
            .await
            .expect("music video stream info");
        println!(
            "mv video codec={} pssh={} fairplay={} audio={} pssh={}",
            info.video.codec,
            info.video.widevine_pssh.is_some(),
            info.video.fairplay_key.is_some(),
            info.audio.codec,
            info.audio.widevine_pssh.is_some()
        );
        assert!(info.video.codec.starts_with("avc1"), "{}", info.video.codec);
        assert!(
            info.audio.codec.starts_with("audio-stereo"),
            "{}",
            info.audio.codec
        );
        assert!(
            info.video.widevine_pssh.is_some() || info.video.fairplay_key.is_some(),
            "video stream should carry DRM parameters"
        );
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_catalog_and_stream_flow() {
        use crate::apple_music::AppleMusicApi;
        use std::path::PathBuf;

        let cookies_path = PathBuf::from(
            std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES to a cookies.txt"),
        );
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies_path, None, "en-US")
            .await
            .expect("create from cookies");
        assert!(!api.storefront.is_empty());

        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();

        println!("resolved song id: {song_id}");
        let song = api.get_song(&song_id).await.expect("get_song");
        assert_eq!(song["data"][0]["id"].as_str(), Some(song_id.as_str()));

        let webplayback = match api.get_webplayback(&song_id, false).await {
            Ok(v) => v,
            Err(e) => panic!("webplayback failed for song {song_id}: {e}"),
        };
        let snippet: String = webplayback.to_string().chars().take(400).collect();
        println!(
            "webplayback keys: {:?}",
            webplayback
                .as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>())
        );
        println!("webplayback snippet: {snippet}");
        let assets = webplayback["songList"][0]["assets"]
            .as_array()
            .expect("assets");
        assert!(!assets.is_empty());

        let stream = get_stream_info(
            &api,
            &song_id,
            false,
            SongCodec::AacWeb,
            Some(&webplayback),
            None,
        )
        .await
        .expect("aac-web stream");
        assert!(stream.stream_url.starts_with("http"));
        assert!(stream.use_cenc);
        assert!(
            stream.widevine_pssh.is_some(),
            "aac-web should expose a Widevine PSSH"
        );
        println!(
            "aac-web: codec={} pssh={:?} url={}",
            stream.codec, stream.widevine_pssh, stream.stream_url
        );

        // Non-web (enhanced HLS) path: ALAC via /v1/play/assets.
        match get_stream_info(&api, &song_id, false, SongCodec::Alac, None, None).await {
            Ok(alac) => {
                println!(
                    "alac: codec={} pssh={:?} fairplay={:?} fmt={:?} url={}",
                    alac.codec,
                    alac.widevine_pssh,
                    alac.fairplay_key,
                    alac.file_format,
                    alac.stream_url
                );
                assert!(alac.stream_url.starts_with("http"));
            }
            Err(e) => println!("alac unavailable for this track/region: {e}"),
        }
    }

    #[test]
    fn reconstructs_short_pssh_into_widevine_data() {
        // 16-byte key id encoded as base64.
        let kid = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [0x11u8; 16]);
        let pssh = format!("data:text/plain;base64,{kid}");
        let bytes = reconstruct_pssh(&pssh).unwrap();
        assert_eq!(bytes.len(), 20);
        assert_eq!(&bytes[..4], &[0x08, 0x01, 0x12, 0x10]);
        assert_eq!(&bytes[4..], &[0x11u8; 16]);
    }

    #[test]
    fn reconstructs_full_pssh_unchanged() {
        let full = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [0xABu8; 40]);
        let bytes = reconstruct_pssh(&full).unwrap();
        assert_eq!(bytes, vec![0xABu8; 40]);
    }

    #[test]
    fn codec_not_available_reports_available_audio_groups() {
        let master = m3u8::parse(
            "#EXTM3U\n\
             #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-256\",NAME=\"songEnhanced\"\n\
             #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-44100-16\",NAME=\"songEnhanced\"\n\
             #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=254590,CODECS=\"mp4a.40.2\",AUDIO=\"audio-stereo-256\"\n\
             a.m3u8\n",
        );
        assert_eq!(
            available_audio_groups(&master),
            vec!["audio-stereo-256", "audio-alac-stereo-44100-16"]
        );
        let err = codec_not_available(SongCodec::Atmos, Some(&master)).to_string();
        assert!(err.contains("format not available for codec atmos"), "{err}");
        assert!(err.contains("audio-alac-stereo-44100-16"), "{err}");
    }
}
