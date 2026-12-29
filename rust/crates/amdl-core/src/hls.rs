//! HLS (m3u8) downloader: init segment + media segments with optional
//! AES-128 decryption, replacing yt-dlp's `HlsFD` for Apple Music streams.
//!
//! Apple Music media playlists use fMP4 segments (`#EXT-X-MAP` + `.m4s`).
//! DRM streams (Widevine / FairPlay, `METHOD=SAMPLE-AES*`) are downloaded
//! verbatim and decrypted later by `amdl-mux`; only plain `METHOD=AES-128`
//! streams are decrypted here.

use std::path::Path;
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use url::Url;

use crate::error::ApiError;

/// A key declaration attached to a segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsKey {
    pub method: String,
    pub uri: Option<String>,
    pub iv: Option<[u8; 16]>,
}

/// One media segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSegment {
    pub uri: String,
    pub byte_range: Option<(u64, Option<u64>)>,
    pub key: Option<HlsKey>,
    /// Media sequence number (used as the default AES-128 IV).
    pub sequence: u64,
}

/// A parsed media playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaPlaylist {
    pub init: Option<String>,
    /// `#EXT-X-MAP` `BYTERANGE` — without it the init URI points at the
    /// whole media file and downloading it wholesale doubles the output.
    pub init_byte_range: Option<(u64, Option<u64>)>,
    pub segments: Vec<HlsSegment>,
    /// Present when the playlist is a master playlist.
    pub variants: Vec<(String, u64)>,
}

/// Progress snapshot emitted while a stream is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlsProgress {
    pub completed_segments: u64,
    pub total_segments: u64,
    pub downloaded_bytes: u64,
    /// Total size when it could be determined up front (HEAD / byte ranges),
    /// otherwise 0.
    pub total_bytes: u64,
}

/// Result of a completed stream download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSummary {
    pub segments: usize,
    pub bytes: u64,
    /// False when the URL pointed at a single file rather than a playlist.
    pub playlist: bool,
}

fn resolve(base: &str, uri: &str) -> String {
    match Url::parse(base).and_then(|b| b.join(uri)) {
        Ok(u) => u.to_string(),
        Err(_) => uri.to_string(),
    }
}

/// Resolve a media-playlist URI. Apple's music-video CDN authorises fragments
/// through the `accessKey` query attached to the media playlist URL; relative
/// fragment/init URIs carry no query, so without inheriting it every fragment
/// request is rejected with 403.
fn resolve_media_uri(base_url: &str, uri: &str) -> String {
    let resolved = resolve(base_url, uri);
    if uri.contains("://") || uri.starts_with("//") {
        return resolved;
    }
    let Ok(base) = Url::parse(base_url) else {
        return resolved;
    };
    let Some(query) = base.query().filter(|q| !q.is_empty()) else {
        return resolved;
    };
    let Ok(mut target) = Url::parse(&resolved) else {
        return resolved;
    };
    if target.query().is_some() {
        return resolved;
    }
    target.set_query(Some(query));
    target.to_string()
}

