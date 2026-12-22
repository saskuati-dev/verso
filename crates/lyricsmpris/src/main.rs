use clap::Parser;
#[cfg(unix)]
use lyricsmpris::mpris::metadata::set_isrc_enabled;
use lyricsmpris::{Config, apply_toml_and_env};
use std::error::Error;
use std::fs::OpenOptions;
use tracing_subscriber::EnvFilter;

/// Starts the appropriate UI mode based on configuration.
async fn start_ui(config: Config) -> Result<(), Box<dyn Error + Send + Sync>> {
    if config.pipe {
        lyricsmpris::ui::pipe::display_lyrics_pipe(config).await
    } else {
        let enable_karaoke = !config.no_karaoke;
        lyricsmpris::ui::modern::display_lyrics_modern(config, enable_karaoke).await
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let pipe_mode = std::env::args().any(|a| a == "--pipe");
    if pipe_mode {
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::from_default_env())
            .with_target(true)
            .with_thread_ids(false)
            .with_writer(std::io::stderr)
            .init();
    } else {
        lyricsmpris::ui::modern::install_panic_hook();

        let log_path =
            std::env::var("RUST_LOG_FILE").unwrap_or_else(|_| "/tmp/lyricsmpris.log".to_string());
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .expect("Failed to open log file");
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::from_default_env())
            .with_target(true)
            .with_thread_ids(false)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(log_file))
            .init();
    }

    let mut cfg = Config::parse();
    if let Err(err) = apply_toml_and_env(&mut cfg) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }

    #[cfg(unix)]
    set_isrc_enabled(cfg.isrc);

    start_ui(cfg).await.map_err(|e| {
        tracing::error!(error = %e, "Application error");
        e
    })
}
