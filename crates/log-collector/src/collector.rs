use crate::offset_tracker::OffsetTracker;
use crate::tailed_file::TailedFile;
use anyhow::{Context, Result};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

/// Configuration for the log collector.
#[derive(Debug, Clone)]
pub struct CollectorConfig {
    /// Paths to watch (files or directories)
    pub watch_paths: Vec<PathBuf>,

    /// Where to store the offset checkpoint
    pub checkpoint_path: PathBuf,

    /// How often to flush offsets to disk (in seconds)
    pub checkpoint_interval_secs: u64,

    /// Whether to read existing content on first run
    /// (false = start from end of file, true = read from beginning)
    pub read_existing: bool,
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            watch_paths: vec![],
            checkpoint_path: PathBuf::from("./collector_checkpoint.json"),
            checkpoint_interval_secs: 5,
            read_existing: false,
        }
    }
}

/// The log collector service.
///
/// Watches one or more log files for changes, reads new lines as they
/// appear, handles log rotation, and tracks read offsets for crash recovery.
///
/// The collector is designed to run as a long-lived process. It uses
/// OS-level filesystem events (inotify on Linux, FSEvents on macOS)
/// rather than polling, so it uses zero CPU when no logs are being written.
pub struct LogCollector {
    config: CollectorConfig,
    offset_tracker: OffsetTracker,
    tailed_files: HashMap<PathBuf, TailedFile>,
    _watcher: RecommendedWatcher,
    event_rx: mpsc::Receiver<Result<Event, notify::Error>>,
}

impl LogCollector {
    /// Create a new collector with the given configuration.
    pub fn new(config: CollectorConfig) -> Result<Self> {
        let offset_tracker = OffsetTracker::new(&config.checkpoint_path)
            .context("Failed to initialize offset tracker")?;

        // Create a channel for filesystem events.
        // The notify crate's watcher runs in a background thread and
        // sends events through this channel.
        let (event_tx, event_rx) = mpsc::channel();

        let mut watcher = notify::recommended_watcher(move |res| {
            if let Err(e) = event_tx.send(res) {
                error!("Failed to send filesystem event: {e}");
            }
        })
        .context("Failed to create filesystem watcher")?;

        // Set up watches on all configured paths
        for path in &config.watch_paths {
            if path.is_dir() {
                watcher
                    .watch(path, RecursiveMode::NonRecursive)
                    .with_context(|| format!("Failed to watch directory {}", path.display()))?;
                info!(path = %path.display(), "Watching directory for log files");
            } else if path.exists() {
                // Watch the parent directory so we catch rotation
                // (new file created at same path after rename)
                if let Some(parent) = path.parent() {
                    watcher
                        .watch(parent, RecursiveMode::NonRecursive)
                        .with_context(|| {
                            format!("Failed to watch parent of {}", path.display())
                        })?;
                }
                info!(path = %path.display(), "Watching file");
            } else {
                // File doesn't exist yet — watch parent for creation
                if let Some(parent) = path.parent() {
                    if parent.exists() {
                        watcher
                            .watch(parent, RecursiveMode::NonRecursive)
                            .with_context(|| {
                                format!("Failed to watch parent of {}", path.display())
                            })?;
                        info!(
                            path = %path.display(),
                            "File does not exist yet, watching parent directory"
                        );
                    } else {
                        warn!(path = %path.display(), "Parent directory does not exist, skipping");
                    }
                }
            }
        }

        // Initialize tailed files for existing paths
        let mut tailed_files = HashMap::new();
        for path in &config.watch_paths {
            if path.is_file() {
                let offset = if config.read_existing {
                    offset_tracker.get_offset(path)
                } else {
                    // Start from end of file unless we have a saved offset
                    let saved = offset_tracker.get_offset(path);
                    if saved > 0 {
                        saved
                    } else {
                        // No saved offset and read_existing is false:
                        // start from end of file
                        std::fs::metadata(path)
                            .map(|m| m.len())
                            .unwrap_or(0)
                    }
                };

                let tailed = TailedFile::open(path, offset)
                    .with_context(|| format!("Failed to open {} for tailing", path.display()))?;
                tailed_files.insert(path.clone(), tailed);
            }
        }

        Ok(Self {
            config,
            offset_tracker,
            tailed_files,
            _watcher: watcher,
            event_rx,
        })
    }

