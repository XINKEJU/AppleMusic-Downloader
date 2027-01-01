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
    pub supported_drm_backends: Vec<ValueLabel>,
    pub supported_audio_conversion_formats: Vec<&'static str>,
    pub supported_video_conversion_formats: Vec<&'static str>,
    /// Capabilities that are recognised but intentionally not implemented.
    /// Clients can surface these instead of discovering them through errors.
    pub unsupported_capabilities: Vec<UnsupportedCapability>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ValueLabel {
    pub value: &'static str,
    pub label: &'static str,
}

/// One explicitly unsupported capability reported by `GET /api/info`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct UnsupportedCapability {
    /// Stable identifier for programmatic callers (e.g. `playready`).
    pub id: &'static str,
    pub label: &'static str,
    /// Human-readable explanation of what is unsupported and what happens instead.
    pub detail: &'static str,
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
            // Only the Widevine CDM is wired into the native engine. PlayReady
            // was evaluated and deferred; see `docs/playready-evaluation.md`.
            supported_drm_backends: vec![ValueLabel {
                value: "widevine",
                label: "Widevine",
            }],
            supported_audio_conversion_formats: converter::audio_formats(),
            supported_video_conversion_formats: converter::video_formats(),
            // Keep this list aligned with `docs/rust-porting-gap.md` and
            // `docs/rust-porting-tasks.md` (G-17/G-18). `post` and `artist`
            // media are no longer listed because G-15/G-16 implemented them.
            unsupported_capabilities: vec![
                UnsupportedCapability {
                    id: "playready",
                    label: "PlayReady DRM (--drm-backend playready / --prd-path)",
                    detail: "The native engine only ships the Widevine backend; PlayReady is deferred (docs/playready-evaluation.md).",
                },
                UnsupportedCapability {
                    id: "quality_post_ask",
                    label: "Interactive quality selection for uploaded videos (--uploaded-video-quality ask)",
                    detail: "No interactive prompt is available: uploaded videos always download the best available rendition.",
                },
                UnsupportedCapability {
                    id: "external_downloaders",
                    label: "External downloaders (yt-dlp / N_m3u8DL-RE / MP4Box)",
                    detail: "The built-in HLS downloader and tag writer are always used; download_mode, nm3u8dlre_path and mp4box_path are compatibility placeholders.",
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_info_lists_unsupported_capabilities_explicitly() {
        let info = ApiInfo::current();
        let json = serde_json::to_value(&info).expect("serialize api info");
        // PlayReady is the remaining DRM gap; post/artist were implemented in G-15/G-16.
        let unsupported: Vec<&str> = json["unsupported_capabilities"]
            .as_array()
            .expect("unsupported_capabilities array")
            .iter()
            .map(|item| item["id"].as_str().expect("id"))
            .collect();
        assert_eq!(unsupported, vec!["playready", "quality_post_ask", "external_downloaders"]);
        for item in json["unsupported_capabilities"].as_array().expect("array") {
            assert!(
                item["label"].as_str().is_some_and(|s| !s.is_empty()),
                "label present"
            );
            assert!(
                item["detail"].as_str().is_some_and(|s| !s.is_empty()),
                "detail present"
            );
        }
        let backends: Vec<&str> = json["supported_drm_backends"]
            .as_array()
            .expect("supported_drm_backends array")
            .iter()
            .map(|item| item["value"].as_str().expect("value"))
            .collect();
        assert_eq!(backends, vec!["widevine"]);
        assert!(info.supported_download_modes.is_empty());
    }
}
