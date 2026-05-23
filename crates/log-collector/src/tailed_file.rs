use anyhow::{Context, Result};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

/// Manages reading new lines from a single log file.
///
/// TailedFile opens the file, seeks to a saved offset, and reads
/// any new lines that have been appended since the last read.
/// It also detects two forms of log rotation:
///
/// 1. **Truncation**: The file size shrinks below our offset.
///    This happens when a log rotator truncates the file in place.
///    We reset to the beginning.
///
/// 2. **Rename/recreate**: The inode changes (the server renamed
///    the old file and created a new one at the same path).
///    We reopen the file from the beginning.
///
/// In both cases, the goal is to never miss lines and never
/// get stuck reading a stale file.
pub struct TailedFile {
    /// The path we're watching (stays constant even across rotation)
    path: PathBuf,

    /// Current reader positioned at our read offset
    reader: Option<BufReader<File>>,

    /// How many bytes we've read so far
    offset: u64,

    /// Inode of the file we currently have open (Linux/macOS).
    /// Used to detect rename-based rotation.
    #[cfg(unix)]
    inode: Option<u64>,
}

impl TailedFile {
    /// Open a file for tailing, seeking to the given offset.
    /// If the file doesn't exist yet, returns a TailedFile that
    /// will try to open it on the next read attempt.
    pub fn open(path: impl Into<PathBuf>, offset: u64) -> Result<Self> {
        let path = path.into();
        let mut tailed = Self {
            path,
            reader: None,
            offset,
            #[cfg(unix)]
            inode: None,
        };

        // Try to open; if the file doesn't exist yet, that's OK —
        // the watcher will notify us when it appears.
        if tailed.path.exists() {
            tailed.open_file()?;
        } else {
            info!(path = %tailed.path.display(), "File does not exist yet, will watch for creation");
        }

        Ok(tailed)
    }

    /// Read all new lines from the file since our last read.
    /// Returns the lines and updates the internal offset.
    ///
    /// This is the core "tail" operation. It handles three cases:
    /// - File has new data: read and return lines
    /// - File was rotated: detect, reopen, read from beginning
    /// - File doesn't exist: return empty (it may appear later)
    pub fn read_new_lines(&mut self) -> Result<Vec<String>> {
        // If we don't have the file open, try to open it
        if self.reader.is_none() {
            if self.path.exists() {
                self.open_file()?;
            } else {
                return Ok(Vec::new());
            }
        }

        // Check for rotation before reading
        if self.check_rotation()? {
            info!(path = %self.path.display(), "Log rotation detected, reopening");
            self.offset = 0;
            self.open_file()?;
        }

        self.read_lines()
    }

    /// Get the current byte offset.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Get the file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Open (or reopen) the file and seek to the current offset.
    fn open_file(&mut self) -> Result<()> {
        let file = File::open(&self.path)
            .with_context(|| format!("Failed to open {}", self.path.display()))?;

        // Record the inode so we can detect rename-based rotation
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = file.metadata()?;
            self.inode = Some(metadata.ino());
        }

        let metadata = file.metadata()?;
        let file_size = metadata.len();

        // If our offset is beyond the file size, the file was truncated
        let seek_to = if self.offset > file_size {
            warn!(
                path = %self.path.display(),
                saved_offset = self.offset,
                file_size,
                "Offset exceeds file size (truncation detected), resetting to start"
            );
            self.offset = 0;
            0
        } else {
            self.offset
        };

        let mut reader = BufReader::new(file);
        reader.seek(SeekFrom::Start(seek_to))?;
        self.reader = Some(reader);

        info!(
            path = %self.path.display(),
            offset = seek_to,
            file_size,
            "File opened for tailing"
        );

