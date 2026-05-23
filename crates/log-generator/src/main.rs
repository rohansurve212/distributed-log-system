use anyhow::Result;
use clap::Parser;
use dls_log_generator::LogGenerator;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};

#[derive(Parser, Debug)]
#[command(name = "log-generator")]
#[command(about = "Generates realistic web server log entries at configurable rates")]
struct Cli {
    /// Target rate in lines per second (0 = unlimited)
    #[arg(short, long, default_value = "100")]
    rate: u64,

    /// Duration in seconds (0 = run forever)
    #[arg(short, long, default_value = "0")]
    duration: u64,

    /// Total number of lines to generate (0 = unlimited, respects --duration)
    #[arg(short, long, default_value = "0")]
    count: u64,

    /// Output file path (omit for stdout)
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Source/hostname for generated log entries
    #[arg(short, long, default_value = "webserver-01")]
    source: String,

    /// Random seed for reproducible output
    #[arg(long)]
    seed: Option<u64>,

    /// Output format: "apache" or "json"
    #[arg(short, long, default_value = "apache")]
    format: OutputFormat,

    /// Batch size for writes (higher = better throughput, more latency)
    #[arg(long, default_value = "64")]
    batch_size: usize,
}

#[derive(Debug, Clone, clap::ValueEnum)]
enum OutputFormat {
    Apache,
    Json,
}

fn format_entry(entry: &dls_common::LogEntry, format: &OutputFormat) -> String {
    match format {
        OutputFormat::Apache => entry.to_apache_combined(),
        OutputFormat::Json => serde_json::to_string(entry).unwrap_or_default(),
    }
}

/// Rate limiter using a simple token-bucket approach.
/// We accumulate tokens based on elapsed time and spend them on writes.
struct RateLimiter {
    rate: u64,
    tokens: f64,
    last_refill: Instant,
}

impl RateLimiter {
    fn new(rate: u64) -> Self {
        Self {
            rate,
            tokens: 0.0,
            last_refill: Instant::now(),
        }
    }

    /// Wait until we have enough tokens for `count` items.
    /// Returns immediately if rate is 0 (unlimited).
    async fn acquire(&mut self, count: usize) {
        if self.rate == 0 {
            return;
        }

        loop {
            let now = Instant::now();
            let elapsed = now.duration_since(self.last_refill).as_secs_f64();
            self.tokens += elapsed * self.rate as f64;
            self.last_refill = now;

            // Cap tokens to prevent burst after long pauses
            if self.tokens > self.rate as f64 {
                self.tokens = self.rate as f64;
            }

            let needed = count as f64;
            if self.tokens >= needed {
                self.tokens -= needed;
                return;
            }

            // Sleep until we'd have enough tokens
            let deficit = needed - self.tokens;
            let wait_secs = deficit / self.rate as f64;
            tokio::time::sleep(Duration::from_secs_f64(wait_secs)).await;
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize tracing for our own instrumentation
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
        rate = cli.rate,
        duration = cli.duration,
        count = cli.count,
        source = %cli.source,
        output = ?cli.output,
        format = ?cli.format,
        batch_size = cli.batch_size,
        "Starting log generator"
    );

    let mut generator = match cli.seed {
        Some(seed) => LogGenerator::with_seed(&cli.source, seed),
        None => LogGenerator::new(&cli.source),
    };

    let deadline = if cli.duration > 0 {
        Some(Instant::now() + Duration::from_secs(cli.duration))
    } else {
        None
    };

    let max_count = if cli.count > 0 { Some(cli.count) } else { None };

    let mut rate_limiter = RateLimiter::new(cli.rate);
    let mut total_written: u64 = 0;
    let start = Instant::now();

    // Buffer for batching output
    let mut buf = Vec::with_capacity(cli.batch_size * 512);

    fn effective_batch_count(batch_size: usize, rate: u64) -> usize {
        if rate == 0 {
            batch_size
        } else {
            std::cmp::max(1, std::cmp::min(batch_size, rate as usize))
        }
    }

    // Use async file or stdout
    match &cli.output {
        Some(path) => {
            let mut file = tokio::fs::File::create(path).await?;
            info!("Writing to {}", path.display());

            loop {
                if let Some(deadline) = deadline {
                    if Instant::now() >= deadline {
                        break;
                    }
                }
                if let Some(max) = max_count {
                    if total_written >= max {
                        break;
                    }
                }

                let batch_count = match max_count {
                    Some(max) => cli.batch_size.min((max - total_written) as usize),
                    None => cli.batch_size,
                };
                let batch_count = effective_batch_count(batch_count, cli.rate);

                rate_limiter.acquire(batch_count).await;

                buf.clear();
                for _ in 0..batch_count {
                    let entry = generator.generate();
                    let line = format_entry(&entry, &cli.format);
                    buf.extend_from_slice(line.as_bytes());
                    buf.push(b'\n');
                }

                file.write_all(&buf).await?;
                total_written += batch_count as u64;
            }

            file.flush().await?;
        }
        None => {
            // Stdout — use BufWriter for performance
            let stdout = std::io::stdout();
            let mut writer = std::io::BufWriter::new(stdout.lock());

            loop {
                if let Some(deadline) = deadline {
                    if Instant::now() >= deadline {
                        break;
                    }
                }
                if let Some(max) = max_count {
                    if total_written >= max {
                        break;
                    }
                }

                let batch_count = match max_count {
                    Some(max) => cli.batch_size.min((max - total_written) as usize),
                    None => cli.batch_size,
                };
                let batch_count = effective_batch_count(batch_count, cli.rate);

                // For stdout, we can't use async sleep easily with sync writer.
                // Use a simpler blocking approach when rate > 0.
                if cli.rate > 0 {
                    let expected_time =
                        Duration::from_secs_f64(total_written as f64 / cli.rate as f64);
                    let actual_time = start.elapsed();
                    if actual_time < expected_time {
                        std::thread::sleep(expected_time - actual_time);
                    }
                }

                for _ in 0..batch_count {
                    let entry = generator.generate();
                    let line = format_entry(&entry, &cli.format);
                    writeln!(writer, "{line}")?;
                }
                writer.flush()?;
                total_written += batch_count as u64;
            }
        }
    }

    let elapsed = start.elapsed();
    let actual_rate = if elapsed.as_secs_f64() > 0.0 {
        total_written as f64 / elapsed.as_secs_f64()
    } else {
        0.0
    };

    info!(
        total_lines = total_written,
        elapsed_secs = format!("{:.2}", elapsed.as_secs_f64()),
        actual_rate = format!("{:.0} lines/sec", actual_rate),
        "Generation complete"
    );

    if cli.rate > 0 {
        let rate_accuracy = (actual_rate / cli.rate as f64) * 100.0;
        if !(90.0..=110.0).contains(&rate_accuracy) {
            warn!(
                target_rate = cli.rate,
                actual_rate = format!("{:.0}", actual_rate),
                "Rate deviated significantly from target"
            );
        }
    }

    Ok(())
}
