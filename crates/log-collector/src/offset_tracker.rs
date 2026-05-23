use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

/// Tracks the read offset (in bytes) for each watched file.
///
/// The tracker persists state to a JSON checkpoint file on disk.
/// On startup, it loads the last saved offsets so the collector
/// can resume reading from where it left off — no duplicate
/// processing, no data loss.
///
/// This is conceptually identical to Kafka consumer offsets:
/// both track "how far have I read?" so processing can resume
/// after a crash.
#[derive(Debug)]
pub struct OffsetTracker {
    /// Map from canonical file path → byte offset
    offsets: HashMap<PathBuf, u64>,

    /// Where to persist the checkpoint on disk
    checkpoint_path: PathBuf,

    /// Whether offsets have changed since last flush
    dirty: bool,
}

/// On-disk format for the checkpoint file.
/// Using a separate struct so the serialization format
/// is decoupled from the in-memory representation.
#[derive(Serialize, Deserialize, Debug)]
struct Checkpoint {
    /// Version field for future-proofing — if we change the format,
    /// we can detect and migrate old checkpoints.
    version: u32,

    /// File path (as string for JSON compatibility) → byte offset
    offsets: HashMap<String, u64>,
}

impl Checkpoint {
    const CURRENT_VERSION: u32 = 1;
}

impl OffsetTracker {
    /// Create a new tracker that persists to the given checkpoint path.
    /// If the checkpoint file exists, loads saved offsets from it.
    pub fn new(checkpoint_path: impl Into<PathBuf>) -> Result<Self> {
        let checkpoint_path = checkpoint_path.into();
        let offsets = if checkpoint_path.exists() {
            Self::load_checkpoint(&checkpoint_path)?
        } else {
            info!(path = %checkpoint_path.display(), "No checkpoint file found, starting fresh");
            HashMap::new()
        };

        Ok(Self {
            offsets,
            checkpoint_path,
            dirty: false,
        })
    }

    /// Get the saved offset for a file, or 0 if we've never read it.
    pub fn get_offset(&self, path: &Path) -> u64 {
        self.offsets.get(path).copied().unwrap_or(0)
    }

    /// Update the offset for a file. Does not flush to disk immediately —
    /// call `flush()` periodically or on shutdown.
    pub fn set_offset(&mut self, path: PathBuf, offset: u64) {
        let prev = self.offsets.insert(path.clone(), offset);
        if prev != Some(offset) {
            self.dirty = true;
            debug!(file = %path.display(), offset, "Offset updated");
        }
    }

    /// Remove tracking for a file (e.g., when it's been rotated away
    /// and fully consumed).
    pub fn remove(&mut self, path: &Path) {
        if self.offsets.remove(path).is_some() {
            self.dirty = true;
            debug!(file = %path.display(), "Offset removed");
        }
    }

    /// Returns true if there are unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Persist current offsets to the checkpoint file.
    /// Only writes if there are changes (dirty flag).
    pub fn flush(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }

        let checkpoint = Checkpoint {
            version: Checkpoint::CURRENT_VERSION,
            offsets: self
                .offsets
                .iter()
                .map(|(k, v)| (k.to_string_lossy().into_owned(), *v))
                .collect(),
        };

        let json = serde_json::to_string_pretty(&checkpoint)
            .context("Failed to serialize checkpoint")?;

        // Write to a temp file first, then rename for atomicity.
        // This prevents corruption if the process crashes mid-write.
        let tmp_path = self.checkpoint_path.with_extension("tmp");
        std::fs::write(&tmp_path, &json)
            .with_context(|| format!("Failed to write checkpoint to {}", tmp_path.display()))?;
        std::fs::rename(&tmp_path, &self.checkpoint_path).with_context(|| {
            format!(
                "Failed to rename checkpoint {} -> {}",
                tmp_path.display(),
                self.checkpoint_path.display()
            )
        })?;

