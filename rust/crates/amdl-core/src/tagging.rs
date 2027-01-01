//! Build MP4 `ilst` tags from Apple Music metadata.
//!
//! Mirrors `gamdl.interface.base.AppleMusicBaseInterface.get_tags_from_asset_info`
//! and `MediaTags.as_mp4_tags`: tags come from the `webplayback` asset metadata
//! (localised names, ids, sort fields, rating, ...), falling back to the song's
//! catalog attributes when webplayback metadata is unavailable.

use amdl_mux::{PictureFormat, TagAtom};
use serde_json::Value;

use crate::enums::CoverFormat;

/// Embedded cover art together with the format it was requested in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverArt {
    pub bytes: Vec<u8>,
    pub format: CoverFormat,
}

impl CoverArt {
    /// Data type used for the `covr` atom (raw images are sniffed).
    pub fn picture_format(&self) -> PictureFormat {
        match self.format {
            CoverFormat::Jpg => PictureFormat::Jpeg,
            CoverFormat::Png => PictureFormat::Png,
            CoverFormat::Raw => match self.bytes.as_slice() {
                [0x89, 0x50, 0x4E, 0x47, ..] => PictureFormat::Png,
                _ => PictureFormat::Jpeg,
            },
        }
    }

    /// File extension for a saved `Cover.<ext>` file.
    pub fn extension(&self) -> &'static str {
        match self.picture_format() {
            PictureFormat::Jpeg => ".jpg",
            PictureFormat::Png => ".png",
        }
    }
}

/// MP4 tag fields (mirrors gamdl's `MediaTags`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaTags {
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub album_id: Option<u32>,
    pub album_sort: Option<String>,
    pub artist: Option<String>,
    pub artist_id: Option<u32>,
    pub artist_sort: Option<String>,
    pub comment: Option<String>,
    pub compilation: Option<bool>,
    pub composer: Option<String>,
    pub composer_id: Option<u32>,
    pub composer_sort: Option<String>,
    pub copyright: Option<String>,
    /// Already formatted with the configured date template.
    pub date: Option<String>,
    pub disc: Option<u16>,
    pub disc_total: Option<u16>,
    pub gapless: Option<bool>,
    pub genre: Option<String>,
    pub genre_id: Option<u32>,
    pub lyrics: Option<String>,
    /// `stik`: 1 = song, 6 = music video.
    pub media_type: Option<u32>,
    /// `rtng`: 0 = none, 1 = explicit, 2 = clean.
    pub rating: Option<u32>,
    pub storefront: Option<u32>,
    pub title: Option<String>,
    pub title_id: Option<u32>,
    pub title_sort: Option<String>,
    pub track: Option<u16>,
    pub track_total: Option<u16>,
    pub xid: Option<String>,
}

