//! URL classification and collection traversal (albums, playlists, music
//! videos), mirroring gamdl's `AppleMusicInterface.get_media_from_url` plus
//! the explicit playlist pagination from `amdl.core_downloader`.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::enums::ArtistMediaType;
use crate::error::ApiError;
use crate::template::PlaylistTags;

/// Media types recognised in Apple Music URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Song,
    MusicVideo,
    Album,
    Playlist,
    Artist,
    Post,
}

impl MediaKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Song => "song",
            Self::MusicVideo => "music-video",
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Artist => "artist",
            Self::Post => "post",
        }
    }
}

/// Result of parsing a user-supplied URL or bare id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlInfo {
    pub kind: MediaKind,
    pub id: String,
    pub is_library: bool,
    /// Set when an album URL carries `?i=<song id>` (selects that song).
    pub sub_id: Option<String>,
}

fn catalog_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^https://(?:classical\.)?music\.apple\.com/([a-z]{2})/(artist|album|playlist|song|music-video|post)(?:/[^\s/?]+)?/([0-9]+|pl\.[0-9a-z]{32}|pl\.u-[a-zA-Z0-9]+)",
        )
        .expect("valid catalog URL regex")
    })
}

fn library_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^https://(?:classical\.)?music\.apple\.com(?:/[a-z]{2})?/library/(playlist|albums|songs|music-videos)/([pli]\.[a-zA-Z0-9]+)",
        )
        .expect("valid library URL regex")
    })
}

/// Parse a bare numeric song id or an Apple Music URL.
///
/// Supported shapes mirror gamdl's `VALID_URL_PATTERN`:
/// - `535824738`
/// - `https://music.apple.com/cn/song/晴天/535824738`
/// - `https://music.apple.com/cn/album/叶惠美/535825000?i=535824738` (song)
/// - `https://music.apple.com/cn/album/叶惠美/535825000` (album)
/// - `https://music.apple.com/cn/playlist/pl.0123456789abcdef0123456789abcdef`
/// - `https://music.apple.com/cn/music-video/name/123456789`
/// - `https://music.apple.com/library/playlist/p.12345abc`
/// - `https://music.apple.com/us/library/albums/l.12345abc`
pub fn parse_url(input: &str) -> Option<UrlInfo> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(UrlInfo {
            kind: MediaKind::Song,
            id: trimmed.to_string(),
            is_library: false,
            sub_id: None,
        });
    }

    if let Some(caps) = catalog_re().captures(trimmed) {
        let kind = match caps.get(2)?.as_str() {
            "song" => MediaKind::Song,
            "music-video" => MediaKind::MusicVideo,
            "album" => MediaKind::Album,
            "playlist" => MediaKind::Playlist,
            "artist" => MediaKind::Artist,
            "post" => MediaKind::Post,
            _ => return None,
        };
        let id = caps.get(3)?.as_str().to_string();
        let sub_id = url::Url::parse(trimmed).ok().and_then(|url| {
            url.query_pairs()
                .find(|(k, _)| k == "i")
                .map(|(_, v)| v.to_string())
                .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        });
        if let Some(sub_id) = sub_id {
            return Some(UrlInfo {
                kind: MediaKind::Song,
                id: sub_id,
                is_library: false,
                sub_id: None,
            });
        }
        return Some(UrlInfo {
            kind,
            id,
            is_library: false,
            sub_id: None,
        });
    }

    if let Some(caps) = library_re().captures(trimmed) {
        let kind = match caps.get(1)?.as_str() {
            "playlist" => MediaKind::Playlist,
            "albums" => MediaKind::Album,
            "songs" => MediaKind::Song,
            "music-videos" => MediaKind::MusicVideo,
            _ => return None,
        };
        return Some(UrlInfo {
            kind,
            id: caps.get(2)?.as_str().to_string(),
            is_library: true,
            sub_id: None,
        });
    }

    None
}

/// One playable entry resolved from a URL or collection.
#[derive(Debug, Clone)]
pub struct TrackRef {
    pub id: String,
    pub kind: MediaKind,
    pub is_library: bool,
    pub playlist: Option<PlaylistTags>,
    /// Track-level AMP metadata (used for logging / error titles).
    pub metadata: Option<Value>,
}

impl TrackRef {
    pub fn title(&self) -> String {
        self.metadata
            .as_ref()
            .and_then(|m| m.pointer("/attributes/name"))
            .and_then(|v| v.as_str())
            .unwrap_or(&self.id)
            .to_string()
    }
}

