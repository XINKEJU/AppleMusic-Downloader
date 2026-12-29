//! Output path templates, mirroring gamdl's `get_final_path` /
//! `get_playlist_file_path` / `_sanitize_string` behaviour.
//!
//! Templates support `{field}` and `{field:02d}` placeholders with the same
//! fallbacks the Python implementation used for missing values.

use std::path::{Path, PathBuf};

use crate::options::DownloadOptions;
use crate::tagging::MediaTags;

/// Playlist context for `{playlist_*}` template fields and `.m3u8` files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlaylistTags {
    pub artist: Option<String>,
    pub playlist_id: Option<String>,
    pub title: Option<String>,
    /// One-based position of the track inside the playlist.
    pub track: u32,
}

/// Values available to the path templates.
#[derive(Debug, Clone, Default)]
pub struct TemplateContext {
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub album_id: Option<String>,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub composer: Option<String>,
    pub composer_id: Option<String>,
    pub date: Option<String>,
    pub disc: Option<u32>,
    pub disc_total: Option<u32>,
    pub media_type: Option<String>,
    pub playlist_artist: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_title: Option<String>,
    pub playlist_track: Option<u32>,
    pub title: Option<String>,
    pub title_id: Option<String>,
    pub track: Option<u32>,
    pub track_total: Option<u32>,
}

impl TemplateContext {
    pub fn from_tags(tags: &MediaTags, playlist: Option<&PlaylistTags>) -> Self {
        Self {
            album: tags.album.clone(),
            album_artist: tags.album_artist.clone(),
            album_id: tags.album_id.map(|v| v.to_string()),
            artist: tags.artist.clone(),
            artist_id: tags.artist_id.map(|v| v.to_string()),
            composer: tags.composer.clone(),
            composer_id: tags.composer_id.map(|v| v.to_string()),
            date: tags.date.clone(),
            disc: tags.disc.map(u32::from),
            disc_total: tags.disc_total.map(u32::from),
            media_type: tags.media_type.map(|v| v.to_string()),
            playlist_artist: playlist.and_then(|p| p.artist.clone()),
            playlist_id: playlist.and_then(|p| p.playlist_id.clone()),
            playlist_title: playlist.and_then(|p| p.title.clone()),
            playlist_track: playlist.map(|p| p.track),
            title: tags.title.clone(),
            title_id: tags.title_id.map(|v| v.to_string()),
            track: tags.track.map(u32::from),
            track_total: tags.track_total.map(u32::from),
        }
    }
}

enum FieldValue<'a> {
    Str(Option<&'a str>),
    Num(Option<u32>),
}

fn resolve<'a>(name: &str, ctx: &'a TemplateContext) -> Option<(FieldValue<'a>, &'static str)> {
    let field = match name {
        "album" => (FieldValue::Str(ctx.album.as_deref()), "Unknown Album"),
        "album_artist" => (
            FieldValue::Str(ctx.album_artist.as_deref()),
            "Unknown Artist",
        ),
        "album_id" => (FieldValue::Str(ctx.album_id.as_deref()), "Unknown Album ID"),
        "artist" => (FieldValue::Str(ctx.artist.as_deref()), "Unknown Artist"),
        "artist_id" => (
            FieldValue::Str(ctx.artist_id.as_deref()),
            "Unknown Artist ID",
        ),
        "composer" => (FieldValue::Str(ctx.composer.as_deref()), "Unknown Composer"),
        "composer_id" => (
            FieldValue::Str(ctx.composer_id.as_deref()),
            "Unknown Composer ID",
        ),
        "date" => (FieldValue::Str(ctx.date.as_deref()), "Unknown Date"),
        "disc" => (FieldValue::Num(ctx.disc), ""),
        "disc_total" => (FieldValue::Num(ctx.disc_total), ""),
        "media_type" => (
            FieldValue::Str(ctx.media_type.as_deref()),
            "Unknown Media Type",
        ),
        "playlist_artist" => (
            FieldValue::Str(ctx.playlist_artist.as_deref()),
            "Unknown Playlist Artist",
        ),
        "playlist_id" => (
            FieldValue::Str(ctx.playlist_id.as_deref()),
            "Unknown Playlist ID",
        ),
        "playlist_title" => (
            FieldValue::Str(ctx.playlist_title.as_deref()),
            "Unknown Playlist Title",
        ),
        "playlist_track" => (FieldValue::Num(ctx.playlist_track), ""),
        "title" => (FieldValue::Str(ctx.title.as_deref()), "Unknown Title"),
        "title_id" => (FieldValue::Str(ctx.title_id.as_deref()), "Unknown Title ID"),
        "track" => (FieldValue::Num(ctx.track), ""),
        "track_total" => (FieldValue::Num(ctx.track_total), ""),
        _ => return None,
    };
    Some(field)
}

fn format_number(value: u32, spec: Option<&str>) -> String {
    let Some(spec) = spec else {
        return value.to_string();
    };
    if spec.is_empty() {
        return value.to_string();
    }
    let trimmed = spec.strip_suffix('d').unwrap_or(spec);
    if trimmed.chars().all(|c| c.is_ascii_digit()) && !trimmed.is_empty() {
        if let Ok(width) = trimmed.parse::<usize>() {
            return format!("{value:0width$}");
        }
    }
    value.to_string()
}

