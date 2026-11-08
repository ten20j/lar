//! launchd and systemd service files and the commands that load them. Stub: card V fills this in.

use std::path::{Path, PathBuf};

use crate::{PlatformError, Runner, ServiceSpec};

/// The launchd property list for a user agent that runs `lar serve` and restarts it if it dies.
pub fn launchd_plist(_spec: &ServiceSpec) -> String {
    todo!("card V")
}

/// The systemd user unit for the same job.
pub fn systemd_unit(_spec: &ServiceSpec) -> String {
    todo!("card V")
}

/// Writes the service file under `home`, loads it, and returns the file's path.
pub fn install(
    _spec: &ServiceSpec,
    _home: &Path,
    _runner: &dyn Runner,
) -> Result<PathBuf, PlatformError> {
    todo!("card V")
}

/// Unloads the service and deletes its file.
pub fn uninstall(_home: &Path, _runner: &dyn Runner) -> Result<(), PlatformError> {
    todo!("card V")
}

/// A short human-readable description of whether the service is loaded and running.
pub fn status(_runner: &dyn Runner) -> Result<String, PlatformError> {
    todo!("card V")
}
