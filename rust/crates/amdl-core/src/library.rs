//! User library browsing and export.
//!
//! Turns AMP `/v1/me/library/songs` pages into a flat, UI-friendly song list
//! and renders that list as CSV (spreadsheet) or M3U8 (playlist) text.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::enums::SyncedLyricsFormat;
use crate::error::ApiError;
use crate::lyrics::{lyrics_ttml_from_song, parse_ttml};

/// Rows requested per library page (Apple accepts up to 100 and may cap lower).
pub const LIBRARY_PAGE_SIZE: u32 = 100;
/// Defensive upper bound so a broken `next`/`total` cannot loop forever.
pub const LIBRARY_MAX_PAGES: usize = 60;

/// One song of the user's Apple Music library, flattened for display.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LibrarySong {
    /// Library resource id, e.g. `i.9oJNM6YsPWg3Vd8`.
    pub id: String,
    /// Catalog (storefront) song id. Absent for uploaded/unmatched tracks,
    /// which therefore cannot be downloaded from the catalog.
    pub catalog_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub artwork_url: Option<String>,
    /// 30-second catalog preview used by the in-app player.
    pub preview_url: Option<String>,
    /// Apple Music URL that the download engine understands.
    pub url: Option<String>,
    pub has_lyrics: bool,
}

impl LibrarySong {
    /// Whether the download engine can fetch this row.
    pub fn downloadable(&self) -> bool {
        self.catalog_id.is_some() && self.url.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    M3u8,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "m3u8" | "m3u" => Some(Self::M3u8),
            _ => None,
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::M3u8 => "m3u8",
        }
    }
}

