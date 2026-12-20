use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::cache::now_ms;
use crate::security::redact_sensitive;

const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Rolling file logger writing redacted log lines to `<data_dir>/logs/latest.log`.
/// Rotates `latest.log` to `latest.<timestamp>.log` once it exceeds 10 MB.
pub struct RollingFileLogger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl RollingFileLogger {
    pub fn open(data_dir: &Path) -> std::io::Result<Self> {
        let logs_dir = data_dir.join("logs");
        fs::create_dir_all(&logs_dir)?;
        Ok(Self {
            path: logs_dir.join("latest.log"),
            lock: Mutex::new(()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_line(&self, level: &str, target: &str, message: &str) {
        let Ok(_guard) = self.lock.lock() else {
            return;
        };
        self.rotate_if_needed();
        let redacted = redact_sensitive(message);
        let ts = now_ms();
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        let _ = writeln!(file, "{ts} [{level}] {target}: {redacted}");
    }

    fn rotate_if_needed(&self) {
        let Ok(meta) = fs::metadata(&self.path) else {
            return;
        };
        if meta.len() < MAX_LOG_FILE_BYTES {
            return;
        }
        let backup = self.path.with_file_name(format!("latest.{}.log", now_ms()));
        let _ = fs::rename(&self.path, backup);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_redacted_lines_to_rolling_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let logger = RollingFileLogger::open(dir.path()).unwrap();
        logger.write_line("info", "test", "Cookie: sid=supersecret");
        let content = fs::read_to_string(logger.path()).unwrap();
        assert!(!content.contains("supersecret"));
        assert!(content.contains("[REDACTED]"));
    }
}
