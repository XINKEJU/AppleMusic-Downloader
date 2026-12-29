# Changelog

## [2.5.2] — 2026-12-29

### Security
- Added `AMDL_API_TOKEN` access control; non-loopback `/api/*` and WebSocket access is denied unless a token is configured and presented
- Restricted custom executable paths in `/api/dependencies` to a known binary-name whitelist, preventing arbitrary program execution
- Hardened dependency archive extraction (streaming to disk, path-traversal guards, optional SHA-256 manifest)

### Fixed
- pip-installed packages now store settings/bin/temp in an OS-specific user data directory instead of the Python installation directory (`AMDL_DATA_DIR` override supported)
- Custom `ffmpeg_path` is now honoured; `ffprobe` is included in dependency checks
- Relative `cookies_path` resolution now matches validation in packaged apps
- Conversion failures are counted as task errors and successful conversions replace the source file
- Task cancellation now terminates active download/conversion child processes
- Frontend requests consistently use `apiUrl()`; settings saves are debounced; queue list no longer ships full logs on every poll

### Changed
- Unified CLI and API/GUI download enhancements (pagination, cover fallback, TTML/syllable lyrics, duration verification, retries, thread-based `download_stream`)
- Single `DownloadOptions` model replaces duplicated request/parameter definitions
- Concurrent downloads (`max_concurrent_downloads`, default 2) and per-item WebSocket progress
- Bounded task logs (2000 lines) and finished-task history (50 entries)
- Synchronised `docs/api.md`, `requirements.txt` and `pyproject.toml`

### Packaging
- Replaced the auto-generated PyInstaller CLI invocation with a hand-maintained `AppleMusicDownloader.spec` that only bundles what the desktop app imports: the ~970 unused yt-dlp extractors, CLI-only dependencies (`gamdl.cli`, prompt_toolkit/wcwidth), non-JPEG/PNG Pillow plugins and unused stdlib modules are excluded
- yt-dlp now runs with `auto_init=False` (extractor discovery skipped; only `HlsFD`/`HttpFD` are used)
- Desktop bundle size reduced: macOS `.app` 77.2 MB → 54.4 MB, DMG 50.5 MB → 29.3 MB, Linux/Windows onefile builds likewise
- Added `--selfcheck` / `AMDL_SELFCHECK=1` to verify a packaged bundle's runtime dependencies without opening the UI

## [2.5.0] — 2026-09-25

### Added
- Support for syllable-level word-by-word synced lyrics and localized translations via Apple Music Sing endpoint (`syllable-lyrics`)
- Desktop UI options for synced lyrics format selection (LRC, SRT, TTML)
- Desktop UI toggle for "Synced lyrics only" download mode
- Desktop UI custom path and filename templates for albums and tracks
- Integrated lightweight in-app Toast notification system replacing native modal alerts
- Automatic deduplication for batch URL inputs

### Fixed
- Fixed CLI routing regression where passing options (e.g. `-c cookies.txt`) caused Click to crash with `NoSuchOption: -c`
- Resolved security vulnerabilities in frontend dependencies

### Changed
- Refactored CLI `--help` with clear parameter summaries and added `--gamdl-help` flag
- Streamlined audio codec options to verified playable formats (AAC, AAC-HE, Dolby Atmos), removing unsupported ALAC

## [2.0.0] — 2026-07-08

### Added
- Web-based GUI (Next.js + FastAPI)
- Download queue with real-time WebSocket progress
- Settings persistence via API
- Dependency check UI (FFmpeg, N_m3u8DL-RE, MP4Box)
- Dark/Light theme toggle
- Chinese/English i18n

### Changed
- Migrated from Flet GUI to pywebview desktop mode
- Restructured backend with FastAPI
- Separated frontend and backend for flexible deployment

### Fixed
- Cross-origin request handling in development
- Various type annotation issues
- Format conversion parameter passing

## [1.0.0] — 2026-06-xx

### Added
- Initial release with CLI and Flet GUI
- Apple Music download via gamdl
- Audio format conversion (FFmpeg)
- Basic task management
