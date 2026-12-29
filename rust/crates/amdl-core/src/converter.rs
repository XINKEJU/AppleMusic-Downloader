//! Audio / video format conversion presets (FFmpeg argument templates).
//!
//! Mirrors `amdl.converter` so the HTTP API's `/api/info` advertises the same
//! supported conversion formats.

/// Each entry is `(codec_args, quality_args)`.
pub const AUDIO_PRESETS: &[(&str, &[&str], &[&str])] = &[
    (
        "mp3",
        &["-c:a", "libmp3lame"],
        &["-b:a", "320k", "-id3v2_version", "3", "-write_id3v1", "1"],
    ),
    ("flac", &["-c:a", "flac"], &["-compression_level", "8"]),
    ("wav", &["-c:a", "pcm_s16le"], &[]),
    ("aac", &["-c:a", "aac"], &["-b:a", "256k"]),
    ("m4a", &["-c:a", "aac"], &["-b:a", "256k"]),
    ("ogg", &["-c:a", "libvorbis"], &["-q:a", "5"]),
    ("wma", &["-c:a", "wmav2"], &["-b:a", "192k"]),
    ("alac", &["-c:a", "alac"], &[]),
];

pub const VIDEO_PRESETS: &[(&str, &[&str])] = &[
    ("mp4", &["-c", "copy"]),
    ("mov", &["-c", "copy"]),
    ("mkv", &["-c", "copy"]),
    ("avi", &["-c:v", "libx264", "-c:a", "aac"]),
    ("wmv", &["-c:v", "wmv2", "-c:a", "wmav2"]),
    ("flv", &["-c:v", "flv", "-c:a", "aac"]),
    ("webm", &["-c:v", "libvpx-vp9", "-c:a", "libopus"]),
];

pub fn audio_formats() -> Vec<&'static str> {
    AUDIO_PRESETS.iter().map(|(name, _, _)| *name).collect()
}

pub fn video_formats() -> Vec<&'static str> {
    VIDEO_PRESETS.iter().map(|(name, _)| *name).collect()
}

pub fn is_audio_format(name: &str) -> bool {
    AUDIO_PRESETS.iter().any(|(n, _, _)| *n == name)
}

pub fn is_video_format(name: &str) -> bool {
    VIDEO_PRESETS.iter().any(|(n, _)| *n == name)
}

/// Build the FFmpeg argument list converting `input` to `output`.
///
/// `target_format` must be one of [`AUDIO_PRESETS`] or [`VIDEO_PRESETS`].
pub fn build_ffmpeg_args(input: &str, output: &str, target_format: &str) -> Option<Vec<String>> {
    let mut args: Vec<String> = vec!["-y".into(), "-i".into(), input.into()];
    if let Some((_, codec, quality)) = AUDIO_PRESETS.iter().find(|(n, _, _)| *n == target_format) {
        args.extend(codec.iter().map(|s| s.to_string()));
        args.extend(quality.iter().map(|s| s.to_string()));
    } else if let Some((_, codec)) = VIDEO_PRESETS.iter().find(|(n, _)| *n == target_format) {
        args.extend(codec.iter().map(|s| s.to_string()));
    } else {
        return None;
    }
    args.push(output.to_string());
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mp3_args() {
        let args = build_ffmpeg_args("in.m4a", "out.mp3", "mp3").unwrap();
        assert!(args.contains(&"-c:a".to_string()));
        assert!(args.contains(&"libmp3lame".to_string()));
        assert_eq!(args.last().unwrap(), "out.mp3");
    }

    #[test]
    fn rejects_unknown_format() {
        assert!(build_ffmpeg_args("a", "b", "ogg2").is_none());
    }

    #[test]
    fn format_lists_match_legacy() {
        assert!(audio_formats().contains(&"alac"));
        assert!(video_formats().contains(&"webm"));
    }
}
