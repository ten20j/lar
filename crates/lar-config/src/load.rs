//! The config loader (Phase 1 plan section 5.5). Grown from Phase 0's loader (commit 65d6b4b):
//! it still collects every error instead of stopping at the first, and still resolves `!secret`
//! with a text pre-pass (`secrets.rs`) so that line numbers stay right.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lar_plugin_api::{PluginConfig, Redactor};
use serde::de::DeserializeOwned;
use serde_saphyr::{DefaultMessageFormatter, MessageFormatter};

use crate::model::{
    Automation, Config, ConfigError, ConfigErrors, LarConfig, Script, Step, StepKind,
};
use crate::secrets::{Secrets, find_line};

/// Reads and checks a config directory, collecting every error.
pub fn load(dir: &Path) -> Result<Config, ConfigErrors> {
    let mut errors = Vec::new();
    let secrets = Secrets::load(dir, &mut errors);

    let lar = load_lar(dir, &secrets, &mut errors);
    let plugins = load_plugins(dir, &secrets, &mut errors);
    let automations = load_automations(dir, &secrets, &mut errors);
    let scripts = load_scripts(dir, &secrets, &mut errors);

    match (lar, errors.is_empty()) {
        (Some(lar), true) => Ok(Config {
            dir: dir.to_path_buf(),
            lar,
            plugins,
            automations,
            scripts,
            redact: Redactor::new(secrets.redactions().to_vec()),
        }),
        _ => Err(ConfigErrors(errors)),
    }
}

/// Loads `plugins/<domain>.yaml` with `secrets.yaml` applied.
pub fn load_plugin(dir: &Path, domain: &str) -> Result<PluginConfig, ConfigErrors> {
    let path = plugin_path(dir, domain);
    let mut errors = Vec::new();
    let secrets = Secrets::load(dir, &mut errors);
    let config = check_domain(domain, &path, &mut errors)
        .then(|| read(&path, true, &mut errors))
        .flatten()
        .and_then(|text| plugin_config(&path, &text, &secrets, &mut errors));
    finish(config, errors)
}

/// Validates unsaved plugin text as if it were `plugins/<domain>.yaml`.
pub fn load_plugin_text(
    dir: &Path,
    domain: &str,
    text: &str,
) -> Result<PluginConfig, ConfigErrors> {
    let path = plugin_path(dir, domain);
    let mut errors = Vec::new();
    let secrets = Secrets::load(dir, &mut errors);
    let config = check_domain(domain, &path, &mut errors)
        .then(|| plugin_config(&path, text, &secrets, &mut errors))
        .flatten();
    finish(config, errors)
}

/// Parses one automation file (no secrets).
pub fn load_automation_file(path: &Path) -> Result<Automation, ConfigErrors> {
    let mut errors = Vec::new();
    let secrets = Secrets::default();
    let stem = stem_of(path);
    let auto = read(path, true, &mut errors)
        .and_then(|text| parse_automation(&text, &stem, path, &secrets, None, &mut errors));
    finish(auto, errors)
}

/// Parses one script file (no secrets).
pub fn load_script_file(path: &Path) -> Result<Script, ConfigErrors> {
    let mut errors = Vec::new();
    let secrets = Secrets::default();
    let stem = stem_of(path);
    let script = read(path, true, &mut errors)
        .and_then(|text| parse_script(&text, &stem, path, &secrets, &mut errors));
    finish(script, errors)
}

fn finish<T>(value: Option<T>, errors: Vec<ConfigError>) -> Result<T, ConfigErrors> {
    match value {
        Some(v) if errors.is_empty() => Ok(v),
        _ => Err(ConfigErrors(errors)),
    }
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string()
}

