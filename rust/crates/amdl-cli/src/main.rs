//! AMDL command line entry point (Rust port).
//!
//! Mirrors the legacy Python CLI surface:
//! - `amdl serve` / `amdl --server` start the local API + web UI server
//! - `amdl desktop` / `amdl --desktop` launch the Tauri desktop shell
//! - `amdl download <urls...>` (or bare `amdl <urls...>`) download directly
//!   with the full option set (gamdl-compatible flag names)
//! - `amdl deps`, `amdl version`, `amdl paths`
//! - `amdl --gamdl-help` prints the complete download option reference

use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use clap::{Args, CommandFactory, Parser, Subcommand};

use amdl_core::deps;
use amdl_core::enums::{
    ArtistMediaType, DownloadMode, MusicVideoCodec, SongCodec, SyncedLyricsFormat,
    UploadedVideoQuality, WireEnum,
};
use amdl_core::options::DownloadOptions;
use amdl_core::paths;
use amdl_core::task::{DownloadExecutor, TaskReporter};
use amdl_core::VERSION;
use amdl_server::{serve_listener, AppState};

/// Maximum number of ports tried when the preferred one is busy (matches the
/// Python `_find_free_port(start, max_attempts=50)` behaviour).
const PORT_SCAN_ATTEMPTS: u16 = 50;

#[derive(Parser)]
#[command(name = "amdl", version = VERSION, about = "Apple Music Downloader")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the local API + web UI server.
    Serve {
        /// Listen address.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Listen port (default: $PORT or 8000; auto-increments when busy unless explicit).
        #[arg(long)]
        port: Option<u16>,
        /// Log level: debug, info, warning, error, critical.
        #[arg(long)]
        log_level: Option<String>,
    },
    /// Download songs directly from the command line.
    Download(DownloadArgs),
    /// Launch the desktop shell (`amdl-app`).
    Desktop {
        /// Accepted for CLI compatibility; the desktop shell picks its own loopback port.
        #[arg(long)]
        host: Option<String>,
        /// Accepted for CLI compatibility; the desktop shell picks its own loopback port.
        #[arg(long)]
        port: Option<u16>,
    },
    /// Check or install external binaries (ffmpeg, MP4Box, N_m3u8DL-RE).
    Deps {
        /// Auto-download missing binaries where supported by the platform.
        #[arg(long)]
        install: bool,
    },
    /// Print version information.
    Version,
    /// Show resolved data directories.
    Paths,
}