fn track_kind(track: &Value) -> MediaKind {
    match track.get("type").and_then(|v| v.as_str()) {
        Some("songs") | Some("library-songs") => MediaKind::Song,
        Some("music-videos") | Some("library-music-videos") => MediaKind::MusicVideo,
        _ => MediaKind::Song,
    }
}

/// Callback receiving playlist parse-progress snapshots shaped
/// `{"completed": n, "total": m|null, "current_title": "..."}`.
///
/// Mirrors the `on_parse_progress` callback in the legacy Python task manager
/// (`src/amdl/task_manager.py`), which the frontend queue renders while a
/// playlist is being resolved.
pub type ParseProgress<'a> = &'a (dyn Fn(Value) + Send + Sync);

/// Build playlist tags for the track at zero-based `index` (the template
/// field `{playlist_track}` is one-based, matching gamdl).
pub fn playlist_tags_from_metadata(playlist_meta: &Value, index: usize) -> PlaylistTags {
    let attrs = playlist_meta.get("attributes");
    let artist = attrs
        .and_then(|a| a.get("curatorName"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| Some("Unknown".into()));
    let playlist_id = attrs
        .and_then(|a| a.pointer("/playParams/id"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            playlist_meta
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
    let title = attrs
        .and_then(|a| a.get("name"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    PlaylistTags {
        artist,
        playlist_id,
        title,
        track: (index + 1) as u32,
    }
}

fn track_count(meta: &Value) -> Option<usize> {
    meta.pointer("/attributes/trackCount")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
}

fn tracks_from_meta(meta: &Value) -> Vec<Value> {
    meta.pointer("/relationships/tracks/data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// Follow every `next` page of `data[0].relationships.tracks`, replacing the
/// `tracks.data` array with the complete list and verifying `trackCount`.
pub async fn hydrate_playlist_tracks(
    api: &AppleMusicApi,
    response: &mut Value,
    log: &(dyn Fn(String) + Send + Sync),
) -> Result<usize, ApiError> {
    let playlist = response
        .pointer("/data/0")
        .ok_or_else(|| ApiError::Invalid("playlist response has no data[0]".into()))?;
    let playlist_id = playlist
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("?")
        .to_string();
    let expected = track_count(playlist);

    let tracks_rel = playlist
        .pointer("/relationships/tracks")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let mut tracks: Vec<Value> = tracks_rel
        .get("data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    log(format!(
        "Playlist \"{playlist_id}\": first page has {} tracks (expected total: {})",
        tracks.len(),
        expected
            .map(|n| n.to_string())
            .unwrap_or_else(|| "unknown".into())
    ));

    let mut next_uri = tracks_rel
        .get("next")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut seen: HashSet<String> = HashSet::new();
    let mut pages = 1usize;
    while let Some(uri) = next_uri.take() {
        if !seen.insert(uri.clone()) {
            return Err(ApiError::Invalid(format!(
                "playlist pagination cursor repeated: {uri}"
            )));
        }
        let page = api.get_playlist_page(&uri).await?;
        let page_tracks = page
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        tracks.extend(page_tracks);
        pages += 1;
        next_uri = page
            .get("next")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        log(format!(
            "Playlist \"{playlist_id}\": loaded page {pages}, {} tracks so far",
            tracks.len()
        ));
    }

    let loaded = tracks.len();
    if let Some(expected) = expected {
        if loaded != expected {
            return Err(ApiError::Invalid(format!(
                "playlist pagination incomplete for \"{playlist_id}\": loaded {loaded} of {expected} tracks after {pages} page(s)"
            )));
        }
    }
    log(format!(
        "Playlist \"{playlist_id}\": pagination complete, {loaded}/{} tracks loaded",
        expected
            .map(|n| n.to_string())
            .unwrap_or_else(|| "?".into())
    ));

    if let Some(tracks_rel) = response
        .pointer_mut("/data/0/relationships/tracks")
        .and_then(|v| v.as_object_mut())
    {
        tracks_rel.insert("data".into(), Value::Array(tracks));
        tracks_rel.insert("next".into(), Value::Null);
    }
    Ok(loaded)
}

fn report_parsing(progress: Option<ParseProgress<'_>>, payload: &Value) {
    if let Some(report) = progress {
        report(payload.clone());
    }
}

/// Expand an album response into track references, validating `trackCount`.
fn album_tracks_from_response(
    response: &Value,
    album_id: &str,
    is_library: bool,
    log: &(dyn Fn(String) + Send + Sync),
) -> Result<Vec<TrackRef>, ApiError> {
    let album = response
        .pointer("/data/0")
        .ok_or_else(|| ApiError::Invalid(format!("album {album_id} not found in response")))?;
    let tracks = tracks_from_meta(album);
    if tracks.is_empty() {
        return Err(ApiError::Invalid(format!("album {album_id} has no tracks")));
    }
    if let Some(expected) = track_count(album) {
        if tracks.len() != expected {
            return Err(ApiError::Invalid(format!(
                "album {album_id} track count mismatch: loaded {} of {expected}",
                tracks.len()
            )));
        }
    }
    log(format!(
        "Album \"{}\": {} track(s)",
        album
            .pointer("/attributes/name")
            .and_then(|v| v.as_str())
            .unwrap_or(album_id),
        tracks.len()
    ));
    Ok(tracks
        .into_iter()
        .filter_map(|track| {
            let id = track.get("id").and_then(|v| v.as_str())?.to_string();
            Some(TrackRef {
                id,
                kind: track_kind(&track),
                is_library,
                playlist: None,
                metadata: Some(track),
            })
        })
        .collect())
}

/// Follow `next` links on an artist relation/view, appending every page.
async fn collect_artist_items(
    api: &AppleMusicApi,
    artist: &Value,
    media_type: ArtistMediaType,
    artist_id: &str,
    log: &(dyn Fn(String) + Send + Sync),
) -> Result<Vec<Value>, ApiError> {
    let (relation_key, type_key) = media_type.path_key();
    let relation = artist
        .get(relation_key)
        .and_then(|r| r.get(type_key))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let mut items: Vec<Value> = relation
        .get("data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return Err(ApiError::Invalid(format!(
            "artist {artist_id} has no items for media type \"{}\"",
            media_type.as_str()
        )));
    }
    log(format!(
        "Artist \"{artist_id}\": first page has {} item(s) for {}",
        items.len(),
        media_type.as_str()
    ));

    let href_uri = relation
        .get("href")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut next_uri = relation
        .get("next")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut seen: HashSet<String> = HashSet::new();
    let mut pages = 1usize;
    while let Some(uri) = next_uri.take() {
        if !seen.insert(uri.clone()) {
            return Err(ApiError::Invalid(format!(
                "artist pagination cursor repeated: {uri}"
            )));
        }
        let page = api
            .get_extended_api_data(Some(&uri), &href_uri)
            .await?
            .ok_or_else(|| {
                ApiError::Invalid(format!("artist pagination returned no data for {uri}"))
            })?;
        let page_items = page
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        items.extend(page_items);
        pages += 1;
        next_uri = page
            .get("next")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        log(format!(
            "Artist \"{artist_id}\": loaded page {pages}, {} item(s) so far",
            items.len()
        ));
    }
    log(format!(
        "Artist \"{artist_id}\": pagination complete, {} item(s) loaded after {pages} page(s) for {}",
        items.len(),
        media_type.as_str()
    ));
    Ok(items)
}

/// Item title used in parse-progress snapshots.
fn item_title(item: &Value, fallback: &str) -> String {
    item.pointer("/attributes/name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Materialise a playlist's track list while reporting parse progress.
/// Split out from [`resolve_tracks`] so the progress contract can be tested
/// without network access.
fn playlist_tracks_from_meta(
    playlist_meta: &Value,
    is_library: bool,
    progress: Option<ParseProgress<'_>>,
) -> Vec<TrackRef> {
    let tracks = tracks_from_meta(playlist_meta);
    let total = tracks.len();
    report_parsing(
        progress,
        &serde_json::json!({"completed": 0, "total": total, "current_title": ""}),
    );
    let mut resolved = Vec::with_capacity(total);
    for (index, track) in tracks.iter().enumerate() {
        let Some(id) = track.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        resolved.push(TrackRef {
            id: id.to_string(),
            kind: track_kind(track),
            is_library,
            playlist: Some(playlist_tags_from_metadata(playlist_meta, index)),
            metadata: Some(track.clone()),
        });
        let title = track
            .pointer("/attributes/name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        report_parsing(
            progress,
            &serde_json::json!({
                "completed": resolved.len(),
                "total": total,
                "current_title": title,
            }),
        );
    }
    resolved
}

/// Resolve a parsed URL into the list of tracks to download.
///
/// When `progress` is supplied, playlist resolution reports item counts as
/// metadata arrives (catalog and library playlists only, matching the Python
/// implementation which skips albums, single songs and `?i=` sub-selections).
pub async fn resolve_tracks(
    api: &AppleMusicApi,
    info: &UrlInfo,
    log: &(dyn Fn(String) + Send + Sync),
    progress: Option<ParseProgress<'_>>,
) -> Result<Vec<TrackRef>, ApiError> {
    resolve_tracks_with(api, info, log, progress, None).await
}

/// Like [`resolve_tracks`] but carries the `--artist-auto-select` media type
/// for `artist` URLs.
///
/// Artist selection mirrors the original implementations:
/// - with `artist_auto_select = Some(type)`: use that media type and select
///   every item it returns (gamdl CLI auto-select);
/// - with `None`: use `main-albums` and select only the first item (the
///   non-interactive default of `amdl.core_downloader`, which passes no
///   artist prompt callbacks).
pub async fn resolve_tracks_with(
    api: &AppleMusicApi,
    info: &UrlInfo,
    log: &(dyn Fn(String) + Send + Sync),
    progress: Option<ParseProgress<'_>>,
    artist_auto_select: Option<ArtistMediaType>,
) -> Result<Vec<TrackRef>, ApiError> {
    match info.kind {
        MediaKind::Song => Ok(vec![TrackRef {
            id: info.id.clone(),
            kind: MediaKind::Song,
            is_library: info.is_library,
            playlist: None,
            metadata: None,
        }]),
        MediaKind::MusicVideo => Ok(vec![TrackRef {
            id: info.id.clone(),
            kind: MediaKind::MusicVideo,
            is_library: info.is_library,
            playlist: None,
            metadata: None,
        }]),
        MediaKind::Album => {
            let response = if info.is_library {
                api.get_library_album(&info.id).await?
            } else {
                api.get_album(&info.id).await?
            };
            album_tracks_from_response(&response, &info.id, info.is_library, log)
        }
        MediaKind::Playlist => {
            report_parsing(progress, &serde_json::json!({"completed": 0, "total": null, "current_title": ""}));
            let mut response = if info.is_library {
                api.get_library_playlist(&info.id).await?
            } else {
                api.get_playlist(&info.id, 100).await?
            };
            hydrate_playlist_tracks(api, &mut response, log).await?;
            let playlist_meta = response
                .pointer("/data/0")
                .ok_or_else(|| {
                    ApiError::Invalid(format!("playlist {} not found in response", info.id))
                })?
                .clone();
            Ok(playlist_tracks_from_meta(
                &playlist_meta,
                info.is_library,
                progress,
            ))
        }
        MediaKind::Post => {
            let response = api.get_uploaded_video(&info.id).await.map_err(|err| match err {
                ApiError::Status { status: 404, .. } => ApiError::NotFound(format!(
                    "uploaded video {} not found (it may have been deleted or is unavailable in this storefront)",
                    info.id
                )),
                other => other,
            })?;
            let data = response.pointer("/data/0").cloned().ok_or_else(|| {
                ApiError::NotFound(format!(
                    "uploaded video {} not found (it may have been deleted or is unavailable in this storefront)",
                    info.id
                ))
            })?;
            let title = item_title(&data, &info.id);
            log(format!("Post \"{title}\": uploaded video {}", info.id));
            Ok(vec![TrackRef {
                id: info.id.clone(),
                kind: MediaKind::Post,
                is_library: false,
                playlist: None,
                metadata: Some(data),
            }])
        }
        MediaKind::Artist => {
            report_parsing(progress, &serde_json::json!({"completed": 0, "total": null, "current_title": ""}));
            let response = api.get_artist(&info.id).await.map_err(|err| match err {
                ApiError::Status { status: 404, .. } => ApiError::NotFound(format!(
                    "artist {} not found (check the URL or storefront)",
                    info.id
                )),
                other => other,
            })?;
            let artist = response
                .pointer("/data/0")
                .cloned()
                .ok_or_else(|| ApiError::NotFound(format!("artist {} not found in response", info.id)))?;
            let artist_name = item_title(&artist, &info.id);
            let media_type = artist_auto_select.unwrap_or(ArtistMediaType::MainAlbums);
            log(format!(
                "Artist \"{artist_name}\": media type \"{}\" ({})",
                media_type.as_str(),
                if artist_auto_select.is_some() {
                    "auto-select"
                } else {
                    "default first item"
                }
            ));
            let items =
                collect_artist_items(api, &artist, media_type, &info.id, log).await?;
            let total = if artist_auto_select.is_some() {
                items.len()
            } else {
                1
            };
            let selected: Vec<Value> = if artist_auto_select.is_some() {
                items
            } else {
                items.into_iter().take(1).collect()
            };
            report_parsing(
                progress,
                &serde_json::json!({"completed": 0, "total": total, "current_title": ""}),
            );
            let mut resolved: Vec<TrackRef> = Vec::new();
            let mut processed = 0usize;
            for item in &selected {
                let item_id = item.get("id").and_then(|v| v.as_str()).ok_or_else(|| {
                    ApiError::Invalid(format!("artist item is missing an id: {item}"))
                })?;
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let title = item_title(item, item_id);
                match item_type {
                    "songs" | "library-songs" => resolved.push(TrackRef {
                        id: item_id.to_string(),
                        kind: MediaKind::Song,
                        is_library: false,
                        playlist: None,
                        metadata: Some(item.clone()),
                    }),
                    "albums" | "library-albums" => {
                        let album_response = api.get_album(item_id).await?;
                        let mut tracks = album_tracks_from_response(
                            &album_response,
                            item_id,
                            false,
                            log,
                        )?;
                        resolved.append(&mut tracks);
                    }
                    _ => resolved.push(TrackRef {
                        id: item_id.to_string(),
                        kind: MediaKind::MusicVideo,
                        is_library: false,
                        playlist: None,
                        metadata: Some(item.clone()),
                    }),
                }
                processed += 1;
                report_parsing(
                    progress,
                    &serde_json::json!({
                        "completed": processed,
                        "total": total,
                        "current_title": title,
                    }),
                );
            }
            if resolved.is_empty() {
                return Err(ApiError::Invalid(format!(
                    "artist {} resolved to no tracks",
                    info.id
                )));
            }
            log(format!(
                "Artist \"{artist_name}\": {total} item(s) -> {} track(s)",
                resolved.len()
            ));
            Ok(resolved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_bare_ids_and_song_urls() {
        let info = parse_url("535824738").unwrap();
        assert_eq!(info.kind, MediaKind::Song);
        assert_eq!(info.id, "535824738");
        assert!(!info.is_library);

        let info =
            parse_url("https://music.apple.com/cn/song/%E6%99%B4%E5%A4%A9/535824738").unwrap();
        assert_eq!(info.kind, MediaKind::Song);
        assert_eq!(info.id, "535824738");

        let info = parse_url(
            "https://music.apple.com/cn/album/%E5%8F%B6%E6%83%A0%E7%BE%8E/535825000?i=535824738",
        )
        .unwrap();
        assert_eq!(info.kind, MediaKind::Song);
        assert_eq!(info.id, "535824738");
        assert_eq!(info.sub_id, None);
    }

    #[test]
    fn parses_album_playlist_and_music_video_urls() {
        let info = parse_url("https://music.apple.com/cn/album/535825000").unwrap();
        assert_eq!(info.kind, MediaKind::Album);
        assert_eq!(info.id, "535825000");

        let info = parse_url(
            "https://music.apple.com/cn/playlist/my-list/pl.0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert_eq!(info.kind, MediaKind::Playlist);
        assert_eq!(info.id, "pl.0123456789abcdef0123456789abcdef");

        let info =
            parse_url("https://music.apple.com/us/music-video/sunny/123456789?l=en").unwrap();
        assert_eq!(info.kind, MediaKind::MusicVideo);
        assert_eq!(info.id, "123456789");

        let info = parse_url("https://classical.music.apple.com/us/album/bach/1440833098").unwrap();
        assert_eq!(info.kind, MediaKind::Album);
        assert_eq!(info.id, "1440833098");
    }

    #[test]
    fn parses_library_urls() {
        let info = parse_url("https://music.apple.com/library/playlist/p.123abc").unwrap();
        assert_eq!(info.kind, MediaKind::Playlist);
        assert_eq!(info.id, "p.123abc");
        assert!(info.is_library);

        let info = parse_url("https://music.apple.com/us/library/albums/l.9f8e7d").unwrap();
        assert_eq!(info.kind, MediaKind::Album);
        assert_eq!(info.id, "l.9f8e7d");
        assert!(info.is_library);

        let info = parse_url("https://music.apple.com/library/songs/i.abc123").unwrap();
        assert_eq!(info.kind, MediaKind::Song);
        assert!(info.is_library);

        let info = parse_url("https://music.apple.com/library/music-videos/i.mv123").unwrap();
        assert_eq!(info.kind, MediaKind::MusicVideo);
        assert!(info.is_library);
    }

    #[test]
    fn rejects_unrecognised_input() {
        assert!(parse_url("").is_none());
        assert!(parse_url("not a url").is_none());
        assert!(parse_url("https://example.com/cn/song/x/123").is_none());
        assert!(parse_url("https://music.apple.com/cn/song/x/abc").is_none());
    }

    #[test]
    fn derives_playlist_tags_one_based() {
        let meta = json!({
            "id": "pl.abc",
            "attributes": {
                "name": "我的歌单",
                "curatorName": "Apple Music",
                "playParams": {"id": "pl.abc"}
            }
        });
        let tags = playlist_tags_from_metadata(&meta, 0);
        assert_eq!(tags.track, 1);
        assert_eq!(tags.artist.as_deref(), Some("Apple Music"));
        assert_eq!(tags.title.as_deref(), Some("我的歌单"));
        assert_eq!(tags.playlist_id.as_deref(), Some("pl.abc"));

        let tags = playlist_tags_from_metadata(&meta, 4);
        assert_eq!(tags.track, 5);
    }

    #[test]
    fn playlist_tags_fall_back_to_unknown_artist() {
        let meta = json!({"id": "pl.abc", "attributes": {"name": "x"}});
        let tags = playlist_tags_from_metadata(&meta, 0);
        assert_eq!(tags.artist.as_deref(), Some("Unknown"));
        assert_eq!(tags.playlist_id.as_deref(), Some("pl.abc"));
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn live_album_and_playlist_traversal() {
        use std::path::PathBuf;

        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let log = |message: String| println!("{message}");

        let album_info = parse_url("https://music.apple.com/cn/album/535824731").unwrap();
        assert_eq!(album_info.kind, MediaKind::Album);
        let album_tracks = resolve_tracks(&api, &album_info, &log, None)
            .await
            .expect("album tracks");
        println!("album tracks: {}", album_tracks.len());
        assert!(album_tracks.len() >= 1);
        assert!(album_tracks.iter().all(|t| t.kind == MediaKind::Song));

        let search = api
            .get_search_results("Jay Chou", 10)
            .await
            .expect("search");
        let playlist_id = search
            .pointer("/results/playlists/data/0/id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        println!("playlist id from search: {playlist_id:?}");
        if let Some(id) = playlist_id {
            let info = parse_url(&format!("https://music.apple.com/cn/playlist/{id}")).unwrap();
            let tracks = resolve_tracks(&api, &info, &log, None)
                .await
                .expect("playlist tracks");
            println!("playlist tracks: {}", tracks.len());
            assert!(!tracks.is_empty());
            let first = tracks[0].playlist.as_ref().expect("playlist tags");
            assert_eq!(first.track, 1);
            assert!(first.title.is_some());
        }
    }

    #[test]
    fn playlist_progress_reports_each_track_with_total() {
        let meta = json!({
            "id": "pl.abc",
            "attributes": {"name": "Test", "curatorName": "Curator", "trackCount": 3},
            "relationships": {
                "tracks": {
                    "data": [
                        {"id": "1", "type": "songs", "attributes": {"name": "One"}},
                        {"id": "2", "type": "songs", "attributes": {"name": "Two"}},
                        {"id": "3", "type": "library-songs", "attributes": {"name": "Three"}}
                    ]
                }
            }
        });
        let events: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
        let report = |payload: Value| events.lock().unwrap().push(payload);
        let tracks = playlist_tracks_from_meta(&meta, true, Some(&report));
        assert_eq!(tracks.len(), 3);
        let events = events.into_inner().unwrap();
        // 1 total-known snapshot + 3 per-track snapshots.
        assert_eq!(events.len(), 4);
        assert_eq!(events[0]["completed"], 0);
        assert_eq!(events[0]["total"], 3);
        for (i, event) in events.iter().skip(1).enumerate() {
            assert_eq!(event["completed"], (i + 1) as u64);
            assert_eq!(event["total"], 3);
            assert!(!event["current_title"].as_str().unwrap().is_empty());
        }
        assert_eq!(events[3]["current_title"], "Three");
        assert!(tracks.iter().all(|t| t.is_library));
    }

    #[test]
    fn parses_post_and_artist_urls() {
        let info = parse_url("https://music.apple.com/us/post/my-video/123456789").unwrap();
        assert_eq!(info.kind, MediaKind::Post);
        assert_eq!(info.id, "123456789");

        let info =
            parse_url("https://music.apple.com/cn/artist/%E5%91%A8%E6%9D%B0%E4%BC%A6/36854")
                .unwrap();
        assert_eq!(info.kind, MediaKind::Artist);
        assert_eq!(info.id, "36854");
    }

    struct StubServer {
        base: String,
        requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl StubServer {
        async fn start(routes: Vec<(&str, String)>) -> Self {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
            let addr = listener.local_addr().expect("addr");
            let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = std::sync::Arc::clone(&requests);
            let routes: Vec<(String, String)> = routes
                .into_iter()
                .map(|(path, body)| (path.to_string(), body))
                .collect();
            let handle = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let routes = routes.clone();
                    let seen = std::sync::Arc::clone(&seen);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            let Ok(n) = socket.read(&mut chunk).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        let head = String::from_utf8_lossy(&buf).to_string();
                        let request_line = head.lines().next().unwrap_or_default().to_string();
                        let mut parts = request_line.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_string();
                        let target = parts.next().unwrap_or_default().to_string();
                        let path = target.split('?').next().unwrap_or_default().to_string();
                        seen.lock().unwrap().push(format!("{method} {target}"));
                        let body = routes
                            .iter()
                            .find(|(route, _)| *route == path)
                            .map(|(_, body)| body.clone());
                        let (status, body) = match body {
                            Some(body) => ("200 OK", body),
                            None => ("404 Not Found", r#"{"errors":[{"title":"not found"}]}"#.into()),
                        };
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

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for StubServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    #[tokio::test]
    async fn post_resolution_reads_uploaded_video_and_reports_readable_errors() {
        let stub = StubServer::start(vec![
            (
                "/v1/catalog/us/uploaded-videos/111",
                json!({
                    "data": [{
                        "id": "111",
                        "type": "uploaded-videos",
                        "attributes": {
                            "name": "My Post",
                            "artistName": "Uploader",
                            "playParams": {"id": "111"}
                        }
                    }]
                })
                .to_string(),
            ),
            ("/v1/catalog/us/uploaded-videos/222", r#"{"data": []}"#.into()),
        ])
        .await;
        let api = AppleMusicApi::for_test(&stub.base);
        let log = |_: String| {};

        let info = parse_url("https://music.apple.com/us/post/whatever/111").unwrap();
        let tracks = resolve_tracks(&api, &info, &log, None).await.expect("post resolves");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].kind, MediaKind::Post);
        assert_eq!(tracks[0].id, "111");
        assert_eq!(tracks[0].title(), "My Post");

        let info = parse_url("https://music.apple.com/us/post/whatever/222").unwrap();
        let err = resolve_tracks(&api, &info, &log, None)
            .await
            .err()
            .expect("empty data must fail");
        assert!(
            err.to_string().contains("uploaded video 222 not found"),
            "{err}"
        );

        let info = parse_url("https://music.apple.com/us/post/whatever/999").unwrap();
        let err = resolve_tracks(&api, &info, &log, None)
            .await
            .err()
            .expect("404 must fail");
        assert!(
            err.to_string().contains("uploaded video 999 not found"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn artist_top_songs_auto_select_paginates_and_reports_progress() {
        let stub = StubServer::start(vec![
            (
                "/v1/catalog/us/artists/42",
                json!({
                    "data": [{
                        "id": "42",
                        "attributes": {"name": "Test Artist"},
                        "views": {"top-songs": {
                            "data": [{"id": "s1", "type": "songs", "attributes": {"name": "Song 1"}}],
                            "next": "http://stub.local/v1/catalog/us/artists/42/views/top-songs?offset=1",
                            "href": "http://stub.local/v1/catalog/us/artists/42/views/top-songs?limit=2"
                        }}
                    }]
                })
                .to_string(),
            ),
            (
                "/v1/catalog/us/artists/42/views/top-songs",
                json!({
                    "data": [
                        {"id": "s2", "type": "songs", "attributes": {"name": "Song 2"}},
                        {"id": "s3", "type": "songs", "attributes": {"name": "Song 3"}}
                    ]
                })
                .to_string(),
            ),
        ])
        .await;
        let api = AppleMusicApi::for_test(&stub.base);
        let info = parse_url("https://music.apple.com/us/artist/test/42").unwrap();
        let events: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
        let report = |payload: Value| events.lock().unwrap().push(payload);
        let tracks = resolve_tracks_with(
            &api,
            &info,
            &|_: String| {},
            Some(&report),
            Some(ArtistMediaType::TopSongs),
        )
        .await
        .expect("artist top songs");
        assert_eq!(
            tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["s1", "s2", "s3"]
        );
        assert!(tracks.iter().all(|t| t.kind == MediaKind::Song));

        let events = events.into_inner().unwrap();
        assert_eq!(events.len(), 5, "{events:?}");
        assert_eq!(events[0]["total"], Value::Null);
        assert_eq!(events[1]["completed"], 0);
        assert_eq!(events[1]["total"], 3);
        for (i, event) in events.iter().skip(2).enumerate() {
            assert_eq!(event["completed"], (i + 1) as u64);
            assert_eq!(event["total"], 3);
        }
        assert_eq!(events[4]["current_title"], "Song 3");

        let requests = stub.requests();
        assert!(
            requests.iter().any(|r| r.starts_with("GET /v1/catalog/us/artists/42?")),
            "{requests:?}"
        );
        let page = requests
            .iter()
            .find(|r| r.starts_with("GET /v1/catalog/us/artists/42/views/top-songs?"))
            .expect("pagination request");
        assert!(page.contains("offset=1"), "{page}");
        assert!(page.contains("limit=2"), "{page}");
    }

    #[tokio::test]
    async fn artist_default_takes_first_main_album_and_auto_select_takes_all() {
        let stub = StubServer::start(vec![
            (
                "/v1/catalog/us/artists/77",
                json!({
                    "data": [{
                        "id": "77",
                        "attributes": {"name": "Album Artist"},
                        "views": {"full-albums": {"data": [
                            {"id": "a1", "type": "albums", "attributes": {"name": "Album One"}},
                            {"id": "a2", "type": "albums", "attributes": {"name": "Album Two"}}
                        ]}}
                    }]
                })
                .to_string(),
            ),
            (
                "/v1/catalog/us/albums/a1",
                json!({
                    "data": [{
                        "id": "a1",
                        "attributes": {"name": "Album One", "trackCount": 2},
                        "relationships": {"tracks": {"data": [
                            {"id": "t1", "type": "songs", "attributes": {"name": "Track 1"}},
                            {"id": "t2", "type": "songs", "attributes": {"name": "Track 2"}}
                        ]}}
                    }]
                })
                .to_string(),
            ),
            (
                "/v1/catalog/us/albums/a2",
                json!({
                    "data": [{
                        "id": "a2",
                        "attributes": {"name": "Album Two", "trackCount": 1},
                        "relationships": {"tracks": {"data": [
                            {"id": "t3", "type": "songs", "attributes": {"name": "Track 3"}}
                        ]}}
                    }]
                })
                .to_string(),
            ),
        ])
        .await;
        let api = AppleMusicApi::for_test(&stub.base);
        let info = parse_url("https://music.apple.com/us/artist/test/77").unwrap();
        let log = |_: String| {};

        let tracks = resolve_tracks(&api, &info, &log, None)
            .await
            .expect("default artist selection");
        assert_eq!(
            tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2"]
        );

        let events: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
        let report = |payload: Value| events.lock().unwrap().push(payload);
        let tracks = resolve_tracks_with(
            &api,
            &info,
            &log,
            Some(&report),
            Some(ArtistMediaType::MainAlbums),
        )
        .await
        .expect("all main albums");
        assert_eq!(
            tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2", "t3"]
        );
        let events = events.into_inner().unwrap();
        assert_eq!(events.len(), 4, "{events:?}");
        assert_eq!(events[1]["total"], 2);
        assert_eq!(events[2]["completed"], 1);
        assert_eq!(events[3]["completed"], 2);
        assert_eq!(events[3]["current_title"], "Album Two");

        let requests = stub.requests();
        assert!(requests.iter().any(|r| r.starts_with("GET /v1/catalog/us/albums/a1?")));
        assert!(requests.iter().any(|r| r.starts_with("GET /v1/catalog/us/albums/a2?")));
    }

    #[test]
    fn classifies_track_types() {
        assert_eq!(track_kind(&json!({"type": "songs"})), MediaKind::Song);
        assert_eq!(
            track_kind(&json!({"type": "library-songs"})),
            MediaKind::Song
        );
        assert_eq!(
            track_kind(&json!({"type": "music-videos"})),
            MediaKind::MusicVideo
        );
        assert_eq!(track_kind(&json!({})), MediaKind::Song);
    }
}
