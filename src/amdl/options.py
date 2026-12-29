"""Single source of truth for download options across API, CLI and core.

Adding a new option here automatically exposes it on the API schema and
forwards it to ``core_downloader.run_download``.
"""

from __future__ import annotations

from pathlib import Path

from pydantic import BaseModel, Field, field_validator, ValidationInfo

from amdl.converter import _AUDIO_PRESETS, _VIDEO_PRESETS
from amdl.dependency_manager import DATA_DIR
from amdl.enums import (
    CoverFormat,
    DownloadMode,
    MusicVideoCodec,
    SongCodec,
    SyncedLyricsFormat,
    UploadedVideoQuality,
)

_TEMPLATE_DEFAULTS = {
    "template_folder_album": "{album_artist}/{album}",
    "template_folder_compilation": "Compilations/{album}",
    "template_file_single_disc": "{track:02d} {title}",
    "template_file_multi_disc": "{disc}-{track:02d} {title}",
    "template_folder_no_album": "{artist}/Unknown Album",
    "template_file_no_album": "{title}",
    "template_file_playlist": "Playlists/{playlist_artist}/{playlist_title}",
    "template_date": "%Y-%m-%dT%H:%M:%SZ",
}


class DownloadOptions(BaseModel):
    urls: list[str] = Field(..., min_length=1)
    cookies_path: str = Field(...)
    output_path: str = Field(default="./Apple Music")
    temp_path: str = Field(default="./temp")
    wvd_path: str | None = Field(default=None)
    nm3u8dlre_path: str = Field(default="N_m3u8DL-RE")
    ffmpeg_path: str = Field(default="ffmpeg")
    mp4box_path: str = Field(default="MP4Box")
    max_concurrent_downloads: int = Field(default=2, ge=1, le=16)
    download_mode: DownloadMode = Field(default=DownloadMode.YTDLP)
    codec_song: SongCodec = Field(default=SongCodec.AAC_WEB)
    codec_music_video: MusicVideoCodec = Field(default=MusicVideoCodec.H264)
    quality_post: UploadedVideoQuality = Field(default=UploadedVideoQuality.BEST, alias="quality_uploaded_video")
    synced_lyrics_format: SyncedLyricsFormat = Field(default=SyncedLyricsFormat.LRC)
    cover_format: CoverFormat = Field(default=CoverFormat.JPG)
    cover_size: int = Field(default=1200, ge=50, le=5000)
    truncate: int | None = Field(default=None, ge=0)
    audio_format: str | None = Field(default=None)
    video_format: str | None = Field(default=None)
    template_folder_album: str = Field(default=_TEMPLATE_DEFAULTS["template_folder_album"])
    template_folder_compilation: str = Field(default=_TEMPLATE_DEFAULTS["template_folder_compilation"])
    template_file_single_disc: str = Field(default=_TEMPLATE_DEFAULTS["template_file_single_disc"])
    template_file_multi_disc: str = Field(default=_TEMPLATE_DEFAULTS["template_file_multi_disc"])
    template_folder_no_album: str = Field(default=_TEMPLATE_DEFAULTS["template_folder_no_album"])
    template_file_no_album: str = Field(default=_TEMPLATE_DEFAULTS["template_file_no_album"])
    template_file_playlist: str = Field(default=_TEMPLATE_DEFAULTS["template_file_playlist"])
    template_date: str = Field(default=_TEMPLATE_DEFAULTS["template_date"])
    exclude_tags: str | None = Field(default=None)
    overwrite: bool = Field(default=False)
    save_cover: bool = Field(default=False)
    save_playlist: bool = Field(default=False)
    synced_lyrics_only: bool = Field(default=False)
    no_synced_lyrics: bool = Field(default=False)
    # Deprecated: gamdl 3.x has no equivalent switch; kept for API compatibility.
    disable_music_video_skip: bool = Field(default=False)
    read_urls_as_txt: bool = Field(default=False)
    language: str = Field(default="en-US")
    log_level: str = Field(default="INFO")

    model_config = {"populate_by_name": True}

    @classmethod
    def _coerce_enum(cls, enum_cls, v):
        if isinstance(v, str):
            v_clean = v.strip().lower().replace("_", "-")
            for c in enum_cls:
                if c.value.lower() == v_clean or c.name.lower() == v.strip().lower():
                    return c
        return v

    @field_validator("codec_song", mode="before")
    @classmethod
    def _coerce_song_codec(cls, v):
        return cls._coerce_enum(SongCodec, v)

    @field_validator("codec_music_video", mode="before")
    @classmethod
    def _coerce_mv_codec(cls, v):
        return cls._coerce_enum(MusicVideoCodec, v)

    @field_validator("download_mode", mode="before")
    @classmethod
    def _coerce_download_mode(cls, v):
        return cls._coerce_enum(DownloadMode, v)

    @field_validator("quality_post", mode="before")
    @classmethod
    def _coerce_quality_post(cls, v):
        return cls._coerce_enum(UploadedVideoQuality, v)

    @field_validator("synced_lyrics_format", mode="before")
    @classmethod
    def _coerce_synced_lyrics(cls, v):
        return cls._coerce_enum(SyncedLyricsFormat, v)

    @field_validator("cover_format", mode="before")
    @classmethod
    def _coerce_cover_format(cls, v):
        return cls._coerce_enum(CoverFormat, v)

    @field_validator("cookies_path")
    @classmethod
    def _validate_cookies(cls, v: str) -> str:
        if not v or not v.strip():
            raise ValueError("cookies_path must not be empty")
        v = v.strip()
        p = Path(v)
        if p.exists() and p.is_file():
            return str(p.resolve())
        candidate = DATA_DIR / v
        if candidate.exists() and candidate.is_file():
            return str(candidate.resolve())
        raise ValueError(f"Cookies file not found: {v}")

    @field_validator("wvd_path", "exclude_tags")
    @classmethod
    def _empty_str_to_none(cls, v: str | None) -> str | None:
        if v is None or not v.strip():
            return None
        return v.strip()

    @field_validator("truncate")
    @classmethod
    def _validate_truncate(cls, v: int | None) -> int | None:
        if v is not None and v <= 0:
            return None
        return v

    @field_validator("log_level")
    @classmethod
    def _validate_log_level(cls, v: str) -> str:
        allowed = {"DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"}
        if v.upper() not in allowed:
            raise ValueError(f"Invalid log level: {v}, options: {', '.join(sorted(allowed))}")
        return v.upper()

    @field_validator("audio_format")
    @classmethod
    def _validate_audio_fmt(cls, v: str | None) -> str | None:
        if v is None:
            return None
        v = v.strip().lower()
        if not v:
            return None
        if v not in _AUDIO_PRESETS:
            raise ValueError(f"Unsupported audio format: {v}")
        return v

    @field_validator("video_format")
    @classmethod
    def _validate_video_fmt(cls, v: str | None) -> str | None:
        if v is None:
            return None
        v = v.strip().lower()
        if not v:
            return None
        if v not in _VIDEO_PRESETS:
            raise ValueError(f"Unsupported video format: {v}")
        return v

    @field_validator(
        "template_folder_album",
        "template_folder_compilation",
        "template_file_single_disc",
        "template_file_multi_disc",
        "template_folder_no_album",
        "template_file_no_album",
        "template_file_playlist",
        "template_date",
    )
    @classmethod
    def _validate_templates(cls, v: str, info: ValidationInfo) -> str:
        if not v or not v.strip():
            return _TEMPLATE_DEFAULTS.get(info.field_name, v)
        return v
