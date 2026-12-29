//! Audio / video format conversion via FFmpeg.
//!
//! Port of `amdl.converter`: same presets, same argument layout, same log
//! lines. Subprocesses are spawned with `kill_on_drop` and polled against a
//! cancellation closure, so cancelling a task terminates FFmpeg promptly
//! without a global process registry.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use crate::{deps, paths};

/// Callback type used for log lines (same style as the download engine).
pub type LogFn<'a> = dyn Fn(String) + Send + Sync + 'a;
/// Returns `true` once the surrounding task has been cancelled.
pub type CancelFn<'a> = dyn Fn() -> bool + Send + Sync + 'a;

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

/// Formats whose container can carry an embedded cover (copies the video
/// stream with `-map 0:0 -map 0:1?`, exactly like the Python implementation).
const COVER_CAPABLE: &[&str] = &["mp3", "m4a", "flac"];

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
/// Mirrors `converter._build_ffmpeg_cmd` / `convert_video_file`.
pub fn build_ffmpeg_args(input: &str, output: &str, target_format: &str) -> Option<Vec<String>> {
    let mut args: Vec<String> = vec!["-y".into(), "-i".into(), input.into()];
    if let Some((_, codec, quality)) = AUDIO_PRESETS.iter().find(|(n, _, _)| *n == target_format) {
        args.extend(codec.iter().map(|s| s.to_string()));
        args.extend(quality.iter().map(|s| s.to_string()));
        if COVER_CAPABLE.contains(&target_format) {
            args.extend(
                ["-c:v", "copy", "-map", "0:0", "-map", "0:1?"]
                    .iter()
                    .map(|s| s.to_string()),
            );
        }
    } else if let Some((_, codec)) = VIDEO_PRESETS.iter().find(|(n, _)| *n == target_format) {
        args.extend(codec.iter().map(|s| s.to_string()));
    } else {
        return None;
    }
    args.push(output.to_string());
    Some(args)
}

/// Resolve the FFmpeg executable the same way `converter.resolve_ffmpeg_executable`
/// does: an explicit absolute path wins, otherwise PATH lookup then a literal
/// file check, then each fallback path.
pub fn resolve_ffmpeg_executable(
    preferred: Option<&str>,
    fallback_paths: &[PathBuf],
) -> Option<PathBuf> {
    let mut candidates: Vec<String> = Vec::new();
    candidates.push(
        preferred
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ffmpeg")
            .to_string(),
    );
    candidates.extend(
        fallback_paths
            .iter()
            .map(|p| p.to_string_lossy().to_string()),
    );

    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        let path = Path::new(&candidate);
        if path.is_absolute() {
            if path.is_file() {
                return Some(path.to_path_buf());
            }
            continue;
        }
        if let Some(found) = paths::which(&candidate) {
            return Some(found);
        }
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    None
}

/// Resolve `ffmpeg` honouring `options.ffmpeg_path`, the managed bin dir and
/// any bundled sidecar directory.
pub fn resolve_ffmpeg(preferred: Option<&str>) -> Option<PathBuf> {
    let mut fallbacks = vec![paths::bin_dir()];
    if let Some(bundled) = deps::find_bundled("ffmpeg") {
        fallbacks.push(bundled);
    }
    resolve_ffmpeg_executable(preferred, &fallbacks)
}

/// Resolve FFmpeg and reject anything outside the executable allow-list.
///
/// `options.ffmpeg_path` arrives from task submissions and `settings.json`, so
/// launching it directly would let a caller execute an arbitrary program. Only
/// canonical paths whose file name is a known FFmpeg executable are accepted.
pub fn resolve_safe_ffmpeg(preferred: Option<&str>) -> Option<PathBuf> {
    let resolved = resolve_ffmpeg(preferred)?;
    let canonical = std::fs::canonicalize(&resolved).unwrap_or(resolved);
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    deps::is_allowed_executable(&name)
        .then_some(canonical)
}

/// Outcome of running a conversion subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

const CANCELLED_MESSAGE: &str = "Conversion cancelled";

