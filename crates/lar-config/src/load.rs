//! The config loader (Phase 0 plan section 5.6, card C).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lar_plugin_api::PluginConfig;
use serde::de::DeserializeOwned;
use serde_saphyr::{DefaultMessageFormatter, MessageFormatter};

use crate::model::{Automation, Config, ConfigError, ConfigErrors, LarConfig};
use crate::secrets::{Secrets, find_line};

/// Keys Phase 0 allows inside a trigger.
const TRIGGER_KEYS: [&str; 3] = ["trigger", "at", "weekday"];

/// Reads and checks a config directory, collecting every error.
pub fn load(dir: &Path) -> Result<Config, ConfigErrors> {
    let mut errors = Vec::new();
    let secrets = Secrets::load(dir, &mut errors);

    let lar = load_lar(dir, &secrets, &mut errors);
    let plugins = load_plugins(dir, &secrets, &mut errors);
    let automations = load_automations(dir, &secrets, &mut errors);

    match (lar, errors.is_empty()) {
        (Some(lar), true) => Ok(Config {
            dir: dir.to_path_buf(),
            lar,
            plugins,
            automations,
        }),
        _ => Err(ConfigErrors(errors)),
    }
}

fn error(path: &Path, line: Option<usize>, message: impl Into<String>) -> ConfigError {
    ConfigError {
        path: path.to_path_buf(),
        line,
        column: None,
        message: message.into(),
    }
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

/// Reads a file; a missing file is `Ok(None)` only when `required` is false.
fn read(path: &Path, required: bool, errors: &mut Vec<ConfigError>) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if required {
                errors.push(error(path, None, "file not found (it is required)"));
            }
            None
        }
        Err(e) => {
            errors.push(error(path, None, format!("cannot read file: {e}")));
            None
        }
    }
}

/// Reads `text` with secrets applied and parses it, pushing any error.
fn parse<T: DeserializeOwned>(
    text: &str,
    path: &Path,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> Option<(T, String)> {
    let text = secrets.substitute(text, path, errors)?;
    match serde_saphyr::from_str::<T>(&text) {
        Ok(v) => Some((v, text)),
        Err(e) => {
            errors.push(yaml_error(path, &e, secrets.redactions()));
            None
        }
    }
}

fn load_lar(dir: &Path, secrets: &Secrets, errors: &mut Vec<ConfigError>) -> Option<LarConfig> {
    let path = dir.join("lar.yaml");
    let text = read(&path, true, errors)?;
    let (lar, text) = parse::<LarConfig>(&text, &path, secrets, errors)?;
    if let Some(tz) = &lar.time_zone
        && jiff::tz::TimeZone::get(tz).is_err()
    {
        {
            let msg = secrets.redact(&format!("unknown time zone `{tz}` (expected an IANA name)"));
            errors.push(error(&path, find_line(&text, "time_zone"), msg));
        }
    }
    Some(lar)
}

/// Lists `*.yaml` files in `dir/sub` sorted by name; a missing directory means none.
fn yaml_files(dir: &Path, sub: &str, errors: &mut Vec<ConfigError>) -> Vec<(String, PathBuf)> {
    let d = dir.join(sub);
    let entries = match std::fs::read_dir(&d) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            errors.push(error(&d, None, format!("cannot read directory: {e}")));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let p = entry.path();
                if p.extension().is_some_and(|x| x == "yaml")
                    && p.is_file()
                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                {
                    out.push((stem.to_string(), dir.join(sub).join(entry.file_name())));
                }
            }
            Err(e) => errors.push(error(&d, None, format!("cannot read directory: {e}"))),
        }
    }
    out.sort();
    out
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn load_plugins(
    dir: &Path,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> std::collections::BTreeMap<String, PluginConfig> {
    let mut out = std::collections::BTreeMap::new();
    for (stem, path) in yaml_files(dir, "plugins", errors) {
        if !is_ident(&stem) {
            errors.push(error(
                &path,
                None,
                format!("plugin file name `{stem}` must match [a-z0-9_]+"),
            ));
            continue;
        }
        let Some(text) = read(&path, true, errors) else {
            continue;
        };
        // The plugin parses its own file; secrets are applied here so it sees real values.
        let Some(text) = secrets.substitute(&text, &path, errors) else {
            continue;
        };
        out.insert(
            stem,
            PluginConfig {
                path,
                text,
                redact: secrets.redactions().to_vec(),
            },
        );
    }
    out
}

fn load_automations(
    dir: &Path,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> Vec<Automation> {
    let mut out: Vec<Automation> = Vec::new();
    let mut seen = BTreeSet::new();
    for (stem, path) in yaml_files(dir, "automations", errors) {
        let Some(text) = read(&path, true, errors) else {
            continue;
        };
        let Some((auto, text)) = parse::<Automation>(&text, &path, secrets, errors) else {
            continue;
        };
        let before = errors.len();
        check_automation(&auto, &stem, &path, &text, secrets, errors);
        if !seen.insert(auto.id.clone()) {
            errors.push(error(
                &path,
                find_line(&text, "id"),
                format!("duplicate automation id `{}`", auto.id),
            ));
        }
        if errors.len() == before {
            out.push(auto);
        }
    }
    out
}

fn check_automation(
    a: &Automation,
    stem: &str,
    path: &Path,
    text: &str,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) {
    let id_line = find_line(text, "id");
    if !is_ident(&a.id) {
        errors.push(error(
            path,
            id_line,
            format!("automation id `{}` must match [a-z0-9_]+", a.id),
        ));
    }
    if a.id != stem {
        errors.push(error(
            path,
            id_line,
            format!("automation id `{}` must equal the file name `{stem}`", a.id),
        ));
    }
    if a.triggers.is_empty() {
        errors.push(error(
            path,
            find_line(text, "triggers"),
            "automation needs at least one trigger",
        ));
    }
    if a.actions.is_empty() {
        errors.push(error(
            path,
            find_line(text, "actions"),
            "automation needs at least one action",
        ));
    }
    for step in &a.actions {
        let ok = step
            .action
            .split_once('.')
            .is_some_and(|(d, n)| is_ident(d) && is_ident(n));
        if !ok {
            let msg = secrets.redact(&format!(
                "action `{}` must look like `domain.name`",
                step.action
            ));
            errors.push(error(path, find_line(text, "action"), msg));
        }
    }
    check_trigger_keys(path, text, errors);
}

/// `Trigger` is internally tagged, so serde cannot apply `deny_unknown_fields` to it; check the
/// keys on a generic value instead.
fn check_trigger_keys(path: &Path, text: &str, errors: &mut Vec<ConfigError>) {
    let Ok(v) = serde_saphyr::from_str::<serde_json::Value>(text) else {
        return;
    };
    let Some(triggers) = v.get("triggers").and_then(|t| t.as_array()) else {
        return;
    };
    for t in triggers {
        let Some(map) = t.as_object() else { continue };
        for key in map.keys().filter(|k| !TRIGGER_KEYS.contains(&k.as_str())) {
            errors.push(error(
                path,
                find_line(text, key),
                format!(
                    "unknown field `{key}` in trigger (expected one of: {})",
                    TRIGGER_KEYS.join(", ")
                ),
            ));
        }
    }
}
