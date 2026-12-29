//! Minimal HLS (m3u8) parser covering what the stream-selection code needs:
//! `#EXT-X-STREAM-INF` variants, `#EXT-X-KEY` DRM entries and segment URIs.

#[derive(Debug, Clone, Default)]
pub struct Variant {
    pub uri: String,
    pub audio: Option<String>,
    pub codecs: Option<String>,
    pub bandwidth: Option<u64>,
    pub average_bandwidth: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Key {
    pub method: Option<String>,
    pub uri: Option<String>,
    pub keyformat: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct M3u8 {
    pub variants: Vec<Variant>,
    pub keys: Vec<Key>,
    pub segments: Vec<String>,
}

/// Parse an attribute list such as `AUDIO="audio-stereo-256",CODECS="mp4a.40.2"`.
pub fn parse_attributes(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    let len = bytes.len();
    while i < len {
        // key
        let key_start = i;
        while i < len && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        let key = raw[key_start..i].trim().to_string();
        if i >= len || bytes[i] != b'=' {
            if i < len {
                i += 1;
            }
            continue;
        }
        i += 1; // skip '='
        // value
        let value;
        if i < len && bytes[i] == b'"' {
            i += 1;
            let val_start = i;
            while i < len && bytes[i] != b'"' {
                i += 1;
            }
            value = raw[val_start..i].to_string();
            if i < len {
                i += 1; // closing quote
            }
        } else {
            let val_start = i;
            while i < len && bytes[i] != b',' {
                i += 1;
            }
            value = raw[val_start..i].trim().to_string();
        }
        if !key.is_empty() {
            out.push((key, value));
        }
        // skip separator
        while i < len && bytes[i] != b',' {
            i += 1;
        }
        if i < len {
            i += 1;
        }
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

pub fn parse(content: &str) -> M3u8 {
    let mut out = M3u8::default();
    let mut pending_variant: Option<Variant> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = parse_attributes(rest);
            pending_variant = Some(Variant {
                uri: String::new(),
                audio: attr(&attrs, "AUDIO").map(|s| s.to_string()),
                codecs: attr(&attrs, "CODECS").map(|s| s.to_string()),
                bandwidth: attr(&attrs, "BANDWIDTH").and_then(|s| s.parse().ok()),
                average_bandwidth: attr(&attrs, "AVERAGE-BANDWIDTH").and_then(|s| s.parse().ok()),
            });
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            let attrs = parse_attributes(rest);
            out.keys.push(Key {
                method: attr(&attrs, "METHOD").map(|s| s.to_string()),
                uri: attr(&attrs, "URI").map(|s| s.to_string()),
                keyformat: attr(&attrs, "KEYFORMAT").map(|s| s.to_string()),
            });
        } else if line.starts_with('#') {
            continue;
        } else if let Some(mut variant) = pending_variant.take() {
            variant.uri = line.to_string();
            out.variants.push(variant);
        } else {
            out.segments.push(line.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_attributes_with_quoted_commas() {
        let attrs = parse_attributes(
            r#"AUDIO="audio-alac-stereo-48000-24",CODECS="alac,mp4a.40.2",AVERAGE-BANDWIDTH=1000"#,
        );
        assert_eq!(attr(&attrs, "AUDIO"), Some("audio-alac-stereo-48000-24"));
        assert_eq!(attr(&attrs, "CODECS"), Some("alac,mp4a.40.2"));
        assert_eq!(attr(&attrs, "AVERAGE-BANDWIDTH"), Some("1000"));
    }

    #[test]
    fn parses_master_playlist_variants() {
        let content = "#EXTM3U\n\
#EXT-X-STREAM-INF:AUDIO=\"audio-stereo-256\",CODECS=\"mp4a.40.2\",AVERAGE-BANDWIDTH=256000\n\
audio_stereo_256.m3u8\n\
#EXT-X-STREAM-INF:AUDIO=\"audio-alac-stereo-48000-24\",CODECS=\"alac\",AVERAGE-BANDWIDTH=900000\n\
audio_alac.m3u8\n";
        let m = parse(content);
        assert_eq!(m.variants.len(), 2);
        assert_eq!(m.variants[0].audio.as_deref(), Some("audio-stereo-256"));
        assert_eq!(m.variants[0].uri, "audio_stereo_256.m3u8");
        assert_eq!(m.variants[1].average_bandwidth, Some(900000));
    }

    #[test]
    fn parses_drm_keys() {
        let content = "#EXTM3U\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://key\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n\
#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:text/plain;base64,AAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n\
seg1.m4s\n";
        let m = parse(content);
        assert_eq!(m.keys.len(), 2);
        assert_eq!(m.keys[0].keyformat.as_deref(), Some("com.apple.streamingkeydelivery"));
        assert_eq!(m.keys[0].uri.as_deref(), Some("skd://key"));
        assert_eq!(
            m.keys[1].keyformat.as_deref(),
            Some("urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed")
        );
        assert_eq!(m.segments, vec!["seg1.m4s".to_string()]);
    }
}
