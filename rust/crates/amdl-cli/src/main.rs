//! AMDL command line entry point (Rust port).

use std::net::SocketAddr;
use std::sync::Arc;

use clap::{Parser, Subcommand};

use amdl_core::paths;
use amdl_core::task::StubExecutor;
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
            let state = AppState::new(Arc::new(StubExecutor));
            tracing::info!("AMDL server listening on http://{addr}");
            serve(state, addr).await?;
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
