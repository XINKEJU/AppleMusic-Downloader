//! Single source of truth for download options (API schema + core input).
//!
//! Mirrors `amdl.options.DownloadOptions`: same field names, defaults and
//! validation rules, so existing clients and `settings.json` keep working.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::converter;
use crate::enums::{
    ArtistMediaType, CoverFormat, DownloadMode, MusicVideoCodec, SongCodec, SyncedLyricsFormat,
    UploadedVideoQuality,
};
use crate::paths;

pub const TEMPLATE_FOLDER_ALBUM: &str = "{album_artist}/{album}";
pub const TEMPLATE_FOLDER_COMPILATION: &str = "Compilations/{album}";
pub const TEMPLATE_FILE_SINGLE_DISC: &str = "{track:02d} {title}";
pub const TEMPLATE_FILE_MULTI_DISC: &str = "{disc}-{track:02d} {title}";
pub const TEMPLATE_FOLDER_NO_ALBUM: &str = "{artist}/Unknown Album";
pub const TEMPLATE_FILE_NO_ALBUM: &str = "{title}";
pub const TEMPLATE_FILE_PLAYLIST: &str = "Playlists/{playlist_artist}/{playlist_title}";
pub const TEMPLATE_DATE: &str = "%Y-%m-%dT%H:%M:%SZ";

fn default_output_path() -> String {
    "./Apple Music".into()
}
fn default_temp_path() -> String {
    "./temp".into()
}
fn default_nm3u8dlre_path() -> String {
    "N_m3u8DL-RE".into()
}
fn default_ffmpeg_path() -> String {
    "ffmpeg".into()
}
fn default_mp4box_path() -> String {
    "MP4Box".into()
}
fn default_max_concurrent() -> u8 {
    2
}
fn default_cover_size() -> u32 {
    1200
}
fn default_language() -> String {
    "en-US".into()
}
fn default_log_level() -> String {
    "INFO".into()
}
fn default_tpl(value: &'static str) -> String {
    value.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadOptions {
    pub urls: Vec<String>,
    pub cookies_path: String,
    pub output_path: String,
    pub temp_path: String,
    pub wvd_path: Option<String>,
    pub nm3u8dlre_path: String,
    pub ffmpeg_path: String,
    pub mp4box_path: String,
    pub max_concurrent_downloads: u8,
    pub download_mode: DownloadMode,
    pub codec_song: SongCodec,
    pub codec_music_video: MusicVideoCodec,
    /// Optional explicit song codec preference chain (gamdl
    /// `--song-codec-priority`). `None` keeps the built-in fallback chain.
    pub song_codec_priority: Option<Vec<SongCodec>>,
    /// Optional explicit music-video codec preference chain.
    pub music_video_codec_priority: Option<Vec<MusicVideoCodec>>,
    /// Cap for music-video stream resolution in pixels (`--music-video-resolution`).
    pub music_video_resolution: Option<u32>,
    #[serde(alias = "quality_uploaded_video")]
    pub quality_post: UploadedVideoQuality,
    /// Artist page media type (`--artist-auto-select`). When set, every item
    /// of that media type is selected (gamdl auto-select behaviour); when
    /// absent the first item of `main-albums` is selected (legacy default).
    pub artist_auto_select: Option<ArtistMediaType>,
    /// Optional wrapper-v2 overrides (CLI flags / API callers); unset falls
    /// back to `settings.json` and `AMDL_WRAPPER_*` environment variables.
    pub use_wrapper: bool,
    pub wrapper_url: Option<String>,
    pub wrapper_decrypt_host: Option<String>,
    pub wrapper_decrypt_port: Option<u16>,
    pub synced_lyrics_format: SyncedLyricsFormat,
    pub cover_format: CoverFormat,
    pub cover_size: u32,
    pub truncate: Option<i64>,
    pub audio_format: Option<String>,
    pub video_format: Option<String>,
    pub template_folder_album: String,
    pub template_folder_compilation: String,
    pub template_file_single_disc: String,
    pub template_file_multi_disc: String,
    pub template_folder_no_album: String,
    pub template_file_no_album: String,
    pub template_file_playlist: String,
    pub template_date: String,
    pub exclude_tags: Option<String>,
    pub overwrite: bool,
    pub save_cover: bool,
    pub save_playlist: bool,
    pub synced_lyrics_only: bool,
    pub no_synced_lyrics: bool,
    /// Deprecated compatibility switch; gamdl 3.x has no equivalent.
    pub disable_music_video_skip: bool,
    pub read_urls_as_txt: bool,
    pub language: String,
    pub log_level: String,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            urls: Vec::new(),
            cookies_path: String::new(),
            output_path: default_output_path(),
            temp_path: default_temp_path(),
            wvd_path: None,
            nm3u8dlre_path: default_nm3u8dlre_path(),
            ffmpeg_path: default_ffmpeg_path(),
            mp4box_path: default_mp4box_path(),
            max_concurrent_downloads: default_max_concurrent(),
            download_mode: DownloadMode::Ytdlp,
            codec_song: SongCodec::Ask,
            codec_music_video: MusicVideoCodec::H264,
            song_codec_priority: None,
            music_video_codec_priority: None,
            music_video_resolution: None,
            quality_post: UploadedVideoQuality::Best,
            artist_auto_select: None,
            use_wrapper: false,
            wrapper_url: None,
            wrapper_decrypt_host: None,
            wrapper_decrypt_port: None,
            synced_lyrics_format: SyncedLyricsFormat::Lrc,
            cover_format: CoverFormat::Jpg,
            cover_size: default_cover_size(),
            truncate: None,
            audio_format: None,
            video_format: None,
            template_folder_album: default_tpl(TEMPLATE_FOLDER_ALBUM),
            template_folder_compilation: default_tpl(TEMPLATE_FOLDER_COMPILATION),
            template_file_single_disc: default_tpl(TEMPLATE_FILE_SINGLE_DISC),
            template_file_multi_disc: default_tpl(TEMPLATE_FILE_MULTI_DISC),
            template_folder_no_album: default_tpl(TEMPLATE_FOLDER_NO_ALBUM),
            template_file_no_album: default_tpl(TEMPLATE_FILE_NO_ALBUM),
            template_file_playlist: default_tpl(TEMPLATE_FILE_PLAYLIST),
            template_date: default_tpl(TEMPLATE_DATE),
            exclude_tags: None,
            overwrite: false,
            save_cover: false,
            save_playlist: false,
            synced_lyrics_only: false,
            no_synced_lyrics: false,
            disable_music_video_skip: false,
            read_urls_as_txt: false,
            language: default_language(),
            log_level: default_log_level(),
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("urls must contain at least one entry")]
    NoUrls,
    #[error("cookies_path must not be empty")]
    EmptyCookiesPath,
    #[error("cookies file not found: {0}")]
    CookiesNotFound(String),
    #[error("max_concurrent_downloads must be between 1 and 16")]
    ConcurrencyOutOfRange,
    #[error("cover_size must be between 50 and 5000")]
    CoverSizeOutOfRange,
    #[error("invalid log level: {0}")]
    InvalidLogLevel(String),
    #[error("unsupported audio format: {0}")]
    UnsupportedAudioFormat(String),
    #[error("unsupported video format: {0}")]
    UnsupportedVideoFormat(String),
}