fn str_val(map: &Value, key: &str) -> Option<String> {
    map.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn u32_val(map: &Value, key: &str) -> Option<u32> {
    let value = map.get(key)?;
    if let Some(n) = value.as_u64() {
        return u32::try_from(n).ok();
    }
    if let Some(s) = value.as_str() {
        return s.trim().parse::<u32>().ok();
    }
    None
}

fn u16_val(map: &Value, key: &str) -> Option<u16> {
    u32_val(map, key).and_then(|v| u16::try_from(v).ok())
}

fn bool_val(map: &Value, key: &str) -> Option<bool> {
    map.get(key).and_then(|v| v.as_bool())
}

/// Format an ISO-8601 date with the configured template (`%Y-%m-%dT%H:%M:%SZ`).
pub fn format_date(raw: &str, template: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let naive = raw.trim_end_matches('Z');
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(naive, "%Y-%m-%dT%H:%M:%S") {
        return Some(dt.format(template).to_string());
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(naive, "%Y-%m-%d") {
        let dt = date.and_hms_opt(0, 0, 0)?;
        return Some(dt.format(template).to_string());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(dt.naive_utc().format(template).to_string());
    }
    Some(raw.to_string())
}

impl MediaTags {
    /// Build tags from `webplayback.songList[0].assets[0].metadata`.
    pub fn from_asset_metadata(
        metadata: &Value,
        lyrics: Option<String>,
        date_template: &str,
    ) -> Self {
        let kind = str_val(metadata, "kind");
        let media_type = kind.map(|k| if k == "song" { 1 } else { 6 });
        Self {
            album: str_val(metadata, "playlistName"),
            album_artist: str_val(metadata, "playlistArtistName"),
            album_id: u32_val(metadata, "playlistId"),
            album_sort: str_val(metadata, "sort-album"),
            artist: str_val(metadata, "artistName"),
            artist_id: u32_val(metadata, "artistId"),
            artist_sort: str_val(metadata, "sort-artist"),
            comment: str_val(metadata, "comments"),
            compilation: bool_val(metadata, "compilation"),
            composer: str_val(metadata, "composerName"),
            composer_id: u32_val(metadata, "composerId"),
            composer_sort: str_val(metadata, "sort-composer"),
            copyright: str_val(metadata, "copyright"),
            date: str_val(metadata, "releaseDate").and_then(|d| format_date(&d, date_template)),
            disc: u16_val(metadata, "discNumber"),
            disc_total: u16_val(metadata, "discCount"),
            gapless: bool_val(metadata, "gapless"),
            genre: str_val(metadata, "genre"),
            genre_id: u32_val(metadata, "genreId"),
            lyrics,
            media_type,
            rating: u32_val(metadata, "explicit"),
            storefront: u32_val(metadata, "s"),
            title: str_val(metadata, "itemName"),
            title_id: u32_val(metadata, "itemId"),
            title_sort: str_val(metadata, "sort-name"),
            track: u16_val(metadata, "trackNumber"),
            track_total: u16_val(metadata, "trackCount"),
            xid: str_val(metadata, "xid"),
        }
    }

    /// Tags for an uploaded video (`post`), mirroring gamdl's
    /// `AppleMusicUploadedVideoInterface.get_tags`: artist, upload date,
    /// title and title id (no album / track fields).
    pub fn from_uploaded_video_json(metadata: &Value, date_template: &str) -> Self {
        let attrs = metadata.get("attributes").unwrap_or(&Value::Null);
        Self {
            artist: str_val(attrs, "artistName"),
            date: str_val(attrs, "uploadDate")
                .and_then(|d| format_date(&d, date_template)),
            title: str_val(attrs, "name"),
            title_id: u32_val(metadata, "id"),
            ..Default::default()
        }
    }

    /// Fallback when `webplayback` metadata is unavailable: use the catalog
    /// song attributes and the `albums` / `artists` relationships.
    pub fn from_song_json(song_json: &Value, lyrics: Option<String>, date_template: &str) -> Self {
        let data = song_json
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first());
        let Some(data) = data else {
            return Self {
                lyrics,
                ..Default::default()
            };
        };
        let attrs = data.get("attributes").unwrap_or(&Value::Null);
        let album_rel = data.pointer("/relationships/albums/data/0");
        let album_attrs = album_rel.and_then(|a| a.get("attributes"));
        let artist_rel = data.pointer("/relationships/artists/data/0");

        let title = str_val(attrs, "name");
        let artist = str_val(attrs, "artistName");
        let album_artist = str_val(attrs, "albumArtistName")
            .or_else(|| album_attrs.and_then(|a| str_val(a, "artistName")));
        let date_raw = str_val(attrs, "releaseDate")
            .or_else(|| album_attrs.and_then(|a| str_val(a, "releaseDate")));
        let genre = attrs
            .get("genreNames")
            .and_then(|g| g.as_array())
            .and_then(|g| g.first())
            .and_then(|g| g.as_str())
            .map(|s| s.to_string());

        Self {
            album: str_val(attrs, "albumName")
                .or_else(|| album_attrs.and_then(|a| str_val(a, "name"))),
            album_artist,
            album_id: album_rel.and_then(|a| u32_val(a, "id")),
            album_sort: None,
            artist,
            artist_id: artist_rel.and_then(|a| u32_val(a, "id")),
            artist_sort: None,
            comment: None,
            compilation: None,
            composer: str_val(attrs, "composerName"),
            composer_id: None,
            composer_sort: None,
            copyright: album_attrs.and_then(|a| str_val(a, "copyright")),
            date: date_raw.and_then(|d| format_date(&d, date_template)),
            disc: u16_val(attrs, "discNumber"),
            disc_total: album_attrs.and_then(|a| u16_val(a, "discCount")),
            gapless: None,
            genre,
            genre_id: None,
            lyrics,
            media_type: Some(1),
            rating: None,
            storefront: None,
            title,
            title_id: u32_val(data, "id"),
            title_sort: None,
            track: u16_val(attrs, "trackNumber"),
            track_total: album_attrs.and_then(|a| u16_val(a, "trackCount")),
            xid: None,
        }
    }

    /// Serialise to `ilst` atoms, honouring `exclude_tags` (comma separated
    /// field names, or `all` to skip tagging entirely).
    pub fn to_atoms(&self, cover: Option<&CoverArt>, exclude_tags: Option<&str>) -> Vec<TagAtom> {
        let excluded: Vec<String> = exclude_tags
            .unwrap_or("")
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if excluded.iter().any(|t| t == "all") {
            return Vec::new();
        }
        let allowed = |name: &str| !excluded.iter().any(|t| t == name);
        let mut atoms = Vec::new();

        if allowed("album") {
            if let Some(v) = &self.album {
                atoms.push(TagAtom::text(b"\xa9alb", v.clone()));
            }
        }
        if allowed("album_artist") {
            if let Some(v) = &self.album_artist {
                atoms.push(TagAtom::text(b"aART", v.clone()));
            }
        }
        if allowed("album_id") {
            if let Some(v) = self.album_id {
                atoms.push(TagAtom::u32(b"plID", v));
            }
        }
        if allowed("album_sort") {
            if let Some(v) = &self.album_sort {
                atoms.push(TagAtom::text(b"soal", v.clone()));
            }
        }
        if allowed("artist") {
            if let Some(v) = &self.artist {
                atoms.push(TagAtom::text(b"\xa9ART", v.clone()));
            }
        }
        if allowed("artist_id") {
            if let Some(v) = self.artist_id {
                atoms.push(TagAtom::u32(b"atID", v));
            }
        }
        if allowed("artist_sort") {
            if let Some(v) = &self.artist_sort {
                atoms.push(TagAtom::text(b"soar", v.clone()));
            }
        }
        if allowed("comment") {
            if let Some(v) = &self.comment {
                atoms.push(TagAtom::text(b"\xa9cmt", v.clone()));
            }
        }
        if allowed("compilation") {
            if let Some(v) = self.compilation {
                atoms.push(TagAtom::flag(b"cpil", v));
            }
        }
        if allowed("composer") {
            if let Some(v) = &self.composer {
                atoms.push(TagAtom::text(b"\xa9wrt", v.clone()));
            }
        }
        if allowed("composer_id") {
            if let Some(v) = self.composer_id {
                atoms.push(TagAtom::u32(b"cmID", v));
            }
        }
        if allowed("composer_sort") {
            if let Some(v) = &self.composer_sort {
                atoms.push(TagAtom::text(b"soco", v.clone()));
            }
        }
        if allowed("copyright") {
            if let Some(v) = &self.copyright {
                atoms.push(TagAtom::text(b"cprt", v.clone()));
            }
        }
        if allowed("date") {
            if let Some(v) = &self.date {
                atoms.push(TagAtom::text(b"\xa9day", v.clone()));
            }
        }
        if allowed("disc") || allowed("disc_total") {
            let number = if allowed("disc") { self.disc } else { None };
            let total = if allowed("disc_total") {
                self.disc_total
            } else {
                None
            };
            if number.unwrap_or(0) != 0 || total.unwrap_or(0) != 0 {
                atoms.push(TagAtom::pair(
                    b"disk",
                    number.unwrap_or(0),
                    total.unwrap_or(0),
                ));
            }
        }
        if allowed("gapless") {
            if let Some(v) = self.gapless {
                atoms.push(TagAtom::flag(b"pgap", v));
            }
        }
        if allowed("genre") {
            if let Some(v) = &self.genre {
                atoms.push(TagAtom::text(b"\xa9gen", v.clone()));
            }
        }
        if allowed("genre_id") {
            if let Some(v) = self.genre_id {
                atoms.push(TagAtom::u32(b"geID", v));
            }
        }
        if allowed("lyrics") {
            if let Some(v) = &self.lyrics {
                atoms.push(TagAtom::text(b"\xa9lyr", v.clone()));
            }
        }
        if allowed("media_type") {
            if let Some(v) = self.media_type {
                atoms.push(TagAtom::u32(b"stik", v));
            }
        }
        if allowed("rating") {
            if let Some(v) = self.rating {
                atoms.push(TagAtom::u32(b"rtng", v));
            }
        }
        if allowed("storefront") {
            if let Some(v) = self.storefront {
                atoms.push(TagAtom::u32(b"sfID", v));
            }
        }
        if allowed("title") {
            if let Some(v) = &self.title {
                atoms.push(TagAtom::text(b"\xa9nam", v.clone()));
            }
        }
        if allowed("title_id") {
            if let Some(v) = self.title_id {
                atoms.push(TagAtom::u32(b"cnID", v));
            }
        }
        if allowed("title_sort") {
            if let Some(v) = &self.title_sort {
                atoms.push(TagAtom::text(b"sonm", v.clone()));
            }
        }
        if allowed("track") || allowed("track_total") {
            let number = if allowed("track") { self.track } else { None };
            let total = if allowed("track_total") {
                self.track_total
            } else {
                None
            };
            if number.unwrap_or(0) != 0 || total.unwrap_or(0) != 0 {
                atoms.push(TagAtom::pair(
                    b"trkn",
                    number.unwrap_or(0),
                    total.unwrap_or(0),
                ));
            }
        }
        if allowed("xid") {
            if let Some(v) = &self.xid {
                atoms.push(TagAtom::text(b"xid ", v.clone()));
            }
        }
        if let Some(cover) = cover {
            atoms.push(TagAtom::picture(
                cover.picture_format(),
                cover.bytes.clone(),
            ));
        }
        atoms
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_metadata() -> Value {
        json!({
            "itemId": "535824738",
            "itemName": "晴天",
            "artistName": "Jay Chou",
            "artistId": "300117743",
            "playlistName": "葉惠美",
            "playlistArtistName": "Jay Chou",
            "playlistId": "535824731",
            "trackNumber": 3,
            "trackCount": 11,
            "discNumber": 1,
            "discCount": 1,
            "genre": "Mandopop",
            "genreId": 1253,
            "releaseDate": "2003-07-31T07:00:00Z",
            "explicit": 0,
            "kind": "song",
            "copyright": "℗ 2003 JVR MUSIC INTERNATIONAL LTD.",
            "composerName": "Jay Chou",
            "compilation": false,
            "gapless": false,
            "s": 143465,
            "xid": "jvrmusicinternational:isrc:TWK970300503",
            "sort-name": "晴天",
            "sort-artist": "Jay Chou",
            "sort-album": "葉惠美"
        })
    }

    #[test]
    fn maps_asset_metadata_to_tags() {
        let tags = MediaTags::from_asset_metadata(
            &sample_metadata(),
            Some("line1\nline2".into()),
            "%Y-%m-%dT%H:%M:%SZ",
        );
        assert_eq!(tags.title.as_deref(), Some("晴天"));
        assert_eq!(tags.artist.as_deref(), Some("Jay Chou"));
        assert_eq!(tags.album.as_deref(), Some("葉惠美"));
        assert_eq!(tags.album_artist.as_deref(), Some("Jay Chou"));
        assert_eq!(tags.album_id, Some(535_824_731));
        assert_eq!(tags.artist_id, Some(300_117_743));
        assert_eq!(tags.title_id, Some(535_824_738));
        assert_eq!(tags.track, Some(3));
        assert_eq!(tags.track_total, Some(11));
        assert_eq!(tags.disc, Some(1));
        assert_eq!(tags.rating, Some(0));
        assert_eq!(tags.media_type, Some(1));
        assert_eq!(tags.date.as_deref(), Some("2003-07-31T07:00:00Z"));
        assert_eq!(tags.genre.as_deref(), Some("Mandopop"));
        assert_eq!(tags.lyrics.as_deref(), Some("line1\nline2"));
        assert_eq!(tags.compilation, Some(false));
    }

    #[test]
    fn emits_expected_atoms_and_exclusions() {
        let tags = MediaTags::from_asset_metadata(&sample_metadata(), None, "%Y-%m-%dT%H:%M:%SZ");
        let atoms = tags.to_atoms(None, None);
        let fourccs: Vec<String> = atoms
            .iter()
            .map(|a| a.fourcc.iter().map(|b| *b as char).collect())
            .collect();
        for expected in [
            "©nam", "©ART", "©alb", "aART", "trkn", "disk", "stik", "plID",
        ] {
            assert!(
                fourccs.contains(&expected.to_string()),
                "missing {expected}"
            );
        }
        assert!(!fourccs.contains(&"©lyr".to_string()));

        let excluded = tags.to_atoms(None, Some("album,artist, track,TRACK_TOTAL"));
        let fourccs: Vec<String> = excluded
            .iter()
            .map(|a| a.fourcc.iter().map(|b| *b as char).collect())
            .collect();
        assert!(!fourccs.contains(&"©alb".to_string()));
        assert!(!fourccs.contains(&"©ART".to_string()));
        assert!(!fourccs.contains(&"trkn".to_string()));
        assert!(fourccs.contains(&"©nam".to_string()));

        assert!(tags.to_atoms(None, Some("all")).is_empty());
    }

    #[test]
    fn embeds_cover_with_sniffed_type() {
        let tags = MediaTags::default();
        let jpeg = CoverArt {
            bytes: vec![0xFF, 0xD8, 0xFF, 0xE0],
            format: CoverFormat::Jpg,
        };
        let atoms = tags.to_atoms(Some(&jpeg), None);
        assert_eq!(atoms.len(), 1);
        assert_eq!(atoms[0].fourcc, *b"covr");

        let raw_png = CoverArt {
            bytes: vec![0x89, 0x50, 0x4E, 0x47, 0x0D],
            format: CoverFormat::Raw,
        };
        assert_eq!(raw_png.picture_format(), PictureFormat::Png);
        assert_eq!(raw_png.extension(), ".png");
    }

    #[test]
    fn falls_back_to_song_json() {
        let song = json!({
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
                    "genreNames": ["Mandopop"]
                },
                "relationships": {
                    "albums": {"data": [{
                        "id": "535824731",
                        "attributes": {"trackCount": 11, "discCount": 1, "copyright": "℗ JVR"}
                    }]},
                    "artists": {"data": [{"id": "300117743"}]}
                }
            }]
        });
        let tags = MediaTags::from_song_json(&song, None, "%Y-%m-%dT%H:%M:%SZ");
        assert_eq!(tags.title.as_deref(), Some("晴天"));
        assert_eq!(tags.album.as_deref(), Some("叶惠美"));
        assert_eq!(tags.track_total, Some(11));
        assert_eq!(tags.title_id, Some(535_824_738));
        assert_eq!(tags.album_id, Some(535_824_731));
        assert_eq!(tags.artist_id, Some(300_117_743));
        assert_eq!(tags.copyright.as_deref(), Some("℗ JVR"));
        assert_eq!(tags.date.as_deref(), Some("2003-07-31T00:00:00Z"));
        assert_eq!(tags.genre.as_deref(), Some("Mandopop"));
    }

    #[test]
    fn formats_dates_with_template() {
        assert_eq!(
            format_date("2003-07-31T07:00:00Z", "%Y-%m-%dT%H:%M:%SZ").as_deref(),
            Some("2003-07-31T07:00:00Z")
        );
        assert_eq!(
            format_date("2003-07-31", "%Y-%m-%dT%H:%M:%SZ").as_deref(),
            Some("2003-07-31T00:00:00Z")
        );
        assert_eq!(format_date("", "%Y"), None);
    }
}
