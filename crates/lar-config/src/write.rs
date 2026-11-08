//! Writing config files from the web UI (main plan section 5.4: UI-owned vs hand-written files).

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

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
pub fn plugin_file(dir: &Path, domain: &str) -> Result<PluginFile, std::io::Error> {
    let path = plugin_path(dir, domain)?;
    let text = match std::fs::read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(PluginFile::Missing),
        Err(e) => return Err(e),
    };
    // The header is one line, so compare it without its newline (CRLF editors change that).
    Ok(if text.starts_with(UI_HEADER.trim_end().as_bytes()) {
        PluginFile::UiOwned
    } else {
        PluginFile::HandWritten
    })
}

/// The text of a UI-owned plugin file. Each top-level key is written as `key: <compact JSON>`,
/// which is valid YAML. Secret fields are written as `key: !secret <domain>_<key>`.
///
/// Only keys present in `values` are written. Values are JSON, never bare YAML scalars, because
/// the YAML reader turns unquoted `on`, `yes` or `0123` into other types.
pub fn render_ui_plugin_file(
    domain: &str,
    values: &serde_json::Map<String, Value>,
    secret_fields: &[String],
) -> String {
    let mut out = String::from(UI_HEADER);
    for (key, value) in values {
        out.push_str(&render_key(key));
        out.push_str(": ");
        if secret_fields.iter().any(|f| f == key) {
            out.push_str("!secret ");
            out.push_str(domain);
            out.push('_');
            out.push_str(key);
        } else {
            // A `Value` always serializes; the fallback only keeps the file valid.
            out.push_str(&serde_json::to_string(value).unwrap_or_else(|_| "null".to_string()));
        }
        out.push('\n');
    }
    out
}

/// A map key: plain when it is a safe identifier, else a JSON string (also valid YAML).
fn render_key(key: &str) -> String {
    let plain = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !matches!(
            key.to_ascii_lowercase().as_str(),
            "y" | "n" | "yes" | "no" | "on" | "off" | "true" | "false" | "null"
        );
    if plain {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string())
    }
}

/// Sets or replaces `name: <json string>` in secrets.yaml, keeping every other line, comment and
/// blank line. Creates the file with mode 0600 if missing. Atomic (temporary file, then rename).
///
/// Errors name the secret but never contain values.
pub fn set_secrets(dir: &Path, values: &[(String, String)]) -> Result<(), WriteError> {
    let path = dir.join("secrets.yaml");
    let existing = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    for (name, value) in values {
        if !valid_secret_name(name) {
            return Err(WriteError::Invalid(format!(
                "`{name}` is not a valid secret name"
            )));
        }
        let json = serde_json::to_string(value).map_err(|e| WriteError::Invalid(e.to_string()))?;
        let new_line = format!("{name}: {json}");
        let prefix = format!("{name}:");
        let mut found = false;
        for i in 0..lines.len() {
            if !lines[i].starts_with(&prefix) {
                continue;
            }
            if continues(&lines[i], lines.get(i + 1)) {
                return Err(WriteError::Invalid(format!(
                    "secret `{name}` in secrets.yaml spans several lines; edit it by hand"
                )));
            }
            lines[i].clone_from(&new_line);
            found = true;
        }
        if !found {
            lines.push(new_line);
        }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    write_atomic(&path, text.as_bytes(), true)
}

/// Whether the value on `line` carries on past it: a block scalar or an indented continuation.
fn continues(line: &str, next: Option<&String>) -> bool {
    let value = line.split_once(':').map_or("", |(_, v)| v).trim();
    if value.starts_with('|') || value.starts_with('>') {
        return true;
    }
    next.is_some_and(|n| {
        let t = n.trim();
        n.starts_with([' ', '\t']) && !t.is_empty() && !t.starts_with('#')
    })
}

fn valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Atomically replaces `plugins/<domain>.yaml` with `text`.
pub fn write_plugin_file(dir: &Path, domain: &str, text: &str) -> Result<(), WriteError> {
    let path = plugin_path(dir, domain)?;
    write_atomic(&path, text.as_bytes(), false)
}

/// `<dir>/plugins/<domain>.yaml`, refusing domains that could escape the directory.
fn plugin_path(dir: &Path, domain: &str) -> Result<PathBuf, std::io::Error> {
    let ok = !domain.is_empty()
        && domain
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("`{domain}` is not a valid plugin domain"),
        ));
    }
    Ok(dir.join("plugins").join(format!("{domain}.yaml")))
}

/// Writes a temporary file beside `path`, flushes it, then renames it over `path`, so a crash
/// leaves either the old file or the new one.
fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> Result<(), WriteError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let tmp = parent.join(format!(".{name}.tmp{}", std::process::id()));
    let result = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(result?)
}