#[derive(Args, Debug, Clone)]
struct DownloadArgs {
    /// Apple Music URLs (song/album/playlist/music-video) or numeric song ids.
    #[arg(required = true)]
    urls: Vec<String>,
    /// Output directory (defaults to the configured output_path).
    #[arg(long, visible_alias = "output-path")]
    output: Option<String>,
    /// Song codec (aac-web, alac, aac, atmos, ask, ...).
    #[arg(long, visible_alias = "song-codec")]
    codec: Option<String>,
    /// Comma-separated song codec preference chain, e.g. `alac,aac-web,aac`.
    #[arg(long)]
    song_codec_priority: Option<String>,
    /// Music video codec (h264, h265, ask).
    #[arg(long)]
    music_video_codec: Option<String>,
    /// Comma-separated music-video codec preference chain.
    #[arg(long)]
    music_video_codec_priority: Option<String>,
    /// Maximum music-video resolution in pixels (e.g. 1080, 2160).
    #[arg(long)]
    music_video_resolution: Option<u32>,
    /// Artist page media type to auto-select (main-albums, compilation-albums,
    /// live-albums, singles-eps, all-albums, top-songs, music-videos).
    #[arg(long)]
    artist_auto_select: Option<String>,
    /// Path to cookies.txt exported from music.apple.com.
    #[arg(long, visible_alias = "cookies-path")]
    cookies: Option<String>,
    /// Path to a Widevine .wvd device file.
    #[arg(long, visible_alias = "wvd-path")]
    wvd: Option<String>,
    /// Language/storefront hint (e.g. en-US, zh-CN); defaults to settings.json.
    #[arg(long)]
    language: Option<String>,
    /// Convert downloaded audio to this format (mp3, flac, wav, ...).
    #[arg(long)]
    audio_format: Option<String>,
    /// Convert downloaded videos to this format (mp4, mov, mkv, ...).
    #[arg(long)]
    video_format: Option<String>,
    /// Path to the FFmpeg executable (defaults to settings/PATH).
    #[arg(long, visible_alias = "ffmpeg-path")]
    ffmpeg: Option<String>,
    /// Temporary working directory.
    #[arg(long)]
    temp_path: Option<String>,
    /// Synced lyrics output format: lrc, srt, ttml.
    #[arg(long)]
    synced_lyrics_format: Option<String>,
    /// Only write synced lyrics, skip audio.
    #[arg(long, conflicts_with = "no_synced_lyrics")]
    synced_lyrics_only: bool,
    /// Do not fetch or write synced lyrics.
    #[arg(long)]
    no_synced_lyrics: bool,
    /// Save cover artwork alongside the audio file.
    #[arg(long)]
    save_cover: bool,
    /// Save playlist track lists (.m3u) for playlist downloads.
    #[arg(long)]
    save_playlist: bool,
    /// Cover image format: jpg, png, raw.
    #[arg(long)]
    cover_format: Option<String>,
    /// Cover image size in pixels (50-5000).
    #[arg(long)]
    cover_size: Option<u32>,
    /// Overwrite existing files instead of skipping them.
    #[arg(long)]
    overwrite: bool,
    /// Treat every positional argument as a text file of URLs (one per line).
    #[arg(long)]
    read_urls_as_txt: bool,
    /// Truncate stream to N seconds (debugging aid).
    #[arg(long)]
    truncate: Option<i64>,
    /// Comma-separated tags to drop when writing metadata.
    #[arg(long)]
    exclude_tags: Option<String>,
    /// Album folder template.
    #[arg(long)]
    album_folder_template: Option<String>,
    /// Compilation folder template.
    #[arg(long)]
    compilation_folder_template: Option<String>,
    /// No-album folder template.
    #[arg(long)]
    no_album_folder_template: Option<String>,
    /// Playlist folder template (alias: --playlist-file-template).
    #[arg(long, visible_alias = "playlist-file-template")]
    playlist_folder_template: Option<String>,
    /// Single-disc file template.
    #[arg(long)]
    single_disc_file_template: Option<String>,
    /// Multi-disc file template.
    #[arg(long)]
    multi_disc_file_template: Option<String>,
    /// No-album file template.
    #[arg(long)]
    no_album_file_template: Option<String>,
    /// Date tag template.
    #[arg(long)]
    date_tag_template: Option<String>,
    /// Download mode (`ytdlp` / `nm3u8dlre`), accepted for compatibility; the
    /// native engine always uses its built-in downloader.
    #[arg(long)]
    download_mode: Option<String>,
    /// Uploaded-video quality: best, ask.
    #[arg(long, visible_alias = "quality-post")]
    uploaded_video_quality: Option<String>,
    /// Use wrapper-v2 for FairPlay (requires --wrapper-url or wrapper settings).
    #[arg(long)]
    use_wrapper: bool,
    /// Wrapper-v2 base URL (e.g. http://127.0.0.1:10020).
    #[arg(long)]
    wrapper_url: Option<String>,
    /// Wrapper-v2 decrypt host.
    #[arg(long)]
    wrapper_decrypt_host: Option<String>,
    /// Wrapper-v2 decrypt port.
    #[arg(long)]
    wrapper_decrypt_port: Option<u16>,
    /// DRM backend: widevine, playready (playready not supported yet).
    #[arg(long)]
    drm_backend: Option<String>,
    /// PlayReady .prd path (not supported yet).
    #[arg(long)]
    prd_path: Option<String>,
    /// Log level: debug, info, warning, error, critical.
    #[arg(long)]
    log_level: Option<String>,
    /// Write logs to this file instead of stderr.
    #[arg(long)]
    log_file: Option<String>,
}

const SUBCOMMANDS: &[&str] = &[
    "serve", "server", "download", "desktop", "deps", "version", "paths",
];

/// Map CLI log levels (Python/gamdl naming) to `tracing` filter levels.
fn tracing_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warning" | "warn" => "warn",
        "error" | "critical" => "error",
        _ => "info",
    }
}