fn parse_iv(raw: &str) -> Option<[u8; 16]> {
    let hex = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
    if hex.len() > 32 || hex.is_empty() {
        return None;
    }
    let padded = format!("{hex:0>32}");
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&padded[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn parse_byterange(raw: &str) -> Option<(u64, Option<u64>)> {
    let mut parts = raw.splitn(2, '@');
    let len: u64 = parts.next()?.trim().parse().ok()?;
    let offset = parts.next().and_then(|s| s.trim().parse().ok());
    Some((len, offset))
}

fn attr(attrs: &[(String, String)], key: &str) -> Option<String> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
}

/// Parse a media (or master) playlist. Relative URIs are resolved against
/// `base_url`.
pub fn parse_media_playlist(content: &str, base_url: &str) -> MediaPlaylist {
    let mut out = MediaPlaylist::default();
    let mut current_key: Option<HlsKey> = None;
    let mut pending_range: Option<(u64, Option<u64>)> = None;
    let mut pending_variant: Option<(String, u64)> = None;
    let mut media_sequence: u64 = 0;
    let mut next_sequence: Option<u64> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if let Ok(v) = rest.trim().parse::<u64>() {
                media_sequence = v;
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = crate::m3u8::parse_attributes(rest);
            if let Some(uri) = attr(&attrs, "URI") {
                out.init = Some(resolve_media_uri(base_url, &uri));
                out.init_byte_range = attr(&attrs, "BYTERANGE")
                    .as_deref()
                    .and_then(parse_byterange);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            let attrs = crate::m3u8::parse_attributes(rest);
            match attr(&attrs, "METHOD").as_deref() {
                Some("NONE") | None => current_key = None,
                Some(method) => {
                    current_key = Some(HlsKey {
                        method: method.to_string(),
                        uri: attr(&attrs, "URI").map(|u| resolve(base_url, &u)),
                        iv: attr(&attrs, "IV").as_deref().and_then(parse_iv),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_range = parse_byterange(rest);
        } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = crate::m3u8::parse_attributes(rest);
            let bandwidth = attr(&attrs, "AVERAGE-BANDWIDTH")
                .or_else(|| attr(&attrs, "BANDWIDTH"))
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            pending_variant = Some((String::new(), bandwidth));
        } else if line.starts_with('#') {
            continue;
        } else if let Some((_, bandwidth)) = pending_variant.take() {
            out.variants.push((resolve(base_url, line), bandwidth));
        } else {
            let sequence = next_sequence.take().unwrap_or(media_sequence);
            out.segments.push(HlsSegment {
                uri: resolve_media_uri(base_url, line),
                byte_range: pending_range.take(),
                key: current_key.clone(),
                sequence,
            });
            next_sequence = Some(sequence + 1);
        }
    }
    out
}

fn iv_for_segment(key: &HlsKey, sequence: u64) -> [u8; 16] {
    match key.iv {
        Some(iv) => iv,
        None => {
            let mut iv = [0u8; 16];
            iv[8..].copy_from_slice(&sequence.to_be_bytes());
            iv
        }
    }
}

fn decrypt_aes128(data: Vec<u8>, key: &[u8; 16], iv: &[u8; 16]) -> Result<Vec<u8>, ApiError> {
    use aes::Aes128;
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut, KeyIvInit};

    let mut buf = data;
    let plain = cbc::Decryptor::<Aes128>::new(key.into(), iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|_| ApiError::Invalid("hls: AES-128 decrypt failed".into()))?;
    Ok(plain.to_vec())
}

async fn fetch_bytes(
    client: &reqwest::Client,
    url: &str,
    range: Option<(u64, Option<u64>)>,
) -> Result<Vec<u8>, ApiError> {
    let mut req = client.get(url);
    if let Some((len, offset)) = range {
        let start = offset.unwrap_or(0);
        req = req.header("Range", format!("bytes={}-{}", start, start + len - 1));
    }
    let resp = req.send().await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(ApiError::Status {
            status: status.as_u16(),
            message: body,
        });
    }
    let bytes = resp.bytes().await?;
    if let Some((len, _)) = range {
        // A server that ignores `Range` and returns 200 with the whole file
        // would silently corrupt the fMP4 stream; fail loudly instead.
        if status != reqwest::StatusCode::PARTIAL_CONTENT || bytes.len() as u64 != len {
            return Err(ApiError::Invalid(format!(
                "hls: byte range request for {url} returned {} bytes (expected {len})",
                bytes.len()
            )));
        }
    }
    Ok(bytes.to_vec())
}

/// Download an HLS stream (or a direct media file) to `output`.
///
/// `on_progress` is called after each segment is written in order.
pub async fn download_stream<F>(
    client: &reqwest::Client,
    url: &str,
    output: &Path,
    concurrency: usize,
    on_progress: F,
) -> Result<DownloadSummary, ApiError>
where
    F: Fn(HlsProgress) + Send + Sync,
{
    download_stream_inner(client, url, output, concurrency.max(1), &on_progress, 0).await
}

/// Best-effort total size: byte-range segments contribute their declared
/// length, others are probed with a HEAD request. Returns `None` when any
/// size is unknown so callers never show a misleading denominator.
async fn estimate_total_bytes(
    client: &reqwest::Client,
    playlist: &MediaPlaylist,
    init_bytes: u64,
) -> Option<u64> {
    let mut pending = futures_util::stream::FuturesUnordered::new();
    for seg in &playlist.segments {
        let uri = seg.uri.clone();
        let range_len = seg.byte_range.map(|(len, _)| len);
        pending.push(async move {
            if let Some(len) = range_len {
                return Some(len);
            }
            let resp = client
                .head(&uri)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            resp.content_length()
        });
    }
    let mut total = init_bytes;
    while let Some(size) = pending.next().await {
        total += size?;
    }
    Some(total)
}

async fn download_stream_inner<F>(
    client: &reqwest::Client,
    url: &str,
    output: &Path,
    concurrency: usize,
    on_progress: &F,
    depth: usize,
) -> Result<DownloadSummary, ApiError>
where
    F: Fn(HlsProgress) + Send + Sync + ?Sized,
{
    let resp = client.get(url).send().await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(ApiError::Status {
            status: status.as_u16(),
            message: body,
        });
    }
    let body = resp.bytes().await?;

    if !body.starts_with(b"#EXTM3U") {
        if let Some(parent) = output.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(output, &body).await?;
        let bytes = body.len() as u64;
        on_progress(HlsProgress {
            completed_segments: 1,
            total_segments: 1,
            downloaded_bytes: bytes,
            total_bytes: bytes,
        });
        return Ok(DownloadSummary {
            segments: 1,
            bytes,
            playlist: false,
        });
    }

    let text = String::from_utf8_lossy(&body);
    let playlist = parse_media_playlist(&text, url);

    if playlist.segments.is_empty() {
        if let Some((variant_uri, _)) = playlist.variants.iter().max_by_key(|(_, bw)| *bw) {
            if depth >= 2 {
                return Err(ApiError::Invalid(
                    "hls: nested master playlist is too deep".into(),
                ));
            }
            return Box::pin(download_stream_inner(
                client,
                variant_uri,
                output,
                concurrency,
                on_progress,
                depth + 1,
            ))
            .await;
        }
        return Err(ApiError::Invalid(
            "hls: playlist contains no segments".into(),
        ));
    }

    if let Some(parent) = output.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    // Resolve AES-128 keys up front (they are small and shared).
    let mut key_bytes: std::collections::HashMap<String, [u8; 16]> =
        std::collections::HashMap::new();
    for seg in &playlist.segments {
        if let Some(key) = &seg.key {
            if key.method.eq_ignore_ascii_case("AES-128") {
                if let Some(uri) = &key.uri {
                    if !key_bytes.contains_key(uri) {
                        let raw = fetch_bytes(client, uri, None).await?;
                        if raw.len() != 16 {
                            return Err(ApiError::Invalid(format!(
                                "hls: AES-128 key at {uri} has {} bytes, expected 16",
                                raw.len()
                            )));
                        }
                        let mut k = [0u8; 16];
                        k.copy_from_slice(&raw);
                        key_bytes.insert(uri.clone(), k);
                    }
                } else {
                    return Err(ApiError::Invalid("hls: AES-128 key without URI".into()));
                }
            }
        }
    }

    let init_data = match &playlist.init {
        Some(init_url) => Some(fetch_bytes(client, init_url, playlist.init_byte_range).await?),
        None => None,
    };

    let total = playlist.segments.len() as u64;
    let init_len = init_data.as_ref().map(|d| d.len() as u64).unwrap_or(0);
    let total_bytes = estimate_total_bytes(client, &playlist, init_len)
        .await
        .unwrap_or(0);
    let key_bytes = Arc::new(key_bytes);
    let mut file = tokio::fs::File::create(output).await?;
    let mut written = 0u64;
    {
        use tokio::io::AsyncWriteExt;
        if let Some(init) = &init_data {
            file.write_all(init).await?;
            written += init.len() as u64;
        }
    }

    let client_ref = client;
    let mut stream = stream::iter(playlist.segments.into_iter().map(|seg| {
        let key_bytes = Arc::clone(&key_bytes);
        async move {
            let mut data = fetch_bytes(client_ref, &seg.uri, seg.byte_range).await?;
            if let Some(key) = &seg.key {
                if key.method.eq_ignore_ascii_case("AES-128") {
                    let uri = key
                        .uri
                        .as_ref()
                        .ok_or_else(|| ApiError::Invalid("hls: AES-128 key without URI".into()))?;
                    let key_material = key_bytes.get(uri).ok_or_else(|| {
                        ApiError::Invalid(format!("hls: missing key material for {uri}"))
                    })?;
                    let iv = iv_for_segment(key, seg.sequence);
                    data = decrypt_aes128(data, key_material, &iv)?;
                }
            }
            Ok::<_, ApiError>((seg.sequence, data))
        }
    }))
    .buffered(concurrency);

    use tokio::io::AsyncWriteExt;
    let mut completed = 0u64;
    while let Some(item) = stream.next().await {
        let (_, data) = item?;
        file.write_all(&data).await?;
        written += data.len() as u64;
        completed += 1;
        on_progress(HlsProgress {
            completed_segments: completed,
            total_segments: total,
            downloaded_bytes: written,
            total_bytes,
        });
    }
    file.flush().await?;

    Ok(DownloadSummary {
        segments: total as usize,
        bytes: written,
        playlist: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://audio-ssl.itunes.apple.com/abc/def/audio.m3u8";

    #[test]
    fn parses_init_map_and_relative_segments() {
        let content = "#EXTM3U\n\
#EXT-X-VERSION:7\n\
#EXT-X-MAP:URI=\"init.mp4\"\n\
#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:;base64,AAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n\
#EXTINF:4.0,\n\
seg1.m4s\n\
#EXTINF:4.0,\n\
seg2.m4s\n\
#EXT-X-ENDLIST\n";
        let p = parse_media_playlist(content, BASE);
        assert_eq!(
            p.init.as_deref(),
            Some("https://audio-ssl.itunes.apple.com/abc/def/init.mp4")
        );
        assert_eq!(p.segments.len(), 2);
        assert_eq!(
            p.segments[0].uri,
            "https://audio-ssl.itunes.apple.com/abc/def/seg1.m4s"
        );
        assert_eq!(p.init_byte_range, None);
        assert_eq!(p.segments[0].sequence, 0);
        assert_eq!(p.segments[1].sequence, 1);
        let key = p.segments[0].key.as_ref().unwrap();

        assert_eq!(key.method, "SAMPLE-AES-CTR");
        assert_eq!(key.uri.as_deref(), Some("data:;base64,AAAA"),);
    }

    #[test]
    fn parses_aes128_key_with_iv_and_byterange() {
        let content = "#EXTM3U\n\
#EXT-X-MEDIA-SEQUENCE:7\n\
#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x000102030405060708090a0b0c0d0e0f\n\
#EXT-X-BYTERANGE:100@0\n\
#EXTINF:4.0,\n\
media.mp4\n\
#EXT-X-BYTERANGE:50@100\n\
#EXTINF:4.0,\n\
media.mp4\n";
        let p = parse_media_playlist(content, BASE);
        assert_eq!(p.segments.len(), 2);
        let key = p.segments[0].key.as_ref().unwrap();
        assert_eq!(key.method, "AES-128");
        assert_eq!(
            key.uri.as_deref(),
            Some("https://audio-ssl.itunes.apple.com/abc/def/key.bin")
        );
        assert_eq!(
            key.iv,
            Some([
                0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
                0x0e, 0x0f
            ])
        );
        assert_eq!(p.segments[0].byte_range, Some((100, Some(0))));
        assert_eq!(p.segments[1].byte_range, Some((50, Some(100))));
        assert_eq!(p.segments[0].sequence, 7);
        assert_eq!(p.segments[1].sequence, 8);
    }

    #[test]
    fn parses_init_map_byterange() {
        // Apple Music web-playback playlists put the moov init segment inside
        // the same file as the encrypted media via EXT-X-MAP BYTERANGE.
        let content = "#EXTM3U\n\
#EXT-X-MAP:URI=\"mzaf_A157522017.rmhq.aac.wa.mp4\",BYTERANGE=\"1006@0\"\n\
#EXTINF:9.98458,\n\
#EXT-X-BYTERANGE:390400@1006\n\
mzaf_A157522017.rmhq.aac.wa.mp4\n";
        let p = parse_media_playlist(content, BASE);
        assert_eq!(
            p.init.as_deref(),
            Some("https://audio-ssl.itunes.apple.com/abc/def/mzaf_A157522017.rmhq.aac.wa.mp4")
        );
        assert_eq!(p.init_byte_range, Some((1006, Some(0))));
        assert_eq!(p.segments.len(), 1);
        assert_eq!(p.segments[0].byte_range, Some((390400, Some(1006))));
    }

    #[test]
    fn inherits_playlist_query_for_relative_media_uris() {
        // Apple's mvod CDN signs the media playlist URL with `accessKey` and
        // rejects fragment requests that omit it.
        let base = "https://mvod.itunes.apple.com/abc/P1.m3u8?accessKey=xyz&a=1";
        let content = "#EXTM3U\n\
#EXT-X-MAP:URI=\"init.mp4\"\n\
#EXTINF:4.0,\n\
seg1.m4s\n\
#EXTINF:4.0,\n\
https://cdn.example/abs.m4s\n\
#EXTINF:4.0,\n\
seg2.m4s?token=own\n";
        let p = parse_media_playlist(content, base);
        assert_eq!(
            p.init.as_deref(),
            Some("https://mvod.itunes.apple.com/abc/init.mp4?accessKey=xyz&a=1")
        );
        assert_eq!(
            p.segments[0].uri,
            "https://mvod.itunes.apple.com/abc/seg1.m4s?accessKey=xyz&a=1"
        );
        assert_eq!(p.segments[1].uri, "https://cdn.example/abs.m4s");
        assert_eq!(
            p.segments[2].uri,
            "https://mvod.itunes.apple.com/abc/seg2.m4s?token=own"
        );
        // Without a base query nothing changes.
        let plain = parse_media_playlist(content, "https://aod.example/abc/P1.m3u8");
        assert_eq!(plain.segments[0].uri, "https://aod.example/abc/seg1.m4s");
    }

    #[test]
    fn default_iv_uses_media_sequence() {
        let key = HlsKey {
            method: "AES-128".into(),
            uri: None,
            iv: None,
        };
        let iv = iv_for_segment(&key, 0x0102);
        assert_eq!(&iv[..14], &[0u8; 14]);
        assert_eq!(&iv[14..], &[0x01, 0x02]);
    }

    #[test]
    fn method_none_clears_key() {
        let content = "#EXTM3U\n\
#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n\
#EXTINF:4.0,\n\
a.m4s\n\
#EXT-X-KEY:METHOD=NONE\n\
#EXTINF:4.0,\n\
b.m4s\n";
        let p = parse_media_playlist(content, BASE);
        assert!(p.segments[0].key.is_some());
        assert!(p.segments[1].key.is_none());
    }

    #[test]
    fn parses_master_playlist_variants() {
        let content = "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=1000,AVERAGE-BANDWIDTH=900\n\
low.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=2000,AVERAGE-BANDWIDTH=1800\n\
high.m3u8\n";
        let p = parse_media_playlist(content, BASE);
        assert!(p.segments.is_empty());
        assert_eq!(p.variants.len(), 2);
        let best = p.variants.iter().max_by_key(|(_, bw)| *bw).unwrap();
        assert!(best.0.ends_with("high.m3u8"));
        assert_eq!(best.1, 1800);
    }

    #[test]
    fn parses_iv_without_leading_zeros() {
        assert_eq!(
            parse_iv("0x1"),
            Some([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
        );
    }

    #[test]
    fn aes128_round_trip_decrypts_padded_segment() {
        use aes::Aes128;
        use cbc::cipher::block_padding::Pkcs7;
        use cbc::cipher::{BlockEncryptMut, KeyIvInit};

        let key = [7u8; 16];
        let iv = [9u8; 16];
        let plain = b"hello hls segment".to_vec();
        let mut buf = plain.clone();
        buf.resize(plain.len() + 16, 0);
        let len = cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buf, plain.len())
            .unwrap()
            .len();
        buf.truncate(len);
        let out = decrypt_aes128(buf, &key, &iv).unwrap();
        assert_eq!(out, plain);
    }

    #[tokio::test]
    async fn fetch_bytes_rejects_server_ignoring_range() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let body = b"0123456789";
            for full_body in [true, false] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req = [0u8; 4096];
                let _ = sock.read(&mut req).await.unwrap();
                if full_body {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    sock.write_all(head.as_bytes()).await.unwrap();
                    sock.write_all(body).await.unwrap();
                } else {
                    let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-5/10\r\nContent-Length: 4\r\nConnection: close\r\n\r\n";
                    sock.write_all(head.as_bytes()).await.unwrap();
                    sock.write_all(&body[2..6]).await.unwrap();
                }
            }
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/media.mp4");
        let err = fetch_bytes(&client, &url, Some((4, Some(2))))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expected 4"), "{err}");
        assert_eq!(
            fetch_bytes(&client, &url, Some((4, Some(2))))
                .await
                .unwrap(),
            b"2345"
        );
        server.await.unwrap();
    }
}