fn format_field(name: &str, spec: Option<&str>, ctx: &TemplateContext) -> Option<String> {
    let (value, fallback) = resolve(name, ctx)?;
    let rendered = match value {
        FieldValue::Str(Some(s)) => s.to_string(),
        FieldValue::Str(None) => fallback.to_string(),
        FieldValue::Num(Some(n)) => format_number(n, spec),
        FieldValue::Num(None) => fallback.to_string(),
    };
    Some(rendered)
}

/// Render `template` with `ctx`. Unknown placeholders are left untouched.
pub fn format_template(template: &str, ctx: &TemplateContext) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    out.push('{');
                    continue;
                }
                let mut field = String::new();
                let mut closed = false;
                for ch in chars.by_ref() {
                    if ch == '}' {
                        closed = true;
                        break;
                    }
                    field.push(ch);
                }
                if !closed {
                    out.push('{');
                    out.push_str(&field);
                    continue;
                }
                let (name, spec) = match field.split_once(':') {
                    Some((n, s)) => (n.trim(), Some(s)),
                    None => (field.trim(), None),
                };
                match format_field(name, spec, ctx) {
                    Some(rendered) => out.push_str(&rendered),
                    None => {
                        out.push('{');
                        out.push_str(&field);
                        out.push('}');
                    }
                }
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                }
                out.push('}');
            }
            other => out.push(other),
        }
    }
    out
}

/// Replace characters illegal in file names and apply gamdl's truncation.
pub fn sanitize_string(raw: &str, file_ext: Option<&str>, truncate: Option<i64>) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ';' => '_',
            other => other,
        })
        .collect();

    let limit = truncate.and_then(|t| usize::try_from(t).ok());

    let mut out = match file_ext {
        None => {
            let mut s: String = match limit {
                Some(limit) => replaced.chars().take(limit).collect(),
                None => replaced,
            };
            if s.ends_with('.') {
                s.pop();
                s.push('_');
            }
            s
        }
        Some(ext) => {
            let mut s = match limit {
                Some(limit) => replaced
                    .chars()
                    .take(limit.saturating_sub(ext.chars().count()))
                    .collect(),
                None => replaced,
            };
            s.push_str(ext);
            s
        }
    };
    out = out.trim().to_string();
    out
}

/// Resolve the final media path for a song (`.m4a`).
pub fn final_path(
    output_root: &Path,
    tags: &MediaTags,
    playlist: Option<&PlaylistTags>,
    options: &DownloadOptions,
) -> PathBuf {
    final_path_with_ext(output_root, tags, playlist, options, ".m4a")
}

/// Resolve the final media path with an explicit extension (music videos use
/// `.mp4` or `.m4v`).
pub fn final_path_with_ext(
    output_root: &Path,
    tags: &MediaTags,
    playlist: Option<&PlaylistTags>,
    options: &DownloadOptions,
    file_ext: &str,
) -> PathBuf {
    let ctx = TemplateContext::from_tags(tags, playlist);
    let has_album = tags.album.as_deref().is_some_and(|a| !a.is_empty());

    let folder_template = if has_album {
        if tags.compilation == Some(true) {
            &options.template_folder_compilation
        } else {
            &options.template_folder_album
        }
    } else {
        &options.template_folder_no_album
    };
    let file_template = if has_album {
        if tags.disc_total.unwrap_or(0) > 1 {
            &options.template_file_multi_disc
        } else {
            &options.template_file_single_disc
        }
    } else {
        &options.template_file_no_album
    };

    let mut parts: Vec<&str> = folder_template
        .split('/')
        .chain(file_template.split('/'))
        .collect();
    let total = parts.len();
    let mut path = output_root.to_path_buf();
    for (i, part) in parts.drain(..).enumerate() {
        let is_folder = i + 1 < total;
        let formatted = format_template(part, &ctx);
        let sanitized = if is_folder {
            sanitize_string(&formatted, None, options.truncate)
        } else {
            sanitize_string(&formatted, Some(file_ext), options.truncate)
        };
        path.push(sanitized);
    }
    path
}

/// Resolve the `.m3u8` playlist file path for a playlist context.
pub fn playlist_file_path(
    output_root: &Path,
    playlist: &PlaylistTags,
    options: &DownloadOptions,
) -> PathBuf {
    let ctx = TemplateContext::from_tags(&MediaTags::default(), Some(playlist));
    let parts: Vec<&str> = options.template_file_playlist.split('/').collect();
    let total = parts.len();
    let mut path = output_root.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        let is_folder = i + 1 < total;
        let formatted = format_template(part, &ctx);
        let sanitized = if is_folder {
            sanitize_string(&formatted, None, options.truncate)
        } else {
            sanitize_string(&formatted, Some(".m3u8"), options.truncate)
        };
        path.push(sanitized);
    }
    path
}

/// Sidecar lyrics path (`<song>.<lrc|srt|ttml>`).
pub fn lyrics_path(final_path: &Path, format: crate::enums::SyncedLyricsFormat) -> PathBuf {
    final_path.with_extension(format.as_str())
}