impl DownloadOptions {
    /// Apply the same normalisation the Pydantic validators performed.
    pub fn normalise(&mut self) {
        self.wvd_path = normalise_opt_string(self.wvd_path.take());
        self.exclude_tags = normalise_opt_string(self.exclude_tags.take());
        self.wrapper_url = normalise_opt_string(self.wrapper_url.take());
        self.wrapper_decrypt_host = normalise_opt_string(self.wrapper_decrypt_host.take());
        if self.song_codec_priority.as_ref().is_some_and(|v| v.is_empty()) {
            self.song_codec_priority = None;
        }
        if self
            .music_video_codec_priority
            .as_ref()
            .is_some_and(|v| v.is_empty())
        {
            self.music_video_codec_priority = None;
        }
        if self.music_video_resolution == Some(0) {
            self.music_video_resolution = None;
        }
        if self.truncate.is_some_and(|n| n <= 0) {
            self.truncate = None;
        }
        self.log_level = self.log_level.trim().to_uppercase();
        if self.log_level.is_empty() {
            self.log_level = default_log_level();
        }
        self.audio_format = normalise_opt_string(self.audio_format.take()).map(|s| s.to_lowercase());
        self.video_format = normalise_opt_string(self.video_format.take()).map(|s| s.to_lowercase());

        let templates = [
            (&mut self.template_folder_album, TEMPLATE_FOLDER_ALBUM),
            (&mut self.template_folder_compilation, TEMPLATE_FOLDER_COMPILATION),
            (&mut self.template_file_single_disc, TEMPLATE_FILE_SINGLE_DISC),
            (&mut self.template_file_multi_disc, TEMPLATE_FILE_MULTI_DISC),
            (&mut self.template_folder_no_album, TEMPLATE_FOLDER_NO_ALBUM),
            (&mut self.template_file_no_album, TEMPLATE_FILE_NO_ALBUM),
            (&mut self.template_file_playlist, TEMPLATE_FILE_PLAYLIST),
            (&mut self.template_date, TEMPLATE_DATE),
        ];
        for (slot, default) in templates {
            if slot.trim().is_empty() {
                *slot = default.to_string();
            }
        }
    }