/// Normalise to the `DownloadOptions::validate` vocabulary.
fn normalise_log_level(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "debug" => "DEBUG".into(),
        "warning" | "warn" => "WARNING".into(),
        "error" => "ERROR".into(),
        "critical" => "CRITICAL".into(),
        "info" => "INFO".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// Expand the legacy entry points so both `amdl server` and `amdl --server`
/// work, bare URLs imply `download`, and `server` is an alias for `serve`.
fn rewrite_args(raw: Vec<String>) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut force_server = false;
    let mut force_desktop = false;
    for arg in raw {
        if arg == "--server" {
            force_server = true;
            continue;
        }
        if arg == "--desktop" {
            force_desktop = true;
            continue;
        }
        args.push(arg);
    }
    if force_server {
        args.insert(0, "serve".into());
    } else if force_desktop {
        args.insert(0, "desktop".into());
    } else if let Some(first) = args.first() {
        if !SUBCOMMANDS.contains(&first.as_str()) && !first.starts_with('-') {
            args.insert(0, "download".into());
        }
    }
    if args.first().map(String::as_str) == Some("server") {
        args[0] = "serve".into();
    }
    args
}

fn print_gamdl_help() -> anyhow::Result<()> {
    let mut cmd = Cli::command();
    if let Some(sub) = cmd.find_subcommand_mut("download") {
        sub.print_long_help()?;
    } else {
        cmd.print_help()?;
    }
    println!();
    Ok(())
}

/// Log writer that appends to a shared file handle.
#[derive(Clone)]
struct FileWriter(Arc<std::sync::Mutex<std::fs::File>>);

impl std::io::Write for FileWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log file poisoned").write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().expect("log file poisoned").flush()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for FileWriter {
    type Writer = FileWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn init_tracing(level: Option<&str>, log_file: Option<&str>) -> anyhow::Result<()> {
    let requested = level.unwrap_or("info");
    let fallback = format!("amdl={}", tracing_level(requested));
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| fallback.into());
    if let Some(path) = log_file.map(str::trim).filter(|p| !p.is_empty()) {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|err| anyhow::anyhow!("failed to open log file {path}: {err}"))?;
        let writer = FileWriter(Arc::new(std::sync::Mutex::new(file)));
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(writer)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }
    Ok(())
}

fn parse_enum<T: WireEnum>(flag: &str, raw: &str) -> anyhow::Result<T> {
    T::from_wire(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid value for {flag}: {raw} (valid: {})",
            T::valid_values().join(", ")
        )
    })
}

fn parse_list<T: WireEnum + Copy>(flag: &str, raw: &str) -> anyhow::Result<Vec<T>> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push(parse_enum::<T>(flag, trimmed)?);
    }
    if out.is_empty() {
        anyhow::bail!("{flag} must contain at least one value");
    }
    Ok(out)
}

