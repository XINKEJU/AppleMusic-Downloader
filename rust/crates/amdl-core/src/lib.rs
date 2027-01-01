//! AMDL core library — download options, settings, enums and helpers.
//!
//! This crate is the Rust replacement for `amdl`'s Python core. The download
//! engine (Apple Music API client, Widevine decryption, muxing) is ported
//! incrementally; see `docs/rust-rewrite-plan.md` for the module map.

pub mod apple_music;
pub mod collection;
pub mod converter;
pub mod cookies;
pub mod cover;
pub mod db;
pub mod deps;
pub mod download;
pub mod duration;
pub mod engine;
pub mod enums;
pub mod error;
pub mod hls;
pub mod interface;
pub mod itunes;
pub mod library;
pub mod local_library;
pub mod lyrics;
pub mod m3u8;
pub mod native_lite;
pub mod options;
pub mod paths;
pub mod playback;
pub mod playlist;
pub mod settings;
pub mod tagging;
pub mod task;
pub mod template;
pub mod widevine_cdm;
pub mod wrapper;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Public API info payload (mirrors `GET /api/info`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct ApiInfo {
    pub api_version: String,
    pub supported_codecs_song: Vec<ValueLabel>,
    pub supported_codecs_music_video: Vec<ValueLabel>,
    pub supported_cover_formats: Vec<ValueLabel>,
    pub supported_download_modes: Vec<ValueLabel>,
    pub supported_audio_conversion_formats: Vec<&'static str>,
    pub supported_video_conversion_formats: Vec<&'static str>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ValueLabel {
    pub value: &'static str,
    pub label: &'static str,
}

impl ApiInfo {
    pub fn current() -> Self {
        use enums::{CoverFormat, MusicVideoCodec, SongCodec};
        let map = |pairs: Vec<(&'static str, &'static str)>| {
            pairs
                .into_iter()
                .map(|(value, label)| ValueLabel { value, label })
                .collect()
        };
        Self {
            api_version: VERSION.to_string(),
            supported_codecs_song: map(SongCodec::ALL.iter().map(|c| (c.as_str(), c.label())).collect()),
            supported_codecs_music_video: map(
                MusicVideoCodec::ALL
                    .iter()
                    .map(|c| (c.as_str(), c.label()))
                    .collect(),
            ),
            supported_cover_formats: map(CoverFormat::ALL.iter().map(|c| (c.as_str(), c.label())).collect()),
            // The native engine always uses its built-in HLS downloader. The
            // legacy `download_mode` setting is still accepted for backwards
            // compatibility but has no effect, so no selectable modes are
            // advertised (the settings UI hides the selector when empty).
            supported_download_modes: Vec::new(),
            supported_audio_conversion_formats: converter::audio_formats(),
            supported_video_conversion_formats: converter::video_formats(),
        }
    }
}