        self.dirty = false;
        debug!(
            path = %self.checkpoint_path.display(),
            files_tracked = self.offsets.len(),
            "Checkpoint flushed"
        );

        Ok(())
    }

    /// Load offsets from an existing checkpoint file.
    fn load_checkpoint(path: &Path) -> Result<HashMap<PathBuf, u64>> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read checkpoint from {}", path.display()))?;

        let checkpoint: Checkpoint = serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse checkpoint from {}", path.display()))?;

        if checkpoint.version != Checkpoint::CURRENT_VERSION {
            warn!(
                found_version = checkpoint.version,
                expected_version = Checkpoint::CURRENT_VERSION,
                "Checkpoint version mismatch, will attempt to use anyway"
            );
        }

        let offsets: HashMap<PathBuf, u64> = checkpoint
            .offsets
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), v))
            .collect();

        info!(
            path = %path.display(),
            files_tracked = offsets.len(),
            "Loaded checkpoint"
        );

        Ok(offsets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Helper to create a tracker with a temp directory
    fn test_tracker() -> (OffsetTracker, TempDir) {
        let dir = TempDir::new().unwrap();
        let checkpoint = dir.path().join("checkpoint.json");
        let tracker = OffsetTracker::new(&checkpoint).unwrap();
        (tracker, dir)
    }

    #[test]
    fn test_new_tracker_has_no_offsets() {
        let (tracker, _dir) = test_tracker();
        assert_eq!(tracker.get_offset(Path::new("/var/log/test.log")), 0);
    }

    #[test]
    fn test_set_and_get_offset() {
        let (mut tracker, _dir) = test_tracker();
        let path = PathBuf::from("/var/log/test.log");

        tracker.set_offset(path.clone(), 12345);
        assert_eq!(tracker.get_offset(&path), 12345);
    }

    #[test]
    fn test_flush_and_reload() {
        let dir = TempDir::new().unwrap();
        let checkpoint = dir.path().join("checkpoint.json");

        // Create and populate a tracker
        {
            let mut tracker = OffsetTracker::new(&checkpoint).unwrap();
            tracker.set_offset(PathBuf::from("/var/log/a.log"), 100);
            tracker.set_offset(PathBuf::from("/var/log/b.log"), 200);
            tracker.flush().unwrap();
        }

        // Create a new tracker — it should load the saved offsets
        {
            let tracker = OffsetTracker::new(&checkpoint).unwrap();
            assert_eq!(tracker.get_offset(Path::new("/var/log/a.log")), 100);
            assert_eq!(tracker.get_offset(Path::new("/var/log/b.log")), 200);
        }
    }

    #[test]
    fn test_dirty_flag() {
        let (mut tracker, _dir) = test_tracker();
        assert!(!tracker.is_dirty());

        tracker.set_offset(PathBuf::from("/test"), 100);
        assert!(tracker.is_dirty());

        tracker.flush().unwrap();
        assert!(!tracker.is_dirty());
    }

    #[test]
    fn test_remove_offset() {
        let (mut tracker, _dir) = test_tracker();
        let path = PathBuf::from("/var/log/test.log");

        tracker.set_offset(path.clone(), 500);
        assert_eq!(tracker.get_offset(&path), 500);

        tracker.remove(&path);
        assert_eq!(tracker.get_offset(&path), 0);
    }

    #[test]
    fn test_atomic_write() {
        let dir = TempDir::new().unwrap();
        let checkpoint = dir.path().join("checkpoint.json");

        let mut tracker = OffsetTracker::new(&checkpoint).unwrap();
        tracker.set_offset(PathBuf::from("/test"), 42);
        tracker.flush().unwrap();

        // Verify the checkpoint file exists and tmp file does not
        assert!(checkpoint.exists());
        assert!(!checkpoint.with_extension("tmp").exists());

        // Verify the content is valid JSON
        let content = fs::read_to_string(&checkpoint).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed["version"], 1);
    }
}
