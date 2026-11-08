//! A tracing writer that appends to a file and rotates it by size.
//!
//! Writes are line-buffered: bytes after the last newline wait in memory until the line is
//! finished, so a rotation never splits a line between `path` and `path.1`. The lock and the file
//! I/O are synchronous on purpose; a tracing writer has no async form, and one short append per
//! log line is cheap.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tracing_subscriber::fmt::MakeWriter;

/// A tracing writer that appends to `path` and rotates to `path.1` once the file passes `max_bytes`.
pub struct LogFile {
    state: Mutex<State>,
}

struct State {
    file: File,
    path: PathBuf,
    max_bytes: u64,
    size: u64,
    /// The unfinished last line, waiting for its newline.
    pending: Vec<u8>,
}

impl State {
    /// Writes whole lines, rotating first if the file is already full.
    fn write_lines(&mut self, lines: &[u8]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        if self.size >= self.max_bytes {
            self.rotate();
        }
        self.file.write_all(lines)?;
        self.size += lines.len() as u64;
        Ok(())
    }

    /// Moves the full file to `path.1` and starts a new one. If anything fails we keep appending
    /// to the old file: a log that grows is better than a log that stops.
    fn rotate(&mut self) {
        let mut rotated = OsString::from(self.path.as_os_str());
        rotated.push(".1");
        if fs::rename(&self.path, &rotated).is_err() {
            return;
        }
        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            self.file = file;
            self.size = 0;
        }
    }
}

impl LogFile {
    /// Opens (creating if needed) the log file for appending.
    pub fn open(path: &Path, max_bytes: u64) -> io::Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            state: Mutex::new(State {
                file,
                path: path.to_path_buf(),
                max_bytes,
                size,
                pending: Vec::new(),
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic in another thread mid-write leaves nothing worse than a short line.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl io::Write for &LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.lock();
        state.pending.extend_from_slice(buf);
        if let Some(end) = state.pending.iter().rposition(|&b| b == b'\n') {
            let rest = state.pending.split_off(end + 1);
            let lines = std::mem::replace(&mut state.pending, rest);
            state.write_lines(&lines)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self.lock();
        if !state.pending.is_empty() {
            let tail = std::mem::take(&mut state.pending);
            state.write_lines(&tail)?;
        }
        state.file.flush()
    }
}

impl Drop for LogFile {
    fn drop(&mut self) {
        // Don't lose a final line that never got its newline.
        let _ = (&*self).flush();
    }
}

impl<'a> MakeWriter<'a> for LogFile {
    type Writer = &'a LogFile;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}