    /// Resolve `output_path` into a writable directory. Relative paths are
    /// anchored to the CWD when writable, otherwise to the user data dir.
    pub fn output_root(&self) -> PathBuf {
        paths::resolve_writable_dir(&self.output_path)
    }

    /// Resolve `temp_path` with the same rules as [`Self::output_root`].
    pub fn temp_root(&self) -> PathBuf {
        paths::resolve_writable_dir(&self.temp_path)
    }

    /// Validate and return the resolved cookies path (absolute when found).
    pub fn validate(&self) -> Result<PathBuf, ValidationError> {
        if self.urls.is_empty() || self.urls.iter().all(|u| u.trim().is_empty()) {
            return Err(ValidationError::NoUrls);
        }
        if !(1..=16).contains(&self.max_concurrent_downloads) {
            return Err(ValidationError::ConcurrencyOutOfRange);
        }
        if !(50..=5000).contains(&self.cover_size) {
            return Err(ValidationError::CoverSizeOutOfRange);
        }
        const LOG_LEVELS: &[&str] = &["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];
        if !LOG_LEVELS.contains(&self.log_level.as_str()) {
            return Err(ValidationError::InvalidLogLevel(self.log_level.clone()));
        }
        if let Some(fmt) = &self.audio_format {
            if !converter::is_audio_format(fmt) {
                return Err(ValidationError::UnsupportedAudioFormat(fmt.clone()));
            }
        }
        if let Some(fmt) = &self.video_format {
            if !converter::is_video_format(fmt) {
                return Err(ValidationError::UnsupportedVideoFormat(fmt.clone()));
            }
        }
        let cookies = self.cookies_path.trim();
        if cookies.is_empty() {
            return Err(ValidationError::EmptyCookiesPath);
        }
        let direct = PathBuf::from(cookies);
        if direct.is_file() {
            return Ok(direct);
        }
        let in_data_dir = paths::data_dir().join(cookies);
        if in_data_dir.is_file() {
            return Ok(in_data_dir);
        }
        Err(ValidationError::CookiesNotFound(cookies.to_string()))
    }
}

fn normalise_opt_string(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_legacy() {
        let opts = DownloadOptions::default();
        assert_eq!(opts.output_path, "./Apple Music");
        assert_eq!(opts.temp_path, "./temp");
        assert_eq!(opts.max_concurrent_downloads, 2);
        assert_eq!(opts.codec_song, SongCodec::Ask);
        assert_eq!(opts.cover_size, 1200);
        assert_eq!(opts.log_level, "INFO");
    }

    #[test]
    fn deserialises_partial_json_with_alias() {
        let json = r#"{
            "urls": ["https://music.apple.com/song/1"],
            "cookies_path": "/tmp/cookies.txt",
            "quality_uploaded_video": "BEST",
            "codec_song": "ALAC",
            "truncate": 0
        }"#;
        let mut opts: DownloadOptions = serde_json::from_str(json).unwrap();
        assert_eq!(opts.quality_post, UploadedVideoQuality::Best);
        assert_eq!(opts.codec_song, SongCodec::Alac);
        assert_eq!(opts.cover_format, CoverFormat::Jpg);
        opts.normalise();
        assert_eq!(opts.truncate, None);
    }

    #[test]
    fn validation_catches_bad_inputs() {
        let mut opts = DownloadOptions::default();
        assert_eq!(opts.validate(), Err(ValidationError::NoUrls));
        opts.urls = vec!["https://music.apple.com/song/1".into()];
        assert_eq!(opts.validate(), Err(ValidationError::EmptyCookiesPath));
        opts.cookies_path = "/definitely/missing/cookies.txt".into();
        assert!(matches!(
            opts.validate(),
            Err(ValidationError::CookiesNotFound(_))
        ));
        opts.max_concurrent_downloads = 99;
        assert_eq!(opts.validate(), Err(ValidationError::ConcurrencyOutOfRange));
    }
}