fn plugin_path(dir: &Path, domain: &str) -> PathBuf {
    dir.join("plugins").join(format!("{domain}.yaml"))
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

/// Reads a file; a missing file is an error only when `required`.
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

/// Applies secrets to `text` and parses it, pushing any error. Returns the substituted text too,
/// so later checks can find lines in what was actually parsed.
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
        let msg = secrets.redact(&format!("unknown time zone `{tz}` (expected an IANA name)"));
        errors.push(error(&path, find_line(&text, "time_zone"), msg));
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
                    out.push((stem.to_string(), d.join(entry.file_name())));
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

/// Pushes an error and returns false when `domain` is not a valid plugin/file stem.
fn check_domain(domain: &str, path: &Path, errors: &mut Vec<ConfigError>) -> bool {
    let ok = is_ident(domain);
    if !ok {
        errors.push(error(
            path,
            None,
            format!("plugin file name `{domain}` must match [a-z0-9_]+"),
        ));
    }
    ok
}

/// Applies secrets and checks that the text is YAML; the plugin parses its own fields.
fn plugin_config(
    path: &Path,
    text: &str,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> Option<PluginConfig> {
    let text = secrets.substitute(text, path, errors)?;
    if !text.trim().is_empty()
        && let Err(e) = serde_saphyr::from_str::<serde_json::Value>(&text)
    {
        errors.push(yaml_error(path, &e, secrets.redactions()));
        return None;
    }
    Some(PluginConfig {
        path: path.to_path_buf(),
        text,
        redact: secrets.redactions().to_vec(),
    })
}

fn load_plugins(
    dir: &Path,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> BTreeMap<String, PluginConfig> {
    let mut out = BTreeMap::new();
    for (stem, path) in yaml_files(dir, "plugins", errors) {
        if !check_domain(&stem, &path, errors) {
            continue;
        }
        let Some(text) = read(&path, true, errors) else {
            continue;
        };
        if let Some(config) = plugin_config(&path, &text, secrets, errors) {
            out.insert(stem, config);
        }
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
        if let Some(auto) = parse_automation(&text, &stem, &path, secrets, Some(&mut seen), errors)
        {
            out.push(auto);
        }
    }
    out
}

/// Parses and checks one automation; `None` when it has errors (already pushed). Ids already in
/// `seen` are reported as duplicates.
fn parse_automation(
    text: &str,
    stem: &str,
    path: &Path,
    secrets: &Secrets,
    seen: Option<&mut BTreeSet<String>>,
    errors: &mut Vec<ConfigError>,
) -> Option<Automation> {
    let (a, text) = parse::<Automation>(text, path, secrets, errors)?;
    let before = errors.len();
    let id_line = find_line(&text, "id");
    if let Some(seen) = seen
        && !seen.insert(a.id.clone())
    {
        let msg = secrets.redact(&format!("duplicate automation id `{}`", a.id));
        errors.push(error(path, id_line, msg));
    }
    if !is_ident(&a.id) {
        let msg = secrets.redact(&format!("automation id `{}` must match [a-z0-9_]+", a.id));
        errors.push(error(path, id_line, msg));
    }
    if a.id != stem {
        let msg = secrets.redact(&format!(
            "automation id `{}` must equal the file name `{stem}`",
            a.id
        ));
        errors.push(error(path, id_line, msg));
    }
    if a.triggers.is_empty() {
        errors.push(error(
            path,
            find_line(&text, "triggers"),
            "automation needs at least one trigger",
        ));
    }
    if a.actions.is_empty() {
        errors.push(error(
            path,
            find_line(&text, "actions"),
            "automation needs at least one action",
        ));
    }
    check_actions(&a.actions, path, &text, secrets, errors);
    (errors.len() == before).then_some(a)
}

fn load_scripts(dir: &Path, secrets: &Secrets, errors: &mut Vec<ConfigError>) -> Vec<Script> {
    let mut out = Vec::new();
    for (stem, path) in yaml_files(dir, "scripts", errors) {
        let Some(text) = read(&path, true, errors) else {
            continue;
        };
        if let Some(script) = parse_script(&text, &stem, &path, secrets, errors) {
            out.push(script);
        }
    }
    out
}

/// Parses and checks one script, whose id is the file stem; `None` when it has errors.
/// Stems are unique within a directory, so ids are too.
fn parse_script(
    text: &str,
    stem: &str,
    path: &Path,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) -> Option<Script> {
    let (mut s, text) = parse::<Script>(text, path, secrets, errors)?;
    let before = errors.len();
    if !is_ident(stem) {
        errors.push(error(
            path,
            None,
            format!("script file name `{stem}` must match [a-z0-9_]+"),
        ));
    }
    stem.clone_into(&mut s.id);
    if s.sequence.is_empty() {
        errors.push(error(
            path,
            find_line(&text, "sequence"),
            "script needs at least one step",
        ));
    }
    check_actions(&s.sequence, path, &text, secrets, errors);
    (errors.len() == before).then_some(s)
}

/// Every `action:` anywhere in the steps must look like `domain.name`.
fn check_actions(
    steps: &[Step],
    path: &Path,
    text: &str,
    secrets: &Secrets,
    errors: &mut Vec<ConfigError>,
) {
    for step in steps {
        match &step.kind {
            StepKind::Call { action, .. } => {
                let ok = action
                    .split_once('.')
                    .is_some_and(|(d, n)| is_ident(d) && is_ident(n));
                if !ok {
                    let msg =
                        secrets.redact(&format!("action `{action}` must look like `domain.name`"));
                    errors.push(error(path, action_line(text, action), msg));
                }
            }
            StepKind::Repeat { sequence, .. } => {
                check_actions(sequence, path, text, secrets, errors)
            }
            StepKind::If { then, else_, .. } => {
                check_actions(then, path, text, secrets, errors);
                check_actions(else_, path, text, secrets, errors);
            }
            StepKind::Parallel(branches) => {
                for b in branches {
                    check_actions(b, path, text, secrets, errors);
                }
            }
            StepKind::Delay(_)
            | StepKind::WaitTemplate { .. }
            | StepKind::Stop { .. }
            | StepKind::Condition(_) => {}
        }
    }
}

/// The line of `action: <value>`, or of the first `action:` when the value was rewritten.
fn action_line(text: &str, action: &str) -> Option<usize> {
    text.lines()
        .position(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix("- ").unwrap_or(t).trim_start();
            t.strip_prefix("action:")
                .is_some_and(|r| r.trim().trim_matches(['"', '\'']) == action)
        })
        .map(|i| i + 1)
        .or_else(|| find_line(text, "action"))
}
