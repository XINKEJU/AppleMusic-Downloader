//! Duration verification for existing files (mirrors
//! `amdl.core_downloader._validate_media_duration`): rejects clearly truncated
//! media instead of silently treating it as a completed download.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use crate::{deps, paths};

/// Allowed difference between Apple's advertised duration and the file's
/// actual duration (same 2.0 s tolerance as the Python implementation).
pub const DURATION_TOLERANCE_SECONDS: f64 = 2.0;

/// Result of checking an existing media file.
#[derive(Debug, Clone, PartialEq)]
pub enum DurationVerdict {
    /// File duration matches the catalog duration within tolerance.
    Verified(f64),
    /// File duration differs too much (the file was deleted by the caller).
    Mismatch { actual: f64, expected: f64 },
    /// Duration could not be determined (ffprobe missing or file unreadable).
    Unverifiable(String),
}

/// Extract `attributes.durationInMillis` as seconds.
pub fn expected_duration_seconds(media_metadata: &Value) -> Option<f64> {
    let millis = media_metadata
        .pointer("/attributes/durationInMillis")?
        .as_f64()?;
    let seconds = millis / 1000.0;
    (seconds > 0.0).then_some(seconds)
}

/// Prefer `ffprobe` next to a configured `ffmpeg` path, then `PATH`, then the
/// managed `bin/` / bundle directories, mirroring `_resolve_ffprobe`.
pub fn resolve_ffprobe(ffmpeg_path: &str) -> String {
    let trimmed = ffmpeg_path.trim();
    if !trimmed.is_empty() {
        let path = Path::new(trimmed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if file_name == "ffmpeg" || file_name == "ffmpeg.exe" {
            let sibling_name = if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            };
            if let Some(parent) = path.parent() {
                let sibling = if parent.as_os_str().is_empty() {
                    PathBuf::from(sibling_name)
                } else {
                    parent.join(sibling_name)
                };
                if sibling.is_file() {
                    return sibling.to_string_lossy().to_string();
                }
            }
        }
    }
    if let Some(found) = paths::which("ffprobe") {
        return found.to_string_lossy().to_string();
    }
    if let Some(bundled) = deps::find_bundled("ffprobe") {
        return bundled.to_string_lossy().to_string();
    }
    "ffprobe".into()
}

/// Pick the first numeric duration from `streams[].duration` or
/// `format.duration` in ffprobe's JSON output.
pub fn parse_probe_duration(probe: &Value) -> Option<f64> {
    let mut values: Vec<Option<f64>> = Vec::new();
    if let Some(streams) = probe.get("streams").and_then(|s| s.as_array()) {
        for stream in streams {
            values.push(stream_duration(stream.get("duration")));
        }
    }
    values.push(stream_duration(probe.pointer("/format/duration")));
    values.into_iter().flatten().find(|v| *v > 0.0)
}

fn stream_duration(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s != "N/A" => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Run `ffprobe` and return the duration in seconds, or `None` when the
/// binary is unavailable or the file cannot be probed.
pub async fn probe_media_duration(path: &Path, ffprobe_path: &str) -> Option<f64> {
    let probe_exe = Path::new(ffprobe_path);
    if !deps::is_allowed_ffprobe(probe_exe) {
        return None;
    }
    let mut command = tokio::process::Command::new(probe_exe);
    command
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=duration:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    let output = tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let probe: Value = serde_json::from_slice(&output.stdout).ok()?;
    parse_probe_duration(&probe)
}

/// Validate `path` against `expected_seconds`. Returns `Verified` when the
/// expected duration is unknown (nothing to check).
pub async fn validate_media_duration(
    path: &Path,
    expected_seconds: Option<f64>,
    ffprobe_path: &str,
) -> DurationVerdict {
    let Some(expected) = expected_seconds else {
        return DurationVerdict::Verified(0.0);
    };
    let Some(actual) = probe_media_duration(path, ffprobe_path).await else {
        return DurationVerdict::Unverifiable(format!(
            "could not verify duration for \"{}\": ffprobe ({ffprobe_path}) is unavailable or the file is unreadable",
            path.display()
        ));
    };
    if (actual - expected).abs() > DURATION_TOLERANCE_SECONDS {
        return DurationVerdict::Mismatch { actual, expected };
    }
    DurationVerdict::Verified(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_expected_duration_from_millis() {
        let meta = json!({"attributes": {"durationInMillis": 269000}});
        assert_eq!(expected_duration_seconds(&meta), Some(269.0));
        assert_eq!(
            expected_duration_seconds(&json!({"attributes": {"durationInMillis": 0}})),
            None
        );
        assert_eq!(expected_duration_seconds(&json!({})), None);
    }

    #[test]
    fn parses_probe_json_stream_then_format() {
        let probe = json!({
            "streams": [{"duration": "245.123"}],
            "format": {"duration": "245.200"}
        });
        assert_eq!(parse_probe_duration(&probe), Some(245.123));

        let probe = json!({
            "streams": [{"duration": "N/A"}],
            "format": {"duration": "245.200"}
        });
        assert_eq!(parse_probe_duration(&probe), Some(245.2));

        let probe = json!({"streams": [{"duration": "0"}], "format": {"duration": "0"}});
        assert_eq!(parse_probe_duration(&probe), None);
    }

    #[test]
    fn resolves_ffprobe_next_to_ffmpeg_or_path() {
        assert_eq!(resolve_ffprobe(""), resolve_ffprobe("ffmpeg"));
        assert_eq!(resolve_ffprobe("/definitely/missing/ffmpeg"), resolve_ffprobe(""));

        let dir = std::env::temp_dir().join(format!("amdl-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sibling = dir.join(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        std::fs::write(&sibling, b"fake").unwrap();
        let ffmpeg = dir.join(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        assert_eq!(resolve_ffprobe(&ffmpeg.to_string_lossy()), sibling.to_string_lossy());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn probe_rejects_non_ffprobe_executable() {
        assert!(probe_media_duration(Path::new("/definitely/missing.m4a"), "/bin/sh")
            .await
            .is_none());
        assert!(deps::is_allowed_ffprobe(Path::new("/opt/homebrew/bin/ffprobe")));
        assert!(!deps::is_allowed_ffprobe(Path::new("/opt/homebrew/bin/ffmpeg")));
    }

    #[tokio::test]
    async fn unknown_expected_duration_is_accepted_without_probing() {
        let verdict =
            validate_media_duration(Path::new("/definitely/missing.m4a"), None, "ffprobe").await;
        assert_eq!(verdict, DurationVerdict::Verified(0.0));
    }

    #[tokio::test]
    async fn missing_file_is_unverifiable_when_duration_expected() {
        let verdict = validate_media_duration(
            Path::new("/definitely/missing.m4a"),
            Some(200.0),
            "/nonexistent/ffprobe",
        )
        .await;
        assert!(matches!(verdict, DurationVerdict::Unverifiable(_)));
    }
}
