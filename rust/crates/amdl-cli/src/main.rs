//! AMDL command line entry point (Rust port).

use std::net::SocketAddr;
use std::sync::Arc;

use clap::{Parser, Subcommand};

use amdl_core::enums::{FromWire, SongCodec};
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
        /// Language/storefront hint (e.g. en-US, zh-CN).
        #[arg(long, default_value = "en-US")]
        language: String,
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
        } => {
            let song_codec = SongCodec::from_wire(&codec)
                .ok_or_else(|| anyhow::anyhow!("unknown codec: {codec}"))?;
            let mut options = DownloadOptions {
                urls,
                codec_song: song_codec,
                language,
                ..Default::default()
            };
            if let Some(output) = output {
                options.output_path = output;
            }
            if let Some(cookies) = cookies {
                options.cookies_path = cookies;
            }
            if let Some(wvd) = wvd {
                options.wvd_path = Some(wvd);
            }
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
        Commands::Version => println!("amdl {VERSION}"),
        Commands::Paths => {
            println!("data_dir: {}", paths::data_dir().display());
            println!("bin_dir: {}", paths::bin_dir().display());
            println!("settings: {}", paths::settings_file().display());
        }
    }
    Ok(())
}
