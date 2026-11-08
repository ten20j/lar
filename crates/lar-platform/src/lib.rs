//! OS integration: background-service files for launchd and systemd, and a rotating log file
//! (Phase 1 plan section 5.9). F0b fixed the types and signatures; card V writes the bodies.

pub mod logfile;
pub mod service;

use std::path::PathBuf;

pub use logfile::LogFile;
pub use service::{install, launchd_plist, status, systemd_unit, uninstall};

/// One place to change when the product name is decided (main plan section 12).
pub const SERVICE_LABEL: &str = "dev.lar.hub";

/// What the service files need to know about this installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSpec {
    /// The absolute path of the `lar` binary.
    pub exe: PathBuf,
    /// The config directory passed to `lar serve --config`.
    pub config_dir: PathBuf,
    /// Where `lar serve --log-file` writes.
    pub log_file: PathBuf,
}

/// Runs an external program, so tests can fake `launchctl` and `systemctl`.
pub trait Runner {
    /// Runs `program` with `args` and returns its exit code and combined output.
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<(i32, String)>;
}

/// Why a service operation failed.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    /// Reading or writing a file, or starting a program, failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A service command exited with a non-zero code.
    #[error("{command} failed ({code}): {output}")]
    Command {
        /// The command line, for example `launchctl bootstrap`.
        command: String,
        /// Its exit code.
        code: i32,
        /// What it printed.
        output: String,
    },
    /// This operating system has no supported service manager.
    #[error("background services are not supported on this operating system")]
    Unsupported,
}