/// Apply explicit CLI flags on top of settings-derived defaults.
fn apply_download_args(args: &DownloadArgs, options: &mut DownloadOptions) -> anyhow::Result<()> {
    if let Some(output) = args.output.clone() {
        options.output_path = output;
    }
    if let Some(codec) = args.codec.as_deref() {
        options.codec_song = parse_enum::<SongCodec>("--codec", codec)?;
    }
    if let Some(raw) = args.song_codec_priority.as_deref() {
        options.song_codec_priority = Some(parse_list::<SongCodec>("--song-codec-priority", raw)?);
    }
    if let Some(codec) = args.music_video_codec.as_deref() {
        options.codec_music_video = parse_enum::<MusicVideoCodec>("--music-video-codec", codec)?;
    }
    if let Some(raw) = args.music_video_codec_priority.as_deref() {
        let list = parse_list::<MusicVideoCodec>("--music-video-codec-priority", raw)?;
        options.codec_music_video = list[0];
        options.music_video_codec_priority = Some(list);
    }
    if let Some(resolution) = args.music_video_resolution {
        options.music_video_resolution = Some(resolution);
    }
    if let Some(raw) = args.artist_auto_select.as_deref() {
        options.artist_auto_select =
            Some(parse_enum::<ArtistMediaType>("--artist-auto-select", raw)?);
    }
    if let Some(cookies) = args.cookies.clone() {
        options.cookies_path = cookies;
    }
    if let Some(wvd) = args.wvd.clone() {
        options.wvd_path = Some(wvd);
    }
    if let Some(language) = args.language.clone() {
        options.language = language;
    }
    if let Some(format) = args.audio_format.clone() {
        options.audio_format = Some(format);
    }
    if let Some(format) = args.video_format.clone() {
        options.video_format = Some(format);
    }
    if let Some(ffmpeg) = args.ffmpeg.clone() {
        options.ffmpeg_path = ffmpeg;
    }
    if let Some(temp) = args.temp_path.clone() {
        options.temp_path = temp;
    }
    if let Some(raw) = args.synced_lyrics_format.as_deref() {
        options.synced_lyrics_format =
            parse_enum::<SyncedLyricsFormat>("--synced-lyrics-format", raw)?;
    }
    if args.synced_lyrics_only {
        options.synced_lyrics_only = true;
        options.no_synced_lyrics = false;
    }
    if args.no_synced_lyrics {
        options.no_synced_lyrics = true;
        options.synced_lyrics_only = false;
    }
    if args.save_cover {
        options.save_cover = true;
    }
    if args.save_playlist {
        options.save_playlist = true;
    }
    if let Some(raw) = args.cover_format.as_deref() {
        options.cover_format = parse_enum::<amdl_core::enums::CoverFormat>("--cover-format", raw)?;
    }
    if let Some(size) = args.cover_size {
        options.cover_size = size;
    }
    if args.overwrite {
        options.overwrite = true;
    }
    if args.read_urls_as_txt {
        options.read_urls_as_txt = true;
    }
    if let Some(truncate) = args.truncate {
        options.truncate = Some(truncate);
    }
    if let Some(tags) = args.exclude_tags.clone() {
        options.exclude_tags = Some(tags);
    }
    if let Some(value) = args.album_folder_template.clone() {
        options.template_folder_album = value;
    }
    if let Some(value) = args.compilation_folder_template.clone() {
        options.template_folder_compilation = value;
    }
    if let Some(value) = args.no_album_folder_template.clone() {
        options.template_folder_no_album = value;
    }
    if let Some(value) = args.playlist_folder_template.clone() {
        options.template_file_playlist = value;
    }
    if let Some(value) = args.single_disc_file_template.clone() {
        options.template_file_single_disc = value;
    }
    if let Some(value) = args.multi_disc_file_template.clone() {
        options.template_file_multi_disc = value;
    }
    if let Some(value) = args.no_album_file_template.clone() {
        options.template_file_no_album = value;
    }
    if let Some(value) = args.date_tag_template.clone() {
        options.template_date = value;
    }
    if let Some(raw) = args.download_mode.as_deref() {
        options.download_mode = parse_enum::<DownloadMode>("--download-mode", raw)?;
    }
    if let Some(raw) = args.uploaded_video_quality.as_deref() {
        options.quality_post = parse_enum::<UploadedVideoQuality>("--uploaded-video-quality", raw)?;
    }
    if args.use_wrapper {
        options.use_wrapper = true;
    }
    if let Some(url) = args.wrapper_url.clone() {
        options.wrapper_url = Some(url);
    }
    if let Some(host) = args.wrapper_decrypt_host.clone() {
        options.wrapper_decrypt_host = Some(host);
    }
    if let Some(port) = args.wrapper_decrypt_port {
        options.wrapper_decrypt_port = Some(port);
    }
    if let Some(backend) = args.drm_backend.as_deref() {
        match backend.trim().to_ascii_lowercase().as_str() {
            "widevine" => {}
            "playready" => {
                anyhow::bail!(
                    "DRM backend `playready` is not supported by the native engine yet"
                );
            }
            other => anyhow::bail!("unknown --drm-backend value: {other}"),
        }
    }
    if args.prd_path.is_some() {
        anyhow::bail!("--prd-path (PlayReady) is not supported by the native engine yet");
    }
    if let Some(raw) = args.log_level.as_deref() {
        options.log_level = normalise_log_level(raw);
    }
    Ok(())
}

/// Port candidates: a single exact port when the user was explicit (`--port`
/// or `$PORT`), otherwise the preferred port followed by 49 successors.
fn bind_candidates(preferred: u16, explicit: bool) -> Vec<u16> {
    if explicit {
        vec![preferred]
    } else {
        (0..PORT_SCAN_ATTEMPTS)
            .map(|offset| preferred.saturating_add(offset))
            .collect()
    }
}