/// Sidecar cover path (`Cover.<ext>` next to the media file).
pub fn cover_path(final_path: &Path, extension: &str) -> PathBuf {
    final_path
        .parent()
        .map(|p| p.join(format!("Cover{extension}")))
        .unwrap_or_else(|| PathBuf::from(format!("Cover{extension}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::SyncedLyricsFormat;

    fn sample_tags() -> MediaTags {
        MediaTags {
            album: Some("叶惠美".into()),
            album_artist: Some("周杰伦".into()),
            album_id: Some(535_824_731),
            artist: Some("周杰伦".into()),
            title: Some("晴天".into()),
            track: Some(3),
            track_total: Some(11),
            disc: Some(1),
            disc_total: Some(1),
            date: Some("2003-07-31T00:00:00Z".into()),
            media_type: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn renders_placeholders_and_padding() {
        let ctx = TemplateContext::from_tags(&sample_tags(), None);
        assert_eq!(format_template("{track:02d} {title}", &ctx), "03 晴天");
        assert_eq!(
            format_template("{disc}-{track:02d} {title}", &ctx),
            "1-03 晴天"
        );
        assert_eq!(
            format_template("{album_artist}/{album}", &ctx),
            "周杰伦/叶惠美"
        );
        assert_eq!(format_template("{unknown}", &ctx), "{unknown}");
        assert_eq!(format_template("{{literal}}", &ctx), "{literal}");
    }

    #[test]
    fn uses_fallbacks_for_missing_values() {
        let ctx = TemplateContext::default();
        assert_eq!(format_template("{album}", &ctx), "Unknown Album");
        assert_eq!(
            format_template("{track:02d} {title}", &ctx),
            " Unknown Title"
        );
        assert_eq!(
            format_template("{playlist_title}", &ctx),
            "Unknown Playlist Title"
        );
    }

    #[test]
    fn builds_default_album_path() {
        let opts = DownloadOptions::default();
        let path = final_path(Path::new("/tmp/out"), &sample_tags(), None, &opts);
        assert_eq!(path, PathBuf::from("/tmp/out/周杰伦/叶惠美/03 晴天.m4a"));
    }

    #[test]
    fn multi_disc_and_compilation_templates() {
        let opts = DownloadOptions::default();
        let mut tags = sample_tags();
        tags.disc_total = Some(2);
        let path = final_path(Path::new("/tmp/out"), &tags, None, &opts);
        assert!(path.ends_with("1-03 晴天.m4a"), "{path:?}");

        tags.compilation = Some(true);
        let path = final_path(Path::new("/tmp/out"), &tags, None, &opts);
        assert_eq!(
            path,
            PathBuf::from("/tmp/out/Compilations/叶惠美/1-03 晴天.m4a")
        );
    }

    #[test]
    fn no_album_falls_back_to_unknown_album() {
        let opts = DownloadOptions::default();
        let mut tags = sample_tags();
        tags.album = None;
        tags.track = None;
        let path = final_path(Path::new("/tmp/out"), &tags, None, &opts);
        assert_eq!(
            path,
            PathBuf::from("/tmp/out/周杰伦/Unknown Album/晴天.m4a")
        );
    }

    #[test]
    fn sanitizes_illegal_characters_and_truncates() {
        assert_eq!(
            sanitize_string("a/b:c*d?e\"f<g>h|i;j", None, None),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(sanitize_string("  name. ", None, None), "name.");
        assert_eq!(sanitize_string("name.", None, None), "name_");
        assert_eq!(sanitize_string("a:b", Some(".m4a"), None), "a_b.m4a");
        let opts = DownloadOptions {
            truncate: Some(8),
            ..Default::default()
        };
        let mut tags = sample_tags();
        tags.title = Some("a very long title".into());
        let path = final_path(Path::new("/tmp"), &tags, None, &opts);
        let file = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(file.chars().count(), 8);
        assert!(file.ends_with(".m4a"));
    }

    #[test]
    fn playlist_file_path_uses_playlist_template() {
        let opts = DownloadOptions::default();
        let playlist = PlaylistTags {
            artist: Some("Apple Music".into()),
            playlist_id: Some("pl.123".into()),
            title: Some("我的歌单".into()),
            track: 1,
        };
        let path = playlist_file_path(Path::new("/tmp/out"), &playlist, &opts);
        assert_eq!(
            path,
            PathBuf::from("/tmp/out/Playlists/Apple Music/我的歌单.m3u8")
        );
    }

    #[test]
    fn sidecar_paths_sit_next_to_the_media_file() {
        let media = Path::new("/tmp/out/周杰伦/叶惠美/03 晴天.m4a");
        assert_eq!(
            lyrics_path(media, SyncedLyricsFormat::Lrc),
            PathBuf::from("/tmp/out/周杰伦/叶惠美/03 晴天.lrc")
        );
        assert_eq!(
            cover_path(media, ".jpg"),
            PathBuf::from("/tmp/out/周杰伦/叶惠美/Cover.jpg")
        );
    }
}