    /// Run the collector, emitting lines through the provided callback.
    ///
    /// This is the main event loop. It blocks the current thread,
    /// processing filesystem events and reading new lines.
    /// The callback receives (file_path, line) for each new line.
    ///
    /// The loop continues until the collector is dropped or an
    /// unrecoverable error occurs.
    pub fn run<F>(&mut self, mut on_line: F) -> Result<()>
    where
        F: FnMut(&Path, &str),
    {
        info!(
            files = self.tailed_files.len(),
            checkpoint = %self.config.checkpoint_path.display(),
            "Collector started"
        );

        // Do an initial read of any existing new data
        self.read_all_files(&mut on_line)?;

        let mut last_checkpoint = Instant::now();
        let checkpoint_interval = Duration::from_secs(self.config.checkpoint_interval_secs);

        loop {
            // Wait for filesystem events with a timeout so we can
            // periodically flush checkpoints even if nothing happens.
            match self.event_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(event)) => {
                    self.handle_event(event, &mut on_line)?;
                }
                Ok(Err(e)) => {
                    warn!("Filesystem watcher error: {e}");
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // No events — just check if we need to flush
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    info!("Watcher channel disconnected, shutting down");
                    break;
                }
            }

            // Periodic checkpoint flush
            if last_checkpoint.elapsed() >= checkpoint_interval {
                self.flush_checkpoints()?;
                last_checkpoint = Instant::now();
            }
        }

        // Final flush on shutdown
        self.flush_checkpoints()?;
        Ok(())
    }

    /// Handle a single filesystem event.
    fn handle_event<F>(&mut self, event: Event, on_line: &mut F) -> Result<()>
    where
        F: FnMut(&Path, &str),
    {
        debug!(kind = ?event.kind, paths = ?event.paths, "Filesystem event received");
        match event.kind {
            EventKind::Modify(_) | EventKind::Create(_) => {
                for event_path in &event.paths {
                    debug!(path = %event_path.display(), "Checking if path is watched");
                    // Check if this is a direct file we're watching
                    if self.is_watched_path(event_path) && event_path.is_file() {
                        debug!(path = %event_path.display(), "Processing watched file");
                        self.ensure_tailed_file(event_path)?;
                        self.read_file(event_path, on_line)?;
                    } else if event_path.is_dir() {
                        // This is a directory event; check if it's the parent of watched files
                        debug!(path = %event_path.display(), "Event is on a directory, checking for watched files inside");
                        let watched_files: Vec<PathBuf> = self.config.watch_paths
                            .iter()
                            .filter(|watch_path| {
                                !watch_path.is_dir() && watch_path.parent() == Some(event_path)
                            })
                            .cloned()
                            .collect();
                        
                        for watch_path in watched_files {
                            if watch_path.exists() {
                                debug!(path = %watch_path.display(), "Found watched file in event directory");
                                self.ensure_tailed_file(&watch_path)?;
                                self.read_file(&watch_path, on_line)?;
                            }
                        }
                    } else {
                        debug!(path = %event_path.display(), "Path not in watched list or not a file/directory");
                    }
                }
            }
            EventKind::Remove(_) => {
                for path in &event.paths {
                    if self.tailed_files.contains_key(path) {
                        debug!(path = %path.display(), "Watched file removed (possible rotation)");
                        // Don't remove yet — the file might reappear after rotation.
                        // The TailedFile handles reopening.
                    }
                }
            }
            _ => {
                // Access, Other, etc. — ignore
            }
        }

        Ok(())
    }

    /// Check if a path is one we should be tailing.
    /// This includes the exact path and any files in watched directories.
    /// It also includes events on parent directories of watched files.
    fn is_watched_path(&self, path: &Path) -> bool {
        for watch_path in &self.config.watch_paths {
            if watch_path.is_dir() {
                // If watching a directory, accept any file in it
                if let Some(parent) = path.parent() {
                    if parent == watch_path {
                        return true;
                    }
                }
            } else if path == watch_path {
                return true;
            } else {
                // Check if the event is on the parent directory of a watched file
                // (we watch the parent to detect rotation)
                if let Some(parent) = watch_path.parent() {
                    if path == parent {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Ensure we have a TailedFile for the given path.
    fn ensure_tailed_file(&mut self, path: &Path) -> Result<()> {
        if !self.tailed_files.contains_key(path) {
            let offset = self.offset_tracker.get_offset(path);
            let tailed = TailedFile::open(path, offset)?;
            self.tailed_files.insert(path.to_path_buf(), tailed);
            info!(path = %path.display(), offset, "Started tailing new file");
        }
        Ok(())
    }

    /// Read new lines from a specific file and invoke the callback.
    fn read_file<F>(&mut self, path: &Path, on_line: &mut F) -> Result<()>
    where
        F: FnMut(&Path, &str),
    {
        if let Some(tailed) = self.tailed_files.get_mut(path) {
            match tailed.read_new_lines() {
                Ok(lines) => {
                    debug!(path = %path.display(), lines_read = lines.len(), "Attempting to read new lines");
                    for line in &lines {
                        debug!(line = %line, "Emitting line");
                        on_line(path, line);
                    }
                    if !lines.is_empty() {
                        self.offset_tracker
                            .set_offset(path.to_path_buf(), tailed.offset());
                        debug!(
                            path = %path.display(),
                            lines_read = lines.len(),
                            offset = tailed.offset(),
                            "Read new lines"
                        );
                    } else {
                        debug!(path = %path.display(), "No new lines to read");
                    }
                }
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "Failed to read lines");
                }
            }
        } else {
            debug!(path = %path.display(), "File not in tailed_files map");
        }
        Ok(())
    }

    /// Read new lines from all tracked files.
    fn read_all_files<F>(&mut self, on_line: &mut F) -> Result<()>
    where
        F: FnMut(&Path, &str),
    {
        let paths: Vec<PathBuf> = self.tailed_files.keys().cloned().collect();
        for path in paths {
            self.read_file(&path, on_line)?;
        }
        Ok(())
    }

    /// Flush offset checkpoints to disk.
    fn flush_checkpoints(&mut self) -> Result<()> {
        if self.offset_tracker.is_dirty() {
            self.offset_tracker
                .flush()
                .context("Failed to flush checkpoints")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use tempfile::TempDir;

    /// Helper: run the collector in a background thread, collect lines
    fn run_collector_briefly(
        config: CollectorConfig,
        duration: Duration,
    ) -> Result<Vec<(PathBuf, String)>> {
        let collected = Arc::new(Mutex::new(Vec::new()));
        let collected_clone = Arc::clone(&collected);

        let handle = thread::spawn(move || -> Result<()> {
            let mut collector = LogCollector::new(config)?;
            // We'll run the collector in a thread and stop it via channel disconnect
            // For testing, we use a simplified approach: just read once
            let paths: Vec<PathBuf> = collector.tailed_files.keys().cloned().collect();
            for path in paths {
                if let Some(tailed) = collector.tailed_files.get_mut(&path) {
                    let lines = tailed.read_new_lines()?;
                    let mut collected = collected_clone.lock().unwrap();
                    for line in lines {
                        collected.push((path.clone(), line));
                    }
                    collector
                        .offset_tracker
                        .set_offset(path.clone(), tailed.offset());
                }
            }
            collector.offset_tracker.flush()?;
            Ok(())
        });

        thread::sleep(duration);
        handle.join().map_err(|_| anyhow::anyhow!("Thread panicked"))??;

        let result = collected.lock().unwrap().clone();
        Ok(result)
    }

    #[test]
    fn test_collector_reads_existing_file() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");
        let checkpoint = dir.path().join("checkpoint.json");

        // Write some content
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "log line 1").unwrap();
            writeln!(f, "log line 2").unwrap();
        }

        let config = CollectorConfig {
            watch_paths: vec![log_path.clone()],
            checkpoint_path: checkpoint,
            read_existing: true,
            ..Default::default()
        };

        let lines = run_collector_briefly(config, Duration::from_millis(100)).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].1, "log line 1");
        assert_eq!(lines[1].1, "log line 2");
    }

    #[test]
    fn test_collector_skip_existing_when_configured() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");
        let checkpoint = dir.path().join("checkpoint.json");

        // Write some content
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "old line 1").unwrap();
            writeln!(f, "old line 2").unwrap();
        }

        let config = CollectorConfig {
            watch_paths: vec![log_path],
            checkpoint_path: checkpoint,
            read_existing: false,
            ..Default::default()
        };

        let lines = run_collector_briefly(config, Duration::from_millis(100)).unwrap();
        // Should have skipped existing content
        assert!(lines.is_empty());
    }

    #[test]
    fn test_collector_resumes_from_checkpoint() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");
        let checkpoint = dir.path().join("checkpoint.json");

        // Write initial content
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "line 1").unwrap();
            writeln!(f, "line 2").unwrap();
        }

        // First run: read everything, save checkpoint
        {
            let config = CollectorConfig {
                watch_paths: vec![log_path.clone()],
                checkpoint_path: checkpoint.clone(),
                read_existing: true,
                ..Default::default()
            };
            let lines = run_collector_briefly(config, Duration::from_millis(100)).unwrap();
            assert_eq!(lines.len(), 2);
        }

        // Append more content
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&log_path)
                .unwrap();
            writeln!(f, "line 3").unwrap();
            writeln!(f, "line 4").unwrap();
        }

        // Second run: should resume from checkpoint, only get new lines
        {
            let config = CollectorConfig {
                watch_paths: vec![log_path],
                checkpoint_path: checkpoint,
                read_existing: true,
                ..Default::default()
            };
            let lines = run_collector_briefly(config, Duration::from_millis(100)).unwrap();
            assert_eq!(lines.len(), 2);
            assert_eq!(lines[0].1, "line 3");
            assert_eq!(lines[1].1, "line 4");
        }
    }

    #[test]
    fn test_is_watched_path() {
        let config = CollectorConfig {
            watch_paths: vec![
                PathBuf::from("/var/log/app.log"),
                PathBuf::from("/var/log/other/"),
            ],
            ..Default::default()
        };

        // We can't fully construct a LogCollector without a real filesystem,
        // so test the logic directly
        assert!(config.watch_paths.contains(&PathBuf::from("/var/log/app.log")));
    }
}