fn desktop_binary() -> anyhow::Result<PathBuf> {
    if let Ok(custom) = std::env::var("AMDL_APP_BIN") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Ok(path);
        }
    }
    let exe = std::env::current_exe()?;
    let dir = exe.parent().unwrap_or_else(|| FsPath::new("."));
    let name = if cfg!(windows) { "amdl-app.exe" } else { "amdl-app" };
    let candidate = dir.join(name);
    if candidate.is_file() {
        return Ok(candidate);
    }
    anyhow::bail!(
        "desktop shell binary `{name}` not found next to {}; build it with `cargo build -p amdl-app`, run the packaged app, or set AMDL_APP_BIN",
        exe.display()
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    let raw: Vec<String> = argv.iter().skip(1).cloned().collect();
    if raw.iter().any(|arg| arg == "--gamdl-help") {
        return print_gamdl_help();
    }

    let mut full = vec![argv.first().cloned().unwrap_or_else(|| "amdl".into())];
    full.extend(rewrite_args(raw));
    let cli = Cli::parse_from(full);

    let (log_level, log_file) = match &cli.command {
        Commands::Serve { log_level, .. } => (log_level.clone(), None),
        Commands::Download(args) => (args.log_level.clone(), args.log_file.clone()),
        _ => (None, None),
    };
    init_tracing(log_level.as_deref(), log_file.as_deref())?;

    match cli.command {
        Commands::Serve {
            host,
            port,
            log_level: _,
        } => {
            let env_port = std::env::var("PORT")
                .ok()
                .and_then(|value| value.trim().parse::<u16>().ok());
            let (preferred, explicit) = match (port, env_port) {
                (Some(port), _) => (port, true),
                (None, Some(port)) => (port, true),
                (None, None) => (8000, false),
            };
            let state = AppState::new(Arc::new(amdl_core::engine::NativeExecutor));
            let mut last_error: Option<String> = None;
            let mut bound = None;
            for candidate in bind_candidates(preferred, explicit) {
                let target = format!("{host}:{candidate}");
                match tokio::net::TcpListener::bind(&target).await {
                    Ok(listener) => {
                        bound = Some((candidate, listener));
                        break;
                    }
                    Err(err) => last_error = Some(format!("{target}: {err}")),
                }
            }
            let Some((chosen, listener)) = bound else {
                anyhow::bail!(
                    "failed to bind {host}:{preferred}: {}",
                    last_error.unwrap_or_else(|| "unknown error".into())
                );
            };
            if !explicit && chosen != preferred {
                tracing::info!("Port {preferred} in use — using port {chosen} instead");
            }
            let actual: SocketAddr = listener
                .local_addr()
                .map_err(|err| anyhow::anyhow!("failed to read bound address: {err}"))?;
            tracing::info!("AMDL server listening on http://{actual}");
            serve_listener(state, listener).await?;
        }
        Commands::Download(args) => {
            // CLI defaults come from settings.json; explicit flags win.
            let mut options: DownloadOptions =
                serde_json::from_value(amdl_core::settings::load()).unwrap_or_default();
            apply_download_args(&args, &mut options)?;
            options.normalise();
            options
                .validate()
                .map_err(|err| anyhow::anyhow!("invalid options: {err}"))?;
            let reporter = TaskReporter::detached("cli");
            if args.download_mode.is_some() {
                reporter.log(
                    "note: --download-mode is accepted for compatibility; the native engine always uses its built-in downloader",
                );
            }
            let result = amdl_core::engine::NativeExecutor
                .execute(options, reporter.clone())
                .await;
            for line in reporter.logs() {
                println!("{line}");
            }
            if let Err(err) = result {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        }
        Commands::Desktop { .. } => {
            let binary = desktop_binary()?;
            tracing::info!("launching desktop shell: {}", binary.display());
            let status = std::process::Command::new(&binary).status()?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
        Commands::Deps { install } => {
            let platform = deps::Platform::current();
            if install {
                let progress = deps::ensure_dependencies(&platform).await;
                for (name, item) in &progress {
                    println!(
                        "{name}: {} ({}%){}",
                        item.status,
                        item.progress,
                        if item.error.is_empty() {
                            String::new()
                        } else {
                            format!(" — {}", item.error)
                        }
                    );
                }
            } else {
                for name in deps::ALL_DEPENDENCIES {
                    let item = deps::find_executable(name, None).await;
                    println!(
                        "{name}: {} (path={}, version={})",
                        if item.found { "ok" } else { "missing" },
                        item.path.as_deref().unwrap_or("-"),
                        item.version.as_deref().unwrap_or("-")
                    );
                }
                println!("platform: {}/{}", platform.os.as_str(), platform.arch);
            }
        }
        Commands::Version => println!("amdl {VERSION}"),
        Commands::Paths => {
            println!("data_dir: {}", paths::data_dir().display());
            println!("bin_dir: {}", paths::bin_dir().display());
            println!("settings: {}", paths::settings_file().display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_args_supports_legacy_entry_points() {
        assert_eq!(
            rewrite_args(vec!["--server".into(), "--port".into(), "9000".into()]),
            vec!["serve", "--port", "9000"]
        );
        assert_eq!(
            rewrite_args(vec!["--desktop".into()]),
            vec!["desktop"]
        );
        assert_eq!(
            rewrite_args(vec!["server".into(), "--host".into(), "0.0.0.0".into()]),
            vec!["serve", "--host", "0.0.0.0"]
        );
        assert_eq!(
            rewrite_args(vec!["https://music.apple.com/cn/song/1".into()]),
            vec!["download", "https://music.apple.com/cn/song/1"]
        );
        assert_eq!(
            rewrite_args(vec!["download".into(), "535824738".into()]),
            vec!["download", "535824738"]
        );
        assert_eq!(
            rewrite_args(vec!["--help".into()]),
            vec!["--help"]
        );
        assert_eq!(rewrite_args(vec![]), Vec::<String>::new());
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn bind_candidates_only_scan_when_port_is_implicit() {
        let candidates = bind_candidates(8000, false);
        assert_eq!(candidates.len(), PORT_SCAN_ATTEMPTS as usize);
        assert_eq!(candidates[0], 8000);
        assert_eq!(candidates[1], 8001);
        assert_eq!(bind_candidates(8000, true), vec![8000]);
        assert_eq!(bind_candidates(0, true), vec![0]);
        // Never wraps past u16::MAX.
        assert!(bind_candidates(u16::MAX, false).iter().all(|p| *p == u16::MAX));
    }

    #[test]
    fn explicit_flags_override_settings_defaults() {
        let mut options = DownloadOptions::default();
        options.synced_lyrics_format = SyncedLyricsFormat::Lrc;
        options.template_folder_album = "{album_artist}/{album}".into();
        options.save_cover = false;

        let mut args = Cli::command();
        let _ = args.find_subcommand_mut("download").unwrap();
        let parsed = Cli::try_parse_from([
            "amdl",
            "download",
            "535824738",
            "--synced-lyrics-format",
            "ttml",
            "--save-cover",
            "--cover-size",
            "600",
            "--exclude-tags",
            "comment,lyrics",
            "--truncate",
            "30",
            "--album-folder-template",
            "{album}",
            "--song-codec-priority",
            "alac,aac-web",
            "--uploaded-video-quality",
            "ask",
            "--artist-auto-select",
            "top-songs",
        ])
        .expect("valid cli");
        let Commands::Download(args) = parsed.command else {
            panic!("expected download command");
        };
        apply_download_args(&args, &mut options).unwrap();
        options.normalise();
        assert_eq!(options.synced_lyrics_format, SyncedLyricsFormat::Ttml);
        assert!(options.save_cover);
        assert_eq!(options.cover_size, 600);
        assert_eq!(options.exclude_tags.as_deref(), Some("comment,lyrics"));
        assert_eq!(options.truncate, Some(30));
        assert_eq!(options.template_folder_album, "{album}");
        assert_eq!(
            options.song_codec_priority,
            Some(vec![SongCodec::Alac, SongCodec::AacWeb])
        );
        assert_eq!(options.quality_post, UploadedVideoQuality::Ask);
        assert_eq!(options.artist_auto_select, Some(ArtistMediaType::TopSongs));
    }

    #[test]
    fn invalid_enum_and_playready_flags_fail_clearly() {
        let parse = |extra: &[&str]| {
            let mut argv = vec!["amdl", "download", "535824738"];
            argv.extend_from_slice(extra);
            let parsed = Cli::try_parse_from(argv).expect("clap parse");
            let Commands::Download(args) = parsed.command else {
                panic!("expected download");
            };
            apply_download_args(&args, &mut DownloadOptions::default())
        };
        let err = parse(&["--cover-format", "gif"]).unwrap_err().to_string();
        assert!(err.contains("invalid value for --cover-format"), "{err}");
        let err = parse(&["--drm-backend", "playready"]).unwrap_err().to_string();
        assert!(err.contains("playready"), "{err}");
        let err = parse(&["--prd-path", "/tmp/x.prd"]).unwrap_err().to_string();
        assert!(err.contains("PlayReady"), "{err}");
        let err = parse(&["--cover-size", "10"]);
        // Range validation happens in DownloadOptions::validate, not apply.
        assert!(err.is_ok());
        let err = parse(&["--artist-auto-select", "everything"]).unwrap_err().to_string();
        assert!(err.contains("invalid value for --artist-auto-select"), "{err}");
    }

    #[test]
    fn read_urls_flag_is_accepted_by_clap() {
        let parsed = Cli::try_parse_from(["amdl", "download", "urls.txt", "--read-urls-as-txt"])
            .expect("valid cli");
        let Commands::Download(args) = parsed.command else {
            panic!("expected download");
        };
        assert!(args.read_urls_as_txt);
    }
}
