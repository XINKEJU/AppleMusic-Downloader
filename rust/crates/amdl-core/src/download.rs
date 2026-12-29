//! End-to-end single-song download pipeline (M3).
//!
//! Flow: metadata -> stream selection -> HLS download -> decrypt & mux.
//! Mirrors gamdl's `AppleMusicSongDownloader` for the audio path, without
//! tagging/cover embedding (those land with the M4/M5 orchestration layer).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::enums::SongCodec;
use crate::error::ApiError;
use crate::hls;
use crate::interface::{
    get_stream_info, get_widevine_decryption_key, WidevineCdm,
};
use crate::wrapper::WrapperApi;

/// Metadata needed to name the output file and (later) write tags.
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
    let num_field = |key: &str| -> u32 {
        attrs
            .get(key)
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32
    };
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
        .map(|u| u.replace("{w}x{h}", "3000x3000"));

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

/// Replace characters that are illegal in file names on any supported OS.
pub fn sanitize_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        "_".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Default output path: `{album_artist}/{album}/{track:02d} {title}.m4a`
/// (or `{artist}/Unknown Album/{title}.m4a` when there is no album).
pub fn default_output_path(meta: &SongMeta, output_dir: &Path) -> PathBuf {
    let folder = if meta.album.is_empty() {
        PathBuf::from(sanitize_component(&meta.artist)).join("Unknown Album")
    } else {
        PathBuf::from(sanitize_component(&meta.album_artist))
            .join(sanitize_component(&meta.album))
    };
    let file = if meta.album.is_empty() || meta.track_number == 0 {
        format!("{}.m4a", sanitize_component(&meta.title))
    } else if meta.disc_total > 1 {
        format!(
            "{}-{:02} {}.m4a",
            meta.disc_number,
            meta.track_number,
            sanitize_component(&meta.title)
        )
    } else {
        format!(
            "{:02} {}.m4a",
            meta.track_number,
            sanitize_component(&meta.title)
        )
    };
    output_dir.join(folder).join(file)
}

/// Optional context for decrypting the stream.
pub struct DownloadContext<'a> {
    pub cdm: Option<&'a dyn WidevineCdm>,
    pub wrapper: Option<&'a WrapperApi>,
}

/// Download one song: stream selection, HLS fetch, decrypt and mux.
///
/// `on_progress(completed_segments, total_segments)` reports HLS progress.
pub async fn download_song<F>(
    api: &AppleMusicApi,
    ctx: &DownloadContext<'_>,
    song_id: &str,
    codec: SongCodec,
    output_dir: &Path,
    on_progress: F,
) -> Result<DownloadedSong, ApiError>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let song = api.get_song(song_id).await?;
    let meta = parse_song_meta(&song)?;

    let webplayback = if codec.is_web() {
        Some(api.get_webplayback(song_id, false).await?)
    } else {
        None
    };
    let stream = get_stream_info(
        api,
        song_id,
        false,
        codec,
        webplayback.as_ref(),
        None,
    )
    .await?;

    // Decide how the stream will be decrypted *before* downloading so a
    // missing CDM / wrapper fails fast instead of after a full transfer.
    enum DecryptPlan {
        DrmFree,
        Widevine { pssh: String },
        FairPlay { key: String },
    }
    let plan = if stream.drm_free {
        DecryptPlan::DrmFree
    } else if let Some(pssh) = stream.widevine_pssh.clone() {
        if ctx.cdm.is_none() {
            return Err(ApiError::Invalid(
                "stream is Widevine protected but no CDM (.wvd) was configured".into(),
            ));
        }
        DecryptPlan::Widevine { pssh }
    } else if let Some(key) = stream.fairplay_key.clone() {
        if ctx.wrapper.is_none() {
            return Err(ApiError::Invalid(
                "stream is FairPlay protected but no wrapper was configured".into(),
            ));
        }
        DecryptPlan::FairPlay { key }
    } else {
        return Err(ApiError::Invalid(
            "stream is encrypted but carries no Widevine PSSH or FairPlay key".into(),
        ));
    };

    let final_path = default_output_path(&meta, output_dir);
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    // Stage the downloaded (possibly encrypted) stream next to the target so
    // the final move is atomic and the temp file is easy to clean up.
    let staging = final_path.with_extension(format!("{}.part", codec.as_str()));
    let progress = Arc::new(on_progress);
    let progress_cb = {
        let progress = Arc::clone(&progress);
        move |done: u64, total: u64| progress(done, total)
    };

    let summary = hls::download_stream(
        api.client(),
        &stream.stream_url,
        &staging,
        8,
        progress_cb,
    )
    .await?;

    if matches!(plan, DecryptPlan::DrmFree) {
        tokio::fs::rename(&staging, &final_path).await?;
        return Ok(DownloadedSong {
            path: final_path,
            meta,
            codec: stream.codec.clone(),
            segments: summary.segments,
            bytes: summary.bytes,
        });
    }

    let staging_str = staging.to_string_lossy().to_string();
    let final_str = final_path.to_string_lossy().to_string();

    match plan {
        DecryptPlan::DrmFree => unreachable!(),
        DecryptPlan::Widevine { pssh } => {
            let cdm = ctx.cdm.expect("cdm checked above");
            let key = get_widevine_decryption_key(api, cdm, &pssh, song_id, false).await?;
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
            let wrapper = ctx.wrapper.expect("wrapper checked above");
            let host = wrapper.decrypt_host.clone();
            let port = wrapper.decrypt_port;
            let track_id = song_id.to_string();
            let single_key = stream.use_single_content_key;
            let staging_clone = staging_str.clone();
            let final_clone = final_str.clone();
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

    let _ = tokio::fs::remove_file(&staging).await;
    let bytes = tokio::fs::metadata(&final_path).await?.len();

    Ok(DownloadedSong {
        path: final_path,
        meta,
        codec: stream.codec.clone(),
        segments: summary.segments,
        bytes,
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
            Some("https://is1-ssl.mzstatic.com/image/thumb/x/3000x3000bb.jpg")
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

    #[test]
    fn builds_default_output_path() {
        let meta = parse_song_meta(&sample_song()).unwrap();
        let path = default_output_path(&meta, Path::new("/tmp/out"));
        assert_eq!(
            path,
            PathBuf::from("/tmp/out/周杰伦/叶惠美/03 晴天.m4a")
        );
    }

    #[test]
    fn multi_disc_uses_disc_prefix() {
        let mut song = sample_song();
        song["data"][0]["relationships"]["albums"]["data"][0]["attributes"]["discCount"] = json!(2);
        let meta = parse_song_meta(&song).unwrap();
        let path = default_output_path(&meta, Path::new("/tmp/out"));
        assert!(path.ends_with("1-03 晴天.m4a"), "{path:?}");
    }

    #[test]
    fn no_album_falls_back_to_unknown_album() {
        let mut song = sample_song();
        song["data"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("albumName");
        song["data"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("trackNumber");
        let meta = parse_song_meta(&song).unwrap();
        let path = default_output_path(&meta, Path::new("/tmp/out"));
        assert_eq!(path, PathBuf::from("/tmp/out/周杰伦/Unknown Album/晴天.m4a"));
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
        let summary = hls::download_stream(api.client(), &stream.stream_url, &out, 8, |_, _| {})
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

    #[test]
    fn sanitizes_illegal_characters() {
        assert_eq!(sanitize_component("a/b:c*d?e\"f<g>h|i"), "a_b_c_d_e_f_g_h_i");
        assert_eq!(sanitize_component("  name. "), "name");
        assert_eq!(sanitize_component(""), "_");
    }
}