        Ok(())
    }

    /// Check whether the file has been rotated since we opened it.
    ///
    /// Two rotation strategies to detect:
    /// 1. Truncation: file size < our offset
    /// 2. Rename: the inode at our path has changed
    fn check_rotation(&self) -> Result<bool> {
        let metadata = match fs::metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // File was removed — it might reappear after rotation
                debug!(path = %self.path.display(), "File not found during rotation check");
                return Ok(false);
            }
            Err(e) => return Err(e.into()),
        };

        // Check truncation
        if metadata.len() < self.offset {
            return Ok(true);
        }

        // Check inode change (rename-based rotation)
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Some(old_inode) = self.inode {
                if metadata.ino() != old_inode {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    /// Read available lines from the current reader position.
    fn read_lines(&mut self) -> Result<Vec<String>> {
        let reader = match self.reader.as_mut() {
            Some(r) => r,
            None => return Ok(Vec::new()),
        };

        let mut lines = Vec::new();
        let mut line_buf = String::new();

        loop {
            line_buf.clear();
            let bytes_read = reader
                .read_line(&mut line_buf)
                .with_context(|| format!("Failed to read from {}", self.path.display()))?;

            if bytes_read == 0 {
                // No more data available right now
                break;
            }

            self.offset += bytes_read as u64;

            // Only emit complete lines (ending with \n).
            // If a line doesn't end with \n, it means the writer
            // hasn't finished writing it yet — rewind and wait.
            if !line_buf.ends_with('\n') {
                self.offset -= bytes_read as u64;
                // Seek back so we re-read this partial line next time
                if let Some(ref mut r) = self.reader {
                    r.seek(SeekFrom::Start(self.offset))?;
                }
                break;
            }

            // Trim the trailing newline
            let line = line_buf.trim_end_matches('\n').trim_end_matches('\r');
            if !line.is_empty() {
                lines.push(line.to_string());
            }
        }

        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn test_tail_new_file() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");

        // Write some lines
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "line 1").unwrap();
            writeln!(f, "line 2").unwrap();
            writeln!(f, "line 3").unwrap();
        }

        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let lines = tailed.read_new_lines().unwrap();

        assert_eq!(lines, vec!["line 1", "line 2", "line 3"]);
        assert!(tailed.offset() > 0);
    }

    #[test]
    fn test_tail_from_offset() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");

        // Write initial content
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "line 1").unwrap();
            writeln!(f, "line 2").unwrap();
        }

        // Read everything
        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let lines = tailed.read_new_lines().unwrap();
        assert_eq!(lines.len(), 2);
        let saved_offset = tailed.offset();

        // Append more lines
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&log_path)
                .unwrap();
            writeln!(f, "line 3").unwrap();
            writeln!(f, "line 4").unwrap();
        }

        // Resume from saved offset — should only get the new lines
        let mut tailed2 = TailedFile::open(&log_path, saved_offset).unwrap();
        let lines = tailed2.read_new_lines().unwrap();
        assert_eq!(lines, vec!["line 3", "line 4"]);
    }

    #[test]
    fn test_truncation_detection() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");

        // Write some content
        {
            let mut f = File::create(&log_path).unwrap();
            for i in 0..100 {
                writeln!(f, "line {i}").unwrap();
            }
        }

        // Read everything and record a large offset
        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let _ = tailed.read_new_lines().unwrap();
        let big_offset = tailed.offset();
        assert!(big_offset > 0);

        // Truncate the file (simulating log rotation)
        {
            let mut f = File::create(&log_path).unwrap(); // create truncates
            writeln!(f, "new line 1").unwrap();
            writeln!(f, "new line 2").unwrap();
        }

        // Open with the old (now too-large) offset
        let mut tailed2 = TailedFile::open(&log_path, big_offset).unwrap();
        let lines = tailed2.read_new_lines().unwrap();

        // Should detect truncation, reset to 0, and read the new content
        assert_eq!(lines, vec!["new line 1", "new line 2"]);
    }

    #[test]
    fn test_partial_line_handling() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");

        // Write a complete line and a partial line (no trailing newline)
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "complete line").unwrap();
            write!(f, "partial li").unwrap(); // no newline
        }

        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let lines = tailed.read_new_lines().unwrap();

        // Should only return the complete line
        assert_eq!(lines, vec!["complete line"]);

        // Now complete the partial line
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&log_path)
                .unwrap();
            writeln!(f, "ne").unwrap(); // completes "partial line"
        }

        let lines = tailed.read_new_lines().unwrap();
        assert_eq!(lines, vec!["partial line"]);
    }

    #[test]
    fn test_nonexistent_file() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("does_not_exist.log");

        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let lines = tailed.read_new_lines().unwrap();

        // Should return empty, not error
        assert!(lines.is_empty());
    }

    #[test]
    fn test_empty_lines_skipped() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("test.log");

        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "line 1").unwrap();
            writeln!(f).unwrap(); // empty line
            writeln!(f, "line 3").unwrap();
        }

        let mut tailed = TailedFile::open(&log_path, 0).unwrap();
        let lines = tailed.read_new_lines().unwrap();

        assert_eq!(lines, vec!["line 1", "line 3"]);
    }
}