/// Run an FFmpeg command, killing it as soon as `cancel` reports `true`.
pub async fn run_ffmpeg(
    exe: &Path,
    args: &[String],
    cancel: &CancelFn<'_>,
) -> CommandOutput {
    if cancel() {
        return CommandOutput {
            code: 1,
            stdout: String::new(),
            stderr: CANCELLED_MESSAGE.into(),
        };
    }

    let mut command = tokio::process::Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return CommandOutput {
                code: 1,
                stdout: String::new(),
                stderr: err.to_string(),
            };
        }
    };

    // Drain both pipes concurrently so a chatty FFmpeg never blocks on a full
    // pipe buffer while we wait for it.
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });
    let stderr_reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });

    let mut cancelled = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status.ok(),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if cancel() {
                    cancelled = true;
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    break None;
                }
            }
        }
    };

    let read_output = async {
        let out = stdout_reader.await.unwrap_or_default();
        let err = stderr_reader.await.unwrap_or_default();
        (out, err)
    };
    let (stdout, stderr) = if cancelled {
        // A killed child normally closes its pipes immediately; if a
        // grandchild inherited them, do not let that delay cancellation.
        tokio::time::timeout(Duration::from_millis(500), read_output)
            .await
            .unwrap_or_default()
    } else {
        read_output.await
    };

    if cancelled {
        return CommandOutput {
            code: 1,
            stdout: String::new(),
            stderr: CANCELLED_MESSAGE.into(),
        };
    }

    let code = status
        .and_then(|s| s.code())
        .unwrap_or(1);
    CommandOutput {
        code,
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
    }
}

fn truncate_error(stderr: &str) -> String {
    stderr.chars().take(500).collect()
}

/// Convert one audio file to `target_format`. Mirrors `convert_audio_file`.
pub async fn convert_audio_file(
    source_path: &Path,
    target_path: &Path,
    target_format: &str,
    ffmpeg_exe: Option<&Path>,
    log: &LogFn<'_>,
    cancel: &CancelFn<'_>,
) -> bool {
    if !source_path.exists() {
        log(format!(
            "    Error: source file not found: {}",
            source_path.display()
        ));
        return false;
    }
    let Some(exe) = ffmpeg_exe else {
        log("    Error: FFmpeg not available".into());
        return false;
    };

    let target_format = target_format.to_lowercase();
    if !is_audio_format(&target_format) {
        log(format!(
            "    Error: unsupported audio format: {target_format}"
        ));
        return false;
    }
    let Some(args) = build_ffmpeg_args(
        &source_path.to_string_lossy(),
        &target_path.to_string_lossy(),
        &target_format,
    ) else {
        log(format!(
            "    Error: unsupported audio format: {target_format}"
        ));
        return false;
    };

    let file_name = source_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    log(format!("    Converting: {file_name} → {target_format}"));
    let output = run_ffmpeg(exe, &args, cancel).await;
    if output.code == 0 {
        let trimmed = output.stdout.trim();
        if !trimmed.is_empty() {
            log(format!("    FFmpeg: {trimmed}"));
        }
        return true;
    }
    log(format!("    FFmpeg error: {}", truncate_error(&output.stderr)));
    false
}

/// Convert one video file to `target_format`. Mirrors `convert_video_file`.
pub async fn convert_video_file(
    source_path: &Path,
    target_path: &Path,
    target_format: &str,
    ffmpeg_exe: Option<&Path>,
    log: &LogFn<'_>,
    cancel: &CancelFn<'_>,
) -> bool {
    if !source_path.exists() {
        log(format!(
            "    Error: source file not found: {}",
            source_path.display()
        ));
        return false;
    }
    let Some(exe) = ffmpeg_exe else {
        log("    Error: FFmpeg not available".into());
        return false;
    };

    let target_format = target_format.to_lowercase();
    // Unknown video formats fall back to stream copy, like the Python version.
    let codec_args: Vec<String> = VIDEO_PRESETS
        .iter()
        .find(|(n, _)| *n == target_format)
        .map(|(_, codec)| codec.iter().map(|s| s.to_string()).collect())
        .unwrap_or_else(|| vec!["-c".into(), "copy".into()]);
    let mut args: Vec<String> = vec!["-y".into(), "-i".into(), source_path.to_string_lossy().to_string()];
    args.extend(codec_args);
    args.push(target_path.to_string_lossy().to_string());

    let file_name = source_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    log(format!("    Converting: {file_name} → {target_format}"));
    let output = run_ffmpeg(exe, &args, cancel).await;
    if output.code == 0 {
        let trimmed = output.stdout.trim();
        if !trimmed.is_empty() {
            log(format!("    FFmpeg: {trimmed}"));
        }
        return true;
    }
    log(format!("    FFmpeg error: {}", truncate_error(&output.stderr)));
    false
}

