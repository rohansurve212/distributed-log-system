use anyhow::Result;
use clap::Parser;
use dls_log_collector::{CollectorConfig, LogCollector};
use std::io::{self, Write};
use std::path::PathBuf;
use tracing::info;

#[derive(Parser, Debug)]
#[command(name = "log-collector")]
#[command(about = "Watches log files and emits new lines as they appear")]
struct Cli {
    /// Log file paths or directories to watch
    #[arg(required = true)]
    paths: Vec<PathBuf>,

    /// Path for the offset checkpoint file
    #[arg(long, default_value = "./collector_checkpoint.json")]
    checkpoint: PathBuf,

    /// Checkpoint flush interval in seconds
    #[arg(long, default_value = "5")]
    checkpoint_interval: u64,

    /// Read existing file content on first run (default: start from end)
    #[arg(long)]
    read_existing: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    info!(
        paths = ?cli.paths,
        checkpoint = %cli.checkpoint.display(),
        read_existing = cli.read_existing,
        "Starting log collector"
    );

    let config = CollectorConfig {
        watch_paths: cli.paths,
        checkpoint_path: cli.checkpoint,
        checkpoint_interval_secs: cli.checkpoint_interval,
        read_existing: cli.read_existing,
    };

    let mut collector = LogCollector::new(config)?;

    // For now, emit lines to stdout.
    // In the future, this callback will send lines to the parser
    // or directly to a channel for downstream processing.
    collector.run(|path, line| {
        println!("[{}] {}", path.display(), line);
        let _ = io::stdout().flush(); // Ensure output is not buffered
    })?;

    Ok(())
}