/// Resize an Apple artwork template (`.../{w}x{h}bb.jpg`) to `size` pixels.
pub fn artwork_url(template: &str, size: u32) -> String {
    template
        .replace("{w}x{h}", &format!("{size}x{size}"))
        .replace("{w}", &size.to_string())
        .replace("{h}", &size.to_string())
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Normalize one `/v1/me/library/songs` item.
///
/// Artwork/preview/URL prefer the matched catalog relationship and fall back
/// to the library attributes (which often already contain artwork).
pub fn normalize_song(item: &Value, storefront: &str) -> Option<LibrarySong> {
    let attrs = item.get("attributes")?;
    let id = non_empty_str(item.get("id"))?;
    let catalog = item.pointer("/relationships/catalog/data/0");
    let catalog_attrs = catalog.and_then(|c| c.get("attributes"));

    let catalog_id = non_empty_str(
        catalog_attrs
            .and_then(|a| a.pointer("/playParams/id"))
            .or_else(|| catalog.and_then(|c| c.get("id")))
            .or_else(|| attrs.pointer("/playParams/catalogId")),
    );

    let artwork_template = non_empty_str(attrs.pointer("/artwork/url"))
        .or_else(|| non_empty_str(catalog_attrs.and_then(|a| a.pointer("/artwork/url"))));
    let artwork_url = artwork_template.map(|t| artwork_url(&t, 160));

    let preview_url = non_empty_str(catalog_attrs.and_then(|a| a.pointer("/previews/0/url")));

    let url = non_empty_str(catalog_attrs.and_then(|a| a.get("url"))).or_else(|| {
        catalog_id
            .as_ref()
            .map(|cid| format!("https://music.apple.com/{storefront}/song/{cid}"))
    });

    Some(LibrarySong {
        id,
        catalog_id,
        title: non_empty_str(attrs.get("name")).unwrap_or_else(|| "Unknown Title".into()),
        artist: non_empty_str(attrs.get("artistName")).unwrap_or_default(),
        album: non_empty_str(attrs.get("albumName")).unwrap_or_default(),
        duration_ms: attrs
            .get("durationInMillis")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        artwork_url,
        preview_url,
        url,
        has_lyrics: attrs
            .get("hasLyrics")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Normalize one catalog (`/v1/catalog/{sf}/songs` or `/search`) item.
///
/// Catalog items carry everything inline under `attributes`, so no matched
/// relationship is needed; the catalog id doubles as the row id.
pub fn normalize_catalog_song(item: &Value, storefront: &str) -> Option<LibrarySong> {
    let attrs = item.get("attributes")?;
    let catalog_id = non_empty_str(attrs.pointer("/playParams/id"))
        .or_else(|| non_empty_str(item.get("id")))?;
    let artwork_template = non_empty_str(attrs.pointer("/artwork/url"));
    let artwork_url = artwork_template.map(|t| artwork_url(&t, 160));
    let preview_url = non_empty_str(attrs.pointer("/previews/0/url"));
    let url = non_empty_str(attrs.get("url"))
        .or_else(|| Some(format!("https://music.apple.com/{storefront}/song/{catalog_id}")));

    Some(LibrarySong {
        id: catalog_id.clone(),
        catalog_id: Some(catalog_id),
        title: non_empty_str(attrs.get("name")).unwrap_or_else(|| "Unknown Title".into()),
        artist: non_empty_str(attrs.get("artistName")).unwrap_or_default(),
        album: non_empty_str(attrs.get("albumName")).unwrap_or_default(),
        duration_ms: attrs
            .get("durationInMillis")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        artwork_url,
        preview_url,
        url,
        has_lyrics: attrs
            .get("hasLyrics")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Search the Apple Music catalog for songs matching `term`.
///
/// Empty terms short-circuit without hitting the network. Non-song results
/// (and malformed rows) are dropped.
pub async fn search_catalog_songs(
    api: &AppleMusicApi,
    term: &str,
    limit: u32,
) -> Result<Vec<LibrarySong>, ApiError> {
    search_catalog_songs_page(api, term, limit, 0).await
}

/// Search one page of the Apple Music catalog for songs.
///
/// `offset` skips earlier results (page size 25 in practice — Apple caps the
/// per-request `limit` at 25 for some tokens and 50 for others) and returns
/// normalized [`LibrarySong`] rows.
pub async fn search_catalog_songs_page(
    api: &AppleMusicApi,
    term: &str,
    limit: u32,
    offset: u32,
) -> Result<Vec<LibrarySong>, ApiError> {
    let term = term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let page = api.search_songs_page(term, limit, offset).await?;
    Ok(page
        .pointer("/results/songs/data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| normalize_catalog_song(item, &api.storefront))
                .collect()
        })
        .unwrap_or_default())
}

/// Display-ready lyrics for one song response (`get_song` with `include=lyrics`).
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct SongLyrics {
    /// Stanza-grouped plain text (no timestamps).
    pub plain: Option<String>,
    /// LRC-formatted synced lyrics (`[mm:ss.xx] line`).
    pub synced: Option<String>,
}

impl SongLyrics {
    pub fn is_empty(&self) -> bool {
        self.plain.is_none() && self.synced.is_none()
    }
}

/// Extract lyrics from a catalog song JSON that was requested with
/// `include=lyrics`.
pub fn song_lyrics(song_json: &Value) -> SongLyrics {
    let Some(ttml) = lyrics_ttml_from_song(song_json) else {
        return SongLyrics::default();
    };
    let parsed = parse_ttml(ttml, SyncedLyricsFormat::Lrc);
    let clean = |value: Option<String>| value.filter(|s| !s.trim().is_empty());
    SongLyrics {
        plain: clean(parsed.unsynced),
        synced: clean(parsed.synced),
    }
}

/// Normalize one API page; returns `(songs, total)` where `total` is the
/// library size reported in `meta.total` (0 when absent).
pub fn normalize_page(page: &Value, storefront: &str) -> (Vec<LibrarySong>, usize) {
    let total = page
        .pointer("/meta/total")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let songs = page
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| normalize_song(item, storefront))
                .collect()
        })
        .unwrap_or_default();
    (songs, total)
}

/// Fetch the whole library by walking `offset` pages until exhausted.
pub async fn fetch_all_library_songs(api: &AppleMusicApi) -> Result<Vec<LibrarySong>, ApiError> {
    fetch_library_songs_pages(api, LIBRARY_PAGE_SIZE, LIBRARY_MAX_PAGES).await
}

/// Page-walking variant with injectable bounds.
///
/// The first page reveals `meta.total`; remaining pages are then fetched in
/// order with a small concurrency window (`buffered(4)`) to keep the UI wait
/// short without reordering the library.
pub async fn fetch_library_songs_pages(
    api: &AppleMusicApi,
    page_size: u32,
    max_pages: usize,
) -> Result<Vec<LibrarySong>, ApiError> {
    use futures_util::stream::{self, StreamExt};

    if max_pages == 0 {
        return Ok(Vec::new());
    }
    let first = api.get_library_songs_page(0, page_size).await?;
    let (mut songs, total) = normalize_page(&first, &api.storefront);
    let first_rows = first
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let has_next = first.get("next").map(|v| !v.is_null()).unwrap_or(false);
    if first_rows == 0 || !has_next || max_pages == 1 {
        return Ok(songs);
    }

    let remaining_budget = max_pages - 1;
    if total > 0 && first_rows >= total {
        return Ok(songs);
    }

    if total > 0 {
        let mut offsets = Vec::new();
        let mut offset = first_rows as u32;
        while offset < total as u32 && offsets.len() < remaining_budget {
            offsets.push(offset);
            offset = offset.saturating_add(page_size);
        }
        let pages: Vec<Result<Vec<LibrarySong>, ApiError>> = stream::iter(offsets)
            .map(|off| async move {
                let page = api.get_library_songs_page(off, page_size).await?;
                Ok(normalize_page(&page, &api.storefront).0)
            })
            .buffered(4)
            .collect()
            .await;
        for page in pages {
            songs.extend(page?);
        }
        return Ok(songs);
    }

    // No total reported: walk sequentially until the API stops offering `next`.
    let mut offset = first_rows as u32;
    for _ in 0..remaining_budget {
        let page = api.get_library_songs_page(offset, page_size).await?;
        let rows = page
            .get("data")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        if rows == 0 {
            break;
        }
        let (mut page_songs, _) = normalize_page(&page, &api.storefront);
        songs.append(&mut page_songs);
        offset = offset.saturating_add(rows as u32);
        let has_next = page.get("next").map(|v| !v.is_null()).unwrap_or(false);
        if !has_next {
            break;
        }
    }
    Ok(songs)
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    format!("{}:{:02}", total_secs / 60, total_secs % 60)
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ").trim().to_string()
}

/// Render songs as spreadsheet-style CSV (UTF-8 BOM so Excel opens it right).
pub fn export_csv(songs: &[LibrarySong]) -> String {
    let mut out = String::from("\u{feff}Index,Title,Artist,Album,Duration,Seconds,CatalogID,URL\n");
    for (idx, song) in songs.iter().enumerate() {
        let row = [
            (idx + 1).to_string(),
            song.title.clone(),
            song.artist.clone(),
            song.album.clone(),
            format_duration(song.duration_ms),
            (song.duration_ms / 1000).to_string(),
            song.catalog_id.clone().unwrap_or_default(),
            song.url.clone().unwrap_or_default(),
        ]
        .map(|f| csv_escape(&single_line(&f)))
        .join(",");
        out.push_str(&row);
        out.push('\n');
    }
    out
}

/// Render downloadable songs as an extended M3U playlist.
pub fn export_m3u8(songs: &[LibrarySong]) -> String {
    let mut out = String::from("#EXTM3U\n#PLAYLIST:Apple Music Library\n");
    for song in songs.iter().filter(|s| s.downloadable()) {
        let url = song.url.as_deref().unwrap_or_default();
        let label = match (song.artist.trim().is_empty(), song.title.trim().is_empty()) {
            (false, false) => format!("{} - {}", single_line(&song.artist), single_line(&song.title)),
            _ => single_line(&song.title),
        };
        out.push_str(&format!(
            "#EXTINF:{},{}\n{}\n",
            song.duration_ms / 1000,
            label,
            url
        ));
    }
    out
}

/// Render the selected songs in `format`.
pub fn export_songs(songs: &[LibrarySong], format: ExportFormat) -> String {
    match format {
        ExportFormat::Csv => export_csv(songs),
        ExportFormat::M3u8 => export_m3u8(songs),
    }
}

/// Filter `songs` to the selected library ids (library order preserved).
/// `None` selects every song.
pub fn songs_for_export(songs: &[LibrarySong], ids: Option<&[String]>) -> Vec<LibrarySong> {
    match ids {
        None => songs.to_vec(),
        Some(ids) => {
            let wanted: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
            songs
                .iter()
                .filter(|s| wanted.contains(s.id.as_str()))
                .cloned()
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn matched_item() -> Value {
        json!({
            "id": "i.ABC123",
            "type": "library-songs",
            "attributes": {
                "name": "尘埃",
                "artistName": "王菲",
                "albumName": "是名王菲 - EP",
                "durationInMillis": 281477,
                "hasLyrics": true,
                "artwork": {
                    "url": "https://is1-ssl.mzstatic.com/image/thumb/a.jpg/{w}x{h}bb.jpg"
                },
                "playParams": { "id": "i.ABC123", "catalogId": "6843855162", "kind": "song" }
            },
            "relationships": {
                "catalog": {
                    "data": [{
                        "id": "6843855162",
                        "type": "songs",
                        "attributes": {
                            "name": "尘埃",
                            "url": "https://music.apple.com/cn/album/x/6843855160?i=6843855162",
                            "artwork": { "url": "https://is1-ssl.mzstatic.com/image/thumb/cat.jpg/{w}x{h}bb.jpg" },
                            "previews": [{ "url": "https://audio-ssl.itunes.apple.com/preview.m4a" }]
                        }
                    }]
                }
            }
        })
    }

    fn unmatched_item() -> Value {
        json!({
            "id": "i.UPLOAD",
            "type": "library-songs",
            "attributes": {
                "name": "上传的歌",
                "artistName": "某人",
                "albumName": "未知专辑",
                "durationInMillis": 61000,
                "playParams": { "id": "i.UPLOAD", "kind": "song" }
            },
            "relationships": { "catalog": { "data": [] } }
        })
    }

    #[test]
    fn normalizes_matched_song_with_catalog_extras() {
        let song = normalize_song(&matched_item(), "cn").unwrap();
        assert_eq!(song.id, "i.ABC123");
        assert_eq!(song.catalog_id.as_deref(), Some("6843855162"));
        assert_eq!(song.title, "尘埃");
        assert_eq!(song.duration_ms, 281477);
        assert_eq!(
            song.artwork_url.as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/a.jpg/160x160bb.jpg")
        );
        assert_eq!(
            song.preview_url.as_deref(),
            Some("https://audio-ssl.itunes.apple.com/preview.m4a")
        );
        assert_eq!(
            song.url.as_deref(),
            Some("https://music.apple.com/cn/album/x/6843855160?i=6843855162")
        );
        assert!(song.downloadable());
    }

    #[test]
    fn unmatched_song_without_catalog_id_is_not_downloadable() {
        let song = normalize_song(&unmatched_item(), "cn").unwrap();
        assert_eq!(song.catalog_id, None);
        assert_eq!(song.url, None);
        assert!(!song.downloadable());
        assert_eq!(song.artwork_url, None);
    }

    #[test]
    fn falls_back_to_constructed_song_url_when_catalog_lacks_url() {
        let mut item = matched_item();
        item["relationships"]["catalog"]["data"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("url");
        let song = normalize_song(&item, "us").unwrap();
        assert_eq!(
            song.url.as_deref(),
            Some("https://music.apple.com/us/song/6843855162")
        );
    }

    #[test]
    fn normalize_page_reads_total_and_skips_invalid_rows() {
        let page = json!({
            "data": [matched_item(), json!({"id": "i.BROKEN"}), unmatched_item()],
            "meta": { "total": 535 }
        });
        let (songs, total) = normalize_page(&page, "cn");
        assert_eq!(total, 535);
        assert_eq!(songs.len(), 2);
    }

    #[test]
    fn artwork_url_replaces_both_dimensions() {
        assert_eq!(
            artwork_url("https://x/{w}x{h}bb.jpg", 300),
            "https://x/300x300bb.jpg"
        );
    }

    #[test]
    fn csv_escapes_commas_quotes_and_newlines() {
        let song = LibrarySong {
            id: "i.1".into(),
            catalog_id: Some("42".into()),
            title: "Hello, \"World\"".into(),
            artist: "A\nB".into(),
            album: "Alb".into(),
            duration_ms: 125_000,
            artwork_url: None,
            preview_url: None,
            url: Some("https://music.apple.com/cn/song/42".into()),
            has_lyrics: false,
        };
        let csv = export_csv(&[song]);
        assert!(csv.starts_with('\u{feff}'));
        assert!(csv.contains("1,\"Hello, \"\"World\"\"\",A B,Alb,2:05,125,42,https://music.apple.com/cn/song/42"));
        assert_eq!(format_duration(59_999), "0:59");
        assert_eq!(format_duration(3_600_000), "60:00");
    }

    #[test]
    fn m3u8_only_includes_downloadable_songs() {
        let good = normalize_song(&matched_item(), "cn").unwrap();
        let bad = normalize_song(&unmatched_item(), "cn").unwrap();
        let playlist = export_m3u8(&[good, bad]);
        assert!(playlist.starts_with("#EXTM3U\n"));
        assert!(playlist.contains("#EXTINF:281,王菲 - 尘埃\nhttps://music.apple.com/cn/album/x/6843855160?i=6843855162\n"));
        assert_eq!(playlist.matches("#EXTINF").count(), 1);
    }

    #[test]
    fn export_format_parses_aliases() {
        assert_eq!(ExportFormat::parse("CSV"), Some(ExportFormat::Csv));
        assert_eq!(ExportFormat::parse("m3u"), Some(ExportFormat::M3u8));
        assert_eq!(ExportFormat::parse("m3u8"), Some(ExportFormat::M3u8));
        assert_eq!(ExportFormat::parse("pdf"), None);
    }

    #[test]
    fn songs_for_export_filters_to_selected_ids_in_library_order() {
        let a = normalize_song(&matched_item(), "cn").unwrap();
        let mut b = a.clone();
        b.id = "i.OTHER".into();
        let songs = vec![a.clone(), b];
        assert_eq!(songs_for_export(&songs, None).len(), 2);
        let picked = songs_for_export(&songs, Some(&["i.OTHER".into(), "i.MISSING".into()]));
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].id, "i.OTHER");
        // Order follows the library, not the id list.
        let picked = songs_for_export(&songs, Some(&["i.OTHER".into(), a.id.clone()]));
        assert_eq!(picked[0].id, a.id);
    }

    fn catalog_item() -> Value {
        json!({
            "id": "1440871420",
            "type": "songs",
            "attributes": {
                "name": "Starboy",
                "artistName": "The Weeknd",
                "albumName": "Starboy",
                "durationInMillis": 230453,
                "hasLyrics": true,
                "url": "https://music.apple.com/cn/album/starboy/1440871430?i=1440871420",
                "artwork": { "url": "https://is1-ssl.mzstatic.com/image/thumb/cat2.jpg/{w}x{h}bb.jpg" },
                "previews": [{ "url": "https://audio-ssl.itunes.apple.com/starboy.m4a" }],
                "playParams": { "id": "1440871420", "kind": "song" }
            }
        })
    }

    #[test]
    fn normalizes_catalog_song_inline() {
        let song = normalize_catalog_song(&catalog_item(), "cn").unwrap();
        assert_eq!(song.id, "1440871420");
        assert_eq!(song.catalog_id.as_deref(), Some("1440871420"));
        assert_eq!(song.title, "Starboy");
        assert_eq!(song.artist, "The Weeknd");
        assert_eq!(song.album, "Starboy");
        assert_eq!(song.duration_ms, 230453);
        assert_eq!(
            song.artwork_url.as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/cat2.jpg/160x160bb.jpg")
        );
        assert_eq!(
            song.preview_url.as_deref(),
            Some("https://audio-ssl.itunes.apple.com/starboy.m4a")
        );
        assert_eq!(
            song.url.as_deref(),
            Some("https://music.apple.com/cn/album/starboy/1440871430?i=1440871420")
        );
        assert!(song.has_lyrics);
        assert!(song.downloadable());
    }

    #[test]
    fn catalog_song_falls_back_to_constructed_url_and_skips_malformed() {
        let mut item = catalog_item();
        item["attributes"].as_object_mut().unwrap().remove("url");
        let song = normalize_catalog_song(&item, "jp").unwrap();
        assert_eq!(
            song.url.as_deref(),
            Some("https://music.apple.com/jp/song/1440871420")
        );
        assert!(normalize_catalog_song(&json!({"id": "x"}), "jp").is_none());
        assert!(normalize_catalog_song(&json!({"attributes": {}}), "jp").is_none());
    }

    #[test]
    fn song_lyrics_extracts_plain_and_lrc() {
        let song = json!({
            "data": [{
                "id": "42",
                "attributes": { "playParams": { "kind": "song" } },
                "relationships": { "lyrics": { "data": [{ "attributes": { "ttml":
                    "<tt><body><div><p begin=\"0:00.000\" end=\"0:02.000\">Hello <span begin=\"0:01.000\" end=\"0:02.000\">world</span></p><p begin=\"0:03.000\" end=\"0:05.000\">Second line</p></div></body></tt>"
                } }] } }
            }]
        });
        let lyrics = song_lyrics(&song);
        assert!(!lyrics.is_empty());
        let plain = lyrics.plain.expect("plain lyrics");
        assert!(plain.contains("Hello"));
        assert!(plain.contains("Second line"));
        let synced = lyrics.synced.expect("synced lyrics");
        assert!(synced.contains("[00:00.00]") || synced.contains("[00:00."));
        assert!(synced.contains("Second line"));
        // Missing relationship → empty.
        assert!(song_lyrics(&json!({"data": [{"id": "1"}]})).is_empty());
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_COOKIES and live Apple Music access"]
    async fn fetches_live_library_with_matched_and_unmatched_songs() {
        let cookies = std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES");
        let api = AppleMusicApi::create_from_netscape_cookies(
            std::path::Path::new(&cookies),
            None,
            "zh-CN",
        )
        .await
        .expect("create api");
        let songs = fetch_all_library_songs(&api)
            .await
            .expect("library songs");
        assert!(!songs.is_empty(), "library should not be empty");
        assert!(
            songs.iter().any(LibrarySong::downloadable),
            "expected at least one catalog-matched song"
        );
        let first = songs.iter().find(|s| s.downloadable()).unwrap();
        println!("library sample: {} songs, first={} - {}", songs.len(), first.artist, first.title);
    }
}