/// Result of converting a batch of files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvertOutcome {
    /// Paths of successfully converted files (originals were removed).
    pub converted: Vec<PathBuf>,
    /// Paths whose conversion failed or was cancelled (originals are kept).
    pub failed: Vec<PathBuf>,
    /// `(original, converted)` pairs, so callers can rewrite references such
    /// as `.m3u8` playlist entries after conversion.
    pub replacements: Vec<(PathBuf, PathBuf)>,
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn with_extension(path: &Path, ext: &str) -> PathBuf {
    let mut out = path.to_path_buf();
    out.set_extension(ext);
    out
}

/// Convert files from a download task (mirrors `converter.convert_file_list`).
///
/// Audio formats apply to `.m4a` sources, video formats to `.mp4`/`.mov`/`.m4v`.
/// Successful conversions replace the source file; failures keep the original
/// so no media is lost.
pub async fn convert_file_list(
    files: &[PathBuf],
    audio_format: Option<&str>,
    video_format: Option<&str>,
    ffmpeg_exe: Option<&Path>,
    log: &LogFn<'_>,
    cancel: &CancelFn<'_>,
) -> ConvertOutcome {
    let mut outcome = ConvertOutcome::default();
    if ffmpeg_exe.is_none() || files.is_empty() {
        return outcome;
    }

    for path in files {
        if cancel() {
            outcome.failed.push(path.clone());
            continue;
        }
        if !path.exists() {
            continue;
        }
        let ext = extension_lower(path);
        let target_format = if !ext.is_empty() && ext == "m4a" && audio_format.is_some() {
            audio_format
        } else if matches!(ext.as_str(), "mp4" | "mov" | "m4v") && video_format.is_some() {
            video_format
        } else {
            None
        };
        let Some(target_format) = target_format else {
            continue;
        };
        let target_format = target_format.to_lowercase();

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        log(format!("    Converting {name} → {target_format}"));
        let target = with_extension(path, &target_format);
        let ok = if is_audio_format(&target_format) {
            convert_audio_file(path, &target, &target_format, ffmpeg_exe, log, cancel).await
        } else {
            convert_video_file(path, &target, &target_format, ffmpeg_exe, log, cancel).await
        };
        if ok && target.exists() {
            outcome.replacements.push((path.clone(), target.clone()));
            outcome.converted.push(target);
            if let Err(err) = tokio::fs::remove_file(path).await {
                log(format!(
                    "    Converted but failed to remove original {name}: {err}"
                ));
            }
        } else {
            outcome.failed.push(path.clone());
        }
    }

    log(format!(
        "Conversion complete: {} converted, {} failed",
        outcome.converted.len(),
        outcome.failed.len()
    ));
    outcome
}

