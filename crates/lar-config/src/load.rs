//! The config loader. Stubs until card C1; Phase 0's loader is in git history (commit 65d6b4b).

use std::path::Path;

use lar_plugin_api::PluginConfig;
use serde_saphyr::{DefaultMessageFormatter, MessageFormatter};

use crate::model::{Automation, Config, ConfigError, ConfigErrors, Script};

/// Reads and checks a config directory, collecting every error.
pub fn load(_dir: &Path) -> Result<Config, ConfigErrors> {
    todo!("card C1")
}

/// Loads `plugins/<domain>.yaml` with `secrets.yaml` applied.
pub fn load_plugin(_dir: &Path, _domain: &str) -> Result<PluginConfig, ConfigErrors> {
    todo!("card C1")
}

/// Validates unsaved plugin text as if it were `plugins/<domain>.yaml`.
pub fn load_plugin_text(
    _dir: &Path,
    _domain: &str,
    _text: &str,
) -> Result<PluginConfig, ConfigErrors> {
    todo!("card C1")
}

/// Parses one automation file (no secrets).
pub fn load_automation_file(_path: &Path) -> Result<Automation, ConfigErrors> {
    todo!("card C1")
}

/// Parses one script file (no secrets).
pub fn load_script_file(_path: &Path) -> Result<Script, ConfigErrors> {
    todo!("card C1")
}

/// Turns a serde-saphyr error into a `ConfigError` with line and column, scrubbing `redact`.
pub(crate) fn yaml_error(path: &Path, e: &serde_saphyr::Error, redact: &[String]) -> ConfigError {
    let mut message = DefaultMessageFormatter
        .format_message(e.without_snippet())
        .into_owned();
    for v in redact {
        message = message.replace(v.as_str(), "<secret>");
    }
    let loc = e.location();
    ConfigError {
        path: path.to_path_buf(),
        line: loc.as_ref().and_then(|l| usize::try_from(l.line()).ok()),
        column: loc.as_ref().and_then(|l| usize::try_from(l.column()).ok()),
        message,
    }
}
