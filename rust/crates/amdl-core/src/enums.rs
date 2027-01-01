//! Enumerations shared by the API, CLI and core download engine.
//!
//! Wire values mirror the legacy Python implementation (kebab-case), while
//! deserialization tolerates the common snake_case / upper-case spellings that
//! older clients and hand-written `settings.json` files used.

use serde::{Deserialize, Deserializer, Serialize};

fn de_from_str<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: FromWire,
{
    let raw = String::deserialize(deserializer)?;
    T::from_wire(&raw).ok_or_else(|| serde::de::Error::custom(format!("unknown value: {raw}")))
}

/// Parse a wire value, normalising case and `_`/`-` differences.
pub trait FromWire: Sized {
    fn from_wire(raw: &str) -> Option<Self>;
}

/// Listing of accepted wire values (for CLI errors and help).
pub trait WireEnum: FromWire + Sized {
    fn valid_values() -> Vec<&'static str>;
}

fn normalise(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('_', "-")
}

macro_rules! wire_enum {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
        pub enum $name {
            $(
                #[serde(rename = $value)]
                $variant,
            )+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(&self) -> &'static str {
                match self {
                    $($name::$variant => $value),+
                }
            }

            pub fn label(&self) -> &'static str {
                match self {
                    $($name::$variant => stringify!($variant)),+
                }
            }
        }

        impl FromWire for $name {
            fn from_wire(raw: &str) -> Option<Self> {
                let key = normalise(raw);
                match key.as_str() {
                    $($value => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                de_from_str(deserializer)
            }
        }

        impl WireEnum for $name {
            fn valid_values() -> Vec<&'static str> {
                Self::ALL.iter().map(|value| value.as_str()).collect()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

wire_enum!(DownloadMode {
    Ytdlp => "ytdlp",
    Nm3u8dlre => "nm3u8dlre",
});

wire_enum!(SongCodec {
    AacWeb => "aac-web",
    AacHeWeb => "aac-he-web",
    Aac => "aac",
    AacHe => "aac-he",
    AacBinaural => "aac-binaural",
    AacDownmix => "aac-downmix",
    AacHeBinaural => "aac-he-binaural",
    AacHeDownmix => "aac-he-downmix",
    Atmos => "atmos",
    Ac3 => "ac3",
    Alac => "alac",
    Ask => "ask",
});

impl SongCodec {
    /// Web (DRM-protected, Widevine) codecs end with `-web`.
    pub fn is_web(&self) -> bool {
        self.as_str().ends_with("-web")
    }
}

wire_enum!(MusicVideoCodec {
    H264 => "h264",
    H265 => "h265",
    Ask => "ask",
});

wire_enum!(CoverFormat {
    Jpg => "jpg",
    Png => "png",
    Raw => "raw",
});

wire_enum!(SyncedLyricsFormat {
    Lrc => "lrc",
    Srt => "srt",
    Ttml => "ttml",
});

wire_enum!(UploadedVideoQuality {
    Best => "best",
    Ask => "ask",
});

wire_enum!(ArtistMediaType {
    MainAlbums => "main-albums",
    CompilationAlbums => "compilation-albums",
    LiveAlbums => "live-albums",
    SinglesEps => "singles-eps",
    AllAlbums => "all-albums",
    TopSongs => "top-songs",
    MusicVideos => "music-videos",
});

impl ArtistMediaType {
    /// `(relation_key, type_key)` inside an artist payload, mirroring gamdl's
    /// `ARTIST_AUTO_SELECT_KEY_MAP`.
    pub fn path_key(&self) -> (&'static str, &'static str) {
        match self {
            Self::MainAlbums => ("views", "full-albums"),
            Self::CompilationAlbums => ("views", "compilation-albums"),
            Self::LiveAlbums => ("views", "live-albums"),
            Self::SinglesEps => ("views", "singles"),
            Self::AllAlbums => ("relationships", "albums"),
            Self::TopSongs => ("views", "top-songs"),
            Self::MusicVideos => ("relationships", "music-videos"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_spellings() {
        assert_eq!(SongCodec::from_wire("AAC_WEB"), Some(SongCodec::AacWeb));
        assert_eq!(SongCodec::from_wire("aac-web"), Some(SongCodec::AacWeb));
        assert_eq!(DownloadMode::from_wire("YTDLP"), Some(DownloadMode::Ytdlp));
        assert_eq!(CoverFormat::from_wire("jpg"), Some(CoverFormat::Jpg));
        assert!(SongCodec::from_wire("nope").is_none());
    }

    #[test]
    fn serialises_wire_values() {
        assert_eq!(serde_json::to_string(&SongCodec::AacWeb).unwrap(), "\"aac-web\"");
        assert_eq!(serde_json::to_string(&SyncedLyricsFormat::Lrc).unwrap(), "\"lrc\"");
    }

    #[test]
    fn web_codec_detection() {
        assert!(SongCodec::AacWeb.is_web());
        assert!(!SongCodec::Alac.is_web());
    }

    #[test]
    fn artist_media_types_map_to_gamdl_paths() {
        assert_eq!(ArtistMediaType::from_wire("main-albums"), Some(ArtistMediaType::MainAlbums));
        assert_eq!(ArtistMediaType::from_wire("singles_eps"), Some(ArtistMediaType::SinglesEps));
        assert_eq!(ArtistMediaType::from_wire("all_albums"), Some(ArtistMediaType::AllAlbums));
        assert!(ArtistMediaType::from_wire("nope").is_none());
        assert_eq!(ArtistMediaType::TopSongs.path_key(), ("views", "top-songs"));
        assert_eq!(
            ArtistMediaType::AllAlbums.path_key(),
            ("relationships", "albums")
        );
        assert_eq!(
            ArtistMediaType::MusicVideos.path_key(),
            ("relationships", "music-videos")
        );
    }
}