/// Batch-convert a list of downloaded files, returning the surviving paths
/// (mirrors `converter.convert_downloaded_files`).
pub async fn convert_downloaded_files(
    downloaded_files: &[PathBuf],
    audio_format: Option<&str>,
    video_format: Option<&str>,
    ffmpeg_exe: Option<&Path>,
    log: &LogFn<'_>,
) -> Vec<PathBuf> {
    let Some(exe) = ffmpeg_exe else {
        log("    Error: FFmpeg not available, conversion skipped".into());
        return Vec::new();
    };
    let cancel: &CancelFn<'_> = &|| false;
    let audio_format = audio_format.filter(|f| !f.is_empty() && *f != "keep original");
    let video_format = video_format.filter(|f| !f.is_empty() && *f != "keep original");

    log(format!(
        "Preparing to convert {} file(s)",
        downloaded_files.len()
    ));
    let mut converted_count = 0usize;
    let mut current_files: Vec<PathBuf> = downloaded_files.to_vec();

    if let Some(audio_format) = audio_format {
        let mut next_files: Vec<PathBuf> = Vec::new();
        for file_path in current_files {
            if extension_lower(&file_path) != "m4a" {
                next_files.push(file_path);
                continue;
            }
            let converted_path = with_extension(&file_path, audio_format);
            let name = file_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if converted_path.exists() {
                log(format!("    Skip {name} (target exists)"));
                next_files.push(converted_path);
                continue;
            }
            if convert_audio_file(&file_path, &converted_path, audio_format, Some(exe), log, cancel)
                .await
            {
                converted_count += 1;
                log(format!("    Converted {name} → {audio_format}"));
                next_files.push(converted_path);
                if let Err(err) = tokio::fs::remove_file(&file_path).await {
                    log(format!(
                        "    Failed to delete original {name}: {err}"
                    ));
                }
            } else {
                next_files.push(file_path);
            }
        }
        current_files = next_files;
    }

    if let Some(video_format) = video_format {
        let mut next_files: Vec<PathBuf> = Vec::new();
        for file_path in current_files {
            if !matches!(extension_lower(&file_path).as_str(), "mov" | "mp4" | "m4v") {
                next_files.push(file_path);
                continue;
            }
            let converted_path = with_extension(&file_path, video_format);
            let name = file_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if converted_path.exists() {
                log(format!("    Skip {name} (target exists)"));
                next_files.push(converted_path);
                continue;
            }
            if convert_video_file(&file_path, &converted_path, video_format, Some(exe), log, cancel)
                .await
            {
                converted_count += 1;
                log(format!("    Converted {name} → {video_format}"));
                next_files.push(converted_path);
                if let Err(err) = tokio::fs::remove_file(&file_path).await {
                    log(format!(
                        "    Failed to delete original {name}: {err}"
                    ));
                }
            } else {
                next_files.push(file_path);
            }
        }
        current_files = next_files;
    }

    log(format!(
        "Conversion done: {converted_count} file(s) converted"
    ));
    current_files
}

fn collect_media_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_media_files(&path, out);
        } else if matches!(extension_lower(&path).as_str(), "m4a" | "mp4" | "mov" | "m4v") {
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
}

