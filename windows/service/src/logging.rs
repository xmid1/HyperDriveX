//! Bounded in-memory log ring with optional append-only file output.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use hyperdrive_control_api::LogEntry;

const DEFAULT_LOG_CAPACITY: usize = 1000;

/// Thread-safe service logger. Messages must never contain passwords, keys,
/// pairing tokens, or block payloads.
#[derive(Debug)]
pub struct Logger {
    entries: Mutex<VecDeque<LogEntry>>,
    next_seq: AtomicU64,
    capacity: usize,
    file: Option<Mutex<File>>,
}

impl Logger {
    /// Creates a logger retaining up to `capacity` entries in memory and
    /// optionally appending lines to `file_path`.
    #[must_use]
    pub fn new(capacity: usize, file_path: Option<&Path>) -> Self {
        let capacity = capacity.max(1);
        let file = file_path.and_then(|path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
                .map(Mutex::new)
        });
        Self {
            entries: Mutex::new(VecDeque::with_capacity(capacity)),
            next_seq: AtomicU64::new(1),
            capacity,
            file,
        }
    }

    /// Creates a default-capacity logger writing to `file_path`.
    #[must_use]
    pub fn with_file(file_path: &Path) -> Self {
        Self::new(DEFAULT_LOG_CAPACITY, Some(file_path))
    }

    /// Appends an informational entry.
    pub fn info(&self, message: impl Into<String>) {
        self.log("info", message.into());
    }

    /// Appends a warning entry.
    pub fn warn(&self, message: impl Into<String>) {
        self.log("warn", message.into());
    }

    /// Appends an error entry.
    pub fn error(&self, message: impl Into<String>) {
        self.log("error", message.into());
    }

    /// Appends an entry with an explicit level.
    pub fn log(&self, level: &str, message: String) {
        let timestamp_ms = unix_ms();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let entry = LogEntry {
            seq,
            timestamp_ms,
            level: level.to_owned(),
            message: message.replace(['\r', '\n'], " "),
        };
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= self.capacity {
                entries.pop_front();
            }
            entries.push_back(entry.clone());
        }
        if let Some(file) = &self.file {
            if let Ok(mut file) = file.lock() {
                let _ = writeln!(
                    file,
                    "{} {} {} {}",
                    entry.timestamp_ms, entry.seq, entry.level, entry.message
                );
                let _ = file.flush();
            }
        }
    }

    /// Returns up to `limit` most recent entries in chronological order.
    #[must_use]
    pub fn entries(&self, limit: usize) -> Vec<LogEntry> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        let skip = entries.len().saturating_sub(limit);
        entries.iter().skip(skip).cloned().collect()
    }

    /// Returns the number of retained entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    /// Returns true when no entries are retained.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Current Unix timestamp in milliseconds, saturating at `u64::MAX`.
#[must_use]
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn ring_buffer_keeps_most_recent_entries_in_order() {
        let logger = Logger::new(3, None);
        logger.info("one");
        logger.warn("two");
        logger.error("three");
        logger.info("four");
        let entries = logger.entries(10);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].message, "two");
        assert_eq!(entries[2].message, "four");
        assert!(entries.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        let limited = logger.entries(2);
        assert_eq!(limited[0].message, "three");
        assert_eq!(limited[1].message, "four");
    }
}
