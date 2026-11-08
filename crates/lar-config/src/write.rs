//! Writing config files from the web UI. Stubs until card C2.

use std::path::Path;

use serde_json::Value;

/// Who owns a plugin's config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginFile {
    /// No file yet.
    Missing,
    /// Starts with [`UI_HEADER`]; the UI may rewrite it.
    UiOwned,
    /// Written by hand; the UI must not touch it.
    HandWritten,
}

/// Why a config write failed.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// The file system refused.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The request was not valid.
    #[error("{0}")]
    Invalid(String),
}

/// The first line of every UI-owned plugin file.
pub const UI_HEADER: &str = "# Managed by Lar's web UI. Edit here if you like, but the UI rewrites this file and drops comments.\n";

/// Whether `plugins/<domain>.yaml` is missing, UI-owned or hand-written.
pub fn plugin_file(_dir: &Path, _domain: &str) -> Result<PluginFile, std::io::Error> {
    todo!("card C2")
}

/// The text of a UI-owned plugin file. Each top-level key is written as `key: <compact JSON>`,
/// which is valid YAML. Secret fields are written as `key: !secret <domain>_<key>`.
pub fn render_ui_plugin_file(
    _domain: &str,
    _values: &serde_json::Map<String, Value>,
    _secret_fields: &[String],
) -> String {
    todo!("card C2")
}

/// Sets or replaces `name: <json string>` in secrets.yaml, keeping every other line, comment and
/// blank line. Creates the file with mode 0600 if missing. Atomic (temporary file, then rename).
pub fn set_secrets(_dir: &Path, _values: &[(String, String)]) -> Result<(), WriteError> {
    todo!("card C2")
}

/// Atomically replaces `plugins/<domain>.yaml` with `text`.
pub fn write_plugin_file(_dir: &Path, _domain: &str, _text: &str) -> Result<(), WriteError> {
    todo!("card C2")
}