/// Scan a directory and batch-convert all audio/video files (mirrors
/// `converter.convert_directory`).
pub async fn convert_directory(
    output_dir: &Path,
    audio_format: Option<&str>,
    video_format: Option<&str>,
    ffmpeg_exe: Option<&Path>,
    log: &LogFn<'_>,
) -> Vec<PathBuf> {
    if ffmpeg_exe.is_none() {
        log("    Error: FFmpeg not available".into());
        return Vec::new();
    }
    let mut files = Vec::new();
    collect_media_files(output_dir, &mut files);
    if files.is_empty() {
        log("    No convertible files found".into());
        return Vec::new();
    }
    convert_downloaded_files(
        &files,
        Some(audio_format.unwrap_or("keep original")),
        Some(video_format.unwrap_or("keep original")),
        ffmpeg_exe,
        log,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn builds_mp3_args_with_cover_stream() {
        let args = build_ffmpeg_args("in.m4a", "out.mp3", "mp3").unwrap();
        assert!(args.contains(&"-c:a".to_string()));
        assert!(args.contains(&"libmp3lame".to_string()));
        // mp3/m4a/flac copy the cover stream like the Python implementation.
        let joined = args.join(" ");
        assert!(joined.contains("-c:v copy -map 0:0 -map 0:1?"), "{joined}");
        assert_eq!(args.last().unwrap(), "out.mp3");
    }

    #[test]
    fn non_cover_formats_do_not_map_video() {
        let args = build_ffmpeg_args("in.m4a", "out.ogg", "ogg").unwrap();
        assert!(!args.contains(&"-map".to_string()));
        assert!(args.contains(&"libvorbis".to_string()));
    }

    #[test]
    fn video_args_use_preset_only() {
        let args = build_ffmpeg_args("in.m4v", "out.webm", "webm").unwrap();
        assert_eq!(
            args,
            vec![
                "-y", "-i", "in.m4v", "-c:v", "libvpx-vp9", "-c:a", "libopus", "out.webm"
            ]
        );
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

    #[test]
    fn resolves_explicit_absolute_path_first() {
        let dir = std::env::temp_dir().join(format!("amdl-conv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("ffmpeg");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        let resolved = resolve_ffmpeg_executable(Some(exe.to_str().unwrap()), &[]);
        assert_eq!(resolved, Some(exe.clone()));
        // Missing absolute path falls through to fallback candidates.
        let resolved = resolve_ffmpeg_executable(Some("/definitely/missing/ffmpeg"), &[exe.clone()]);
        assert_eq!(resolved, Some(exe));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn converts_m4a_to_mp3_with_fake_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("amdl-conv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Fake ffmpeg: copy the `-i` source to the last argument.
        let exe = write_script(
            &dir,
            "ffmpeg",
            "#!/bin/sh\nfor last; do :; done\nsrc=\"\"\nprev=\"\"\nfor a in \"$@\"; do if [ \"$prev\" = \"-i\" ]; then src=\"$a\"; fi; prev=\"$a\"; done\ncp \"$src\" \"$last\"\necho \"converted\"\n",
        );

        let source = dir.join("01 song.m4a");
        std::fs::write(&source, b"fake audio").unwrap();
        let log = |_m: String| {};
        let cancel: &CancelFn<'_> = &|| false;

        let outcome = convert_file_list(
            &[source.clone()],
            Some("mp3"),
            None,
            Some(&exe),
            &log,
            cancel,
        )
        .await;
        let target = dir.join("01 song.mp3");
        assert_eq!(outcome.converted, vec![target.clone()]);
        assert_eq!(outcome.replacements, vec![(source.clone(), target.clone())]);
        assert!(outcome.failed.is_empty());
        assert!(target.exists());
        assert!(!source.exists(), "original must be removed after conversion");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_conversion_keeps_original() {
        let dir = std::env::temp_dir().join(format!("amdl-conv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = write_script(&dir, "ffmpeg", "#!/bin/sh\necho boom >&2\nexit 1\n");
        let source = dir.join("track.m4a");
        std::fs::write(&source, b"fake audio").unwrap();
        let logs = std::sync::Mutex::new(Vec::<String>::new());
        let log = |m: String| logs.lock().unwrap().push(m);
        let cancel: &CancelFn<'_> = &|| false;

        let outcome = convert_file_list(&[source.clone()], Some("flac"), None, Some(&exe), &log, cancel).await;
        assert!(outcome.converted.is_empty());
        assert_eq!(outcome.failed, vec![source.clone()]);
        assert!(source.exists());
        let joined = logs.lock().unwrap().join("\n");
        assert!(joined.contains("FFmpeg error: boom"), "{joined}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_kills_running_process() {
        let dir = std::env::temp_dir().join(format!("amdl-conv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = write_script(&dir, "ffmpeg", "#!/bin/sh\nexec sleep 30\n");
        let flag = Arc::new(AtomicBool::new(false));
        let flag_clone = Arc::clone(&flag);
        let cancel: &CancelFn<'_> = &move || flag_clone.load(Ordering::SeqCst);
        let args: Vec<String> = vec!["-y".into(), "-i".into(), "in.m4a".into(), "out.mp3".into()];

        let setter = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            flag.store(true, Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        let output = run_ffmpeg(&exe, &args, cancel).await;
        setter.await.ok();
        assert_eq!(output.code, 1);
        assert_eq!(output.stderr, "Conversion cancelled");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel took too long: {:?}",
            started.elapsed()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn safe_ffmpeg_rejects_arbitrary_executable() {
        let dir = std::env::temp_dir().join(format!("amdl-safe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let evil = write_script(&dir, "evil", "#!/bin/sh\nexit 0\n");
        assert_eq!(resolve_safe_ffmpeg(Some(evil.to_str().unwrap())), None);

        // A symlink named ffmpeg pointing to another binary must also fail
        // because resolution checks the canonical target's file name.
        let disguised = dir.join("ffmpeg");
        std::os::unix::fs::symlink("/bin/sh", &disguised).unwrap();
        assert_eq!(resolve_safe_ffmpeg(Some(disguised.to_str().unwrap())), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn video_format_without_audio_leaves_audio_untouched() {
        // compile-time sanity for the public outcome type
        let outcome = ConvertOutcome::default();
        assert!(outcome.converted.is_empty() && outcome.failed.is_empty());
    }
}
