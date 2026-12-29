"""Audio / video format conversion via FFmpeg."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import threading
from pathlib import Path
from typing import Callable

LogFunc = Callable[[str], None]

# ── Audio codec presets ────────────────────────────────────────
# Each entry: (codec_args, quality_args)
_AUDIO_PRESETS: dict[str, tuple[list[str], list[str]]] = {
    "mp3":  (["-c:a", "libmp3lame"], ["-b:a", "320k", "-id3v2_version", "3", "-write_id3v1", "1"]),
    "flac": (["-c:a", "flac"],       ["-compression_level", "8"]),
    "wav":  (["-c:a", "pcm_s16le"],  []),
    "aac":  (["-c:a", "aac"],        ["-b:a", "256k"]),
    "m4a":  (["-c:a", "aac"],        ["-b:a", "256k"]),
    "ogg":  (["-c:a", "libvorbis"],  ["-q:a", "5"]),
    "wma":  (["-c:a", "wmav2"],      ["-b:a", "192k"]),
    "alac": (["-c:a", "alac"],       []),
}

# ── Video codec presets ────────────────────────────────────────
_VIDEO_PRESETS: dict[str, list[str]] = {
    "mp4":  ["-c", "copy"],
    "mov":  ["-c", "copy"],
    "mkv":  ["-c", "copy"],
    "avi":  ["-c:v", "libx264", "-c:a", "aac"],
    "wmv":  ["-c:v", "wmv2", "-c:a", "wmav2"],
    "flv":  ["-c:v", "flv", "-c:a", "aac"],
    "webm": ["-c:v", "libvpx-vp9", "-c:a", "libopus"],
}


def _get_startupinfo() -> subprocess.STARTUPINFO | None:
    """Windows: hide console window for subprocess calls."""
    if sys.platform == "win32":
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = subprocess.SW_HIDE
        return si
    return None


def resolve_ffmpeg_executable(
    preferred: str | None = None,
    fallback_paths: list[str] | None = None,
) -> str | None:
    """Resolve the ffmpeg executable path."""
    candidates: list[str] = []
    if preferred:
        candidates.append(preferred)
    else:
        candidates.append("ffmpeg")
    if fallback_paths:
        candidates.extend(fallback_paths)

    for candidate in candidates:
        if not candidate:
            continue
        if os.path.isabs(candidate):
            if os.path.exists(candidate):
                return candidate
            continue
        resolved = shutil.which(candidate)
        if resolved:
            return resolved
        if os.path.exists(candidate):
            return candidate
    return None


def _run_subprocess(
    cmd: list[str],
    cancel_event: threading.Event | None = None,
    spawn_func: Callable | None = None,
) -> tuple[int, str, str]:
    if cancel_event is not None and cancel_event.is_set():
        return 1, "", "Conversion cancelled"
    try:
        runner = spawn_func or subprocess.run
        result = runner(
            cmd,
            capture_output=True,
            text=True,
            startupinfo=_get_startupinfo(),
        )
        if cancel_event is not None and cancel_event.is_set():
            return 1, "", "Conversion cancelled"
        return result.returncode, result.stdout, result.stderr
    except Exception as error:
        return 1, "", str(error)


def _build_ffmpeg_cmd(
    source_path: str,
    target_path: str,
    codec_args: list[str],
    quality_args: list[str],
    *,
    copy_video: bool = True,
) -> list[str]:
    """Build a standard ffmpeg command with common flags."""
    cmd = ["-y", "-i", source_path]
    cmd.extend(codec_args)
    cmd.extend(quality_args)
    if copy_video:
        cmd.extend(["-c:v", "copy", "-map", "0:0", "-map", "0:1?"])
    cmd.append(target_path)
    return cmd


def convert_audio_file(
    source_path: str,
    target_path: str,
    target_format: str,
    ffmpeg_exe: str | None,
    log: LogFunc,
    cancel_event: threading.Event | None = None,
    spawn_func: Callable | None = None,
) -> bool:
    """Convert an audio file to the target format."""
    if not os.path.exists(source_path):
        log(f"    Error: source file not found: {source_path}")
        return False
    if not ffmpeg_exe:
        log("    Error: FFmpeg not available")
        return False

    target_format = target_format.lower()
    preset = _AUDIO_PRESETS.get(target_format)
    if preset is None:
        log(f"    Error: unsupported audio format: {target_format}")
        return False

    codec_args, quality_args = preset
    can_embed_cover = target_format in ("mp3", "m4a", "flac")
    cmd = [ffmpeg_exe] + _build_ffmpeg_cmd(
        source_path, target_path, codec_args, quality_args, copy_video=can_embed_cover
    )

    log(f"    Converting: {os.path.basename(source_path)} → {target_format}")
    code, stdout, stderr = _run_subprocess(cmd, cancel_event, spawn_func)
    if code == 0:
        if stdout and stdout.strip():
            log(f"    FFmpeg: {stdout.strip()}")
        return True
    log(f"    FFmpeg error: {stderr[:500]}")
    return False


def convert_video_file(
    source_path: str,
    target_path: str,
    target_format: str,
    ffmpeg_exe: str | None,
    log: LogFunc,
    cancel_event: threading.Event | None = None,
    spawn_func: Callable | None = None,
) -> bool:
    """Convert a video file to the target format."""
    if not os.path.exists(source_path):
        log(f"    Error: source file not found: {source_path}")
        return False
    if not ffmpeg_exe:
        log("    Error: FFmpeg not available")
        return False

    target_format = target_format.lower()
    codec_args = _VIDEO_PRESETS.get(target_format, ["-c", "copy"])
    cmd = [ffmpeg_exe, "-y", "-i", source_path] + codec_args + [target_path]

    log(f"    Converting: {os.path.basename(source_path)} → {target_format}")
    code, stdout, stderr = _run_subprocess(cmd, cancel_event, spawn_func)
    if code == 0:
        if stdout and stdout.strip():
            log(f"    FFmpeg: {stdout.strip()}")
        return True
    log(f"    FFmpeg error: {stderr[:500]}")
    return False


def convert_downloaded_files(
    downloaded_files: list[str],
    audio_format: str,
    video_format: str,
    ffmpeg_exe: str | None,
    log: LogFunc,
) -> list[str]:
    """Batch-convert downloaded files by audio/video format."""
    if not ffmpeg_exe:
        log("    Error: FFmpeg not available, conversion skipped")
        return []

    try:
        log(f"Preparing to convert {len(downloaded_files)} file(s)")
        converted_count = 0
        current_files = list(downloaded_files)

        if audio_format and audio_format != "keep original":
            next_files: list[str] = []
            for file_path in current_files:
                if not file_path.endswith((".m4a",)):
                    next_files.append(file_path)
                    continue
                converted_path = os.path.splitext(file_path)[0] + f".{audio_format}"
                if os.path.exists(converted_path):
                    log(f"    Skip {os.path.basename(file_path)} (target exists)")
                    next_files.append(converted_path)
                    continue
                if convert_audio_file(file_path, converted_path, audio_format, ffmpeg_exe, log):
                    converted_count += 1
                    log(f"    Converted {os.path.basename(file_path)} → {audio_format}")
                    next_files.append(converted_path)
                    try:
                        os.remove(file_path)
                    except Exception as error:
                        log(f"    Failed to delete original {os.path.basename(file_path)}: {error}")
                else:
                    next_files.append(file_path)
            current_files = next_files

        if video_format and video_format != "keep original":
            next_files = []
            for file_path in current_files:
                if not file_path.endswith((".mov", ".mp4", ".m4v")):
                    next_files.append(file_path)
                    continue
                converted_path = os.path.splitext(file_path)[0] + f".{video_format}"
                if os.path.exists(converted_path):
                    log(f"    Skip {os.path.basename(file_path)} (target exists)")
                    next_files.append(converted_path)
                    continue
                if convert_video_file(file_path, converted_path, video_format, ffmpeg_exe, log):
                    converted_count += 1
                    log(f"    Converted {os.path.basename(file_path)} → {video_format}")
                    next_files.append(converted_path)
                    try:
                        os.remove(file_path)
                    except Exception as error:
                        log(f"    Failed to delete original {os.path.basename(file_path)}: {error}")
                else:
                    next_files.append(file_path)
            current_files = next_files

        log(f"Conversion done: {converted_count} file(s) converted")
        return current_files
    except Exception as error:
        log(f"Conversion error: {error}")
        return downloaded_files


def convert_directory(
    output_dir: str,
    audio_format: str | None,
    video_format: str | None,
    ffmpeg_exe: str | None,
    log: LogFunc,
) -> list[str]:
    """Scan a directory and batch-convert all audio/video files."""
    if not ffmpeg_exe:
        log("    Error: FFmpeg not available")
        return []

    exts = (".m4a", ".mp4", ".mov", ".m4v")
    files = [str(p) for ext in exts for p in Path(output_dir).rglob(f"*{ext}")]
    files = list(dict.fromkeys(files))  # deduplicate preserving order

    if not files:
        log("    No convertible files found")
        return []

    return convert_downloaded_files(
        files,
        audio_format or "keep original",
        video_format or "keep original",
        ffmpeg_exe,
        log,
    )


def convert_file_list(
    files: list[Path],
    audio_format: str | None,
    video_format: str | None,
    ffmpeg_exe: str,
    log: LogFunc,
    *,
    cancel_event: threading.Event | None = None,
    spawn_func: Callable | None = None,
) -> tuple[list[str], list[str]]:
    """Convert files from current download task.

    Returns ``(converted, failed)``. Successful conversions replace the source
    file; failures keep the original file so no audio is lost.
    """
    if not ffmpeg_exe or not files:
        return [], []

    converted: list[str] = []
    failed: list[str] = []
    audio_exts = (".m4a",)
    video_exts = (".mp4", ".mov", ".m4v")

    for path in files:
        if cancel_event is not None and cancel_event.is_set():
            failed.append(str(path))
            continue
        if not path.exists():
            continue
        ext = path.suffix.lower()
        target_format = None
        if audio_format and ext in audio_exts:
            target_format = audio_format
        elif video_format and ext in video_exts:
            target_format = video_format
        if not target_format:
            continue

        log(f"    Converting {path.name} → {target_format}")
        target = str(path.with_suffix(f".{target_format}"))
        converter = convert_audio_file if target_format in _AUDIO_PRESETS else convert_video_file
        ok = converter(str(path), target, target_format, ffmpeg_exe, log, cancel_event, spawn_func)
        if ok and os.path.exists(target):
            converted.append(target)
            try:
                os.remove(path)
            except Exception as error:
                log(f"    Converted but failed to remove original {path.name}: {error}")
        else:
            failed.append(str(path))

    log(f"Conversion complete: {len(converted)} converted, {len(failed)} failed")
    return converted, failed