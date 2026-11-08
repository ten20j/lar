//! A tracing writer that appends to a file and rotates it by size. Stub: card V fills this in.

use std::io;
use std::path::Path;
use std::sync::Mutex;

use tracing_subscriber::fmt::MakeWriter;

/// A tracing writer that appends to `path` and rotates to `path.1` once the file passes `max_bytes`.
pub struct LogFile {
    #[allow(dead_code)]
    state: Mutex<()>,
}

impl LogFile {
    /// Opens (creating if needed) the log file for appending.
    pub fn open(_path: &Path, _max_bytes: u64) -> io::Result<Self> {
        todo!("card V")
    }
}

impl io::Write for &LogFile {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        todo!("card V")
    }

    fn flush(&mut self) -> io::Result<()> {
        todo!("card V")
    }
}

impl<'a> MakeWriter<'a> for LogFile {
    type Writer = &'a LogFile;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}
