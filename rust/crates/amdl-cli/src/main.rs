//! AMDL command line entry point (Rust port).

use std::net::SocketAddr;
use std::sync::Arc;

use clap::{Parser, Subcommand};

use amdl_core::enums::{FromWire, SongCodec};
use amdl_core::deps;
use amdl_core::options::DownloadOptions;
use amdl_core::paths;
use amdl_core::task::{DownloadExecutor, TaskReporter};
use amdl_core::VERSION;
use amdl_server::{serve, AppState};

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
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8000)]
        port: u16,
    },
    /// Download songs directly from the command line.
    Download {
        /// Apple Music URLs (song/album/playlist/music-video) or numeric song ids.
        #[arg(required = true)]
        urls: Vec<String>,
        /// Output directory (defaults to the configured output_path).
        #[arg(long)]
        output: Option<String>,
        /// Song codec (aac-web, alac, aac, atmos, ...).
        #[arg(long, default_value = "aac-web")]
        codec: String,
        /// Path to cookies.txt exported from music.apple.com.
        #[arg(long)]
        cookies: Option<String>,
        /// Path to a Widevine .wvd device file.
        #[arg(long)]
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
        #[arg(long)]
        ffmpeg: Option<String>,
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "amdl=info".into()),
        )
        .init();

    match Cli::parse().command {
        Commands::Serve { host, port } => {
            let addr: SocketAddr = format!("{host}:{port}").parse()?;
            let state = AppState::new(Arc::new(amdl_core::engine::NativeExecutor));
            tracing::info!("AMDL server listening on http://{addr}");
            serve(state, addr).await?;
        }
        Commands::Download {
            urls,
            output,
            codec,
            cookies,
            wvd,
            language,
            audio_format,
            video_format,
            ffmpeg,
        } => {
            let song_codec = SongCodec::from_wire(&codec)
                .ok_or_else(|| anyhow::anyhow!("unknown codec: {codec}"))?;
            // CLI defaults come from settings.json; explicit flags win.
            let mut options: DownloadOptions =
                serde_json::from_value(amdl_core::settings::load()).unwrap_or_default();
            options.urls = urls;
            options.codec_song = song_codec;
            if let Some(output) = output {
                options.output_path = output;
            }
            if let Some(cookies) = cookies {
                options.cookies_path = cookies;
            }
            if let Some(wvd) = wvd {
                options.wvd_path = Some(wvd);
            }
            if let Some(language) = language {
                options.language = language;
            }
            if let Some(audio_format) = audio_format {
                options.audio_format = Some(audio_format);
            }
            if let Some(video_format) = video_format {
                options.video_format = Some(video_format);
            }
            if let Some(ffmpeg) = ffmpeg {
                options.ffmpeg_path = ffmpeg;
            }
            options.normalise();
            options
                .validate()
                .map_err(|err| anyhow::anyhow!("invalid options: {err}"))?;
            let reporter = TaskReporter::detached("cli");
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
