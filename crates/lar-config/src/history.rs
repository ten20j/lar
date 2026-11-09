//! The `history:` section of `lar.yaml` (Phase 3 plan section 5.7).
//!
//! F0 wrote the types and defaults; card RU fills in the span parsers and `validate`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};

/// The `history:` section of lar.yaml. Absent = these defaults.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    /// false: no recorder, no charts.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The history database, relative to the config directory.
    #[serde(default = "history_db")]
    pub path: PathBuf,
    /// How long individual readings are kept.
    #[serde(default = "year", deserialize_with = "keep_raw")]
    pub keep_raw: KeepRaw,
    /// Globs of entity ids that are never recorded.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Per-entity rules, keyed by entity id or glob.
    #[serde(default)]
    pub entities: BTreeMap<String, EntityRule>,
    /// How often the recorder writes its buffer.
    #[serde(default = "thirty_s", deserialize_with = "flush_interval")]
    pub flush_interval: Duration,
}

/// One entry of `history.entities`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EntityRule {
    /// Never record this entity.
    pub exclude: Option<bool>,
    /// Overrides the top-level `keep_raw`.
    #[serde(default, deserialize_with = "opt_keep_raw")]
    pub keep_raw: Option<KeepRaw>,
    /// Save at most one reading per interval.
    #[serde(default, deserialize_with = "opt_interval")]
    pub min_interval: Option<Duration>,
    /// Drop a reading closer than this to the last saved one.
    #[serde(default, deserialize_with = "opt_min_change")]
    pub min_change: Option<f64>,
}

/// How long raw readings are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepRaw {
    /// Never deleted.
    Forever,
    /// Deleted by whole hours older than this.
    For(Duration),
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: yes(),
            path: history_db(),
            keep_raw: year(),
            exclude: Vec::new(),
            entities: BTreeMap::new(),
            flush_interval: thirty_s(),
        }
    }
}

fn yes() -> bool {
    true
}

fn history_db() -> PathBuf {
    PathBuf::from("history.db")
}

fn year() -> KeepRaw {
    KeepRaw::For(Duration::from_secs(365 * 24 * 3600))
}

fn thirty_s() -> Duration {
    Duration::from_secs(30)
}

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// A span as written in YAML: text such as `30s`, or a bare integer of seconds.
struct Raw(String);

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Raw;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a span such as 30s")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Raw, E> {
                Ok(Raw(v.to_string()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Raw, E> {
                Ok(Raw(v.to_string()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Raw, E> {
                Ok(Raw(v.to_string()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Raw, E> {
                Ok(Raw(v.to_string()))
            }
        }
        d.deserialize_any(V)
    }
}

/// Parses `<integer><unit>` (s, m, h, d, w) or a bare integer of seconds.
fn parse_span(text: &str) -> Option<Duration> {
    let (digits, unit) = match text.char_indices().last()? {
        (i, c) if c.is_ascii_alphabetic() => (&text[..i], c),
        _ => (text, 's'),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = digits.parse().ok()?;
    let per = match unit {
        's' => 1,
        'm' => 60,
        'h' => HOUR,
        'd' => DAY,
        'w' => 7 * DAY,
        _ => return None,
    };
    n.checked_mul(per).map(Duration::from_secs)
}

fn span<E: de::Error>(text: &str, forever: bool) -> Result<Duration, E> {
    parse_span(text).ok_or_else(|| {
        let or = if forever { " or forever" } else { "" };
        E::custom(format!(
            "expected a number with a unit, such as 30s, 10m, 12h, 365d or 4w{or}, found `{text}`"
        ))
    })
}

fn keep_raw_of<E: de::Error>(raw: &Raw) -> Result<KeepRaw, E> {
    if raw.0 == "forever" {
        return Ok(KeepRaw::Forever);
    }
    let d = span(&raw.0, true)?;
    if d < Duration::from_secs(HOUR) {
        return Err(E::custom(format!(
            "keep_raw must be at least 1h, found `{}`",
            raw.0
        )));
    }
    Ok(KeepRaw::For(d))
}

/// `deserialize_with` for `keep_raw`: a span (`365d`) or `forever`, at least `1h`.
fn keep_raw<'de, D: Deserializer<'de>>(d: D) -> Result<KeepRaw, D::Error> {
    keep_raw_of(&Raw::deserialize(d)?)
}

/// `deserialize_with` for an entity's optional `keep_raw`.
fn opt_keep_raw<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeepRaw>, D::Error> {
    Option::<Raw>::deserialize(d)?
        .map(|r| keep_raw_of(&r))
        .transpose()
}

/// `deserialize_with` for `min_interval`: a span of at most `1d`.
fn opt_interval<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
    Option::<Raw>::deserialize(d)?
        .map(|r| {
            let v = span(&r.0, false)?;
            if v > Duration::from_secs(DAY) {
                return Err(de::Error::custom(format!(
                    "min_interval must be at most 1d, found `{}`",
                    r.0
                )));
            }
            Ok(v)
        })
        .transpose()
}

/// `deserialize_with` for `min_change`: finite and not negative.
fn opt_min_change<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    match Option::<f64>::deserialize(d)? {
        Some(v) if !v.is_finite() || v < 0.0 => Err(de::Error::custom(format!(
            "min_change must be a finite number, not negative, found `{v}`"
        ))),
        other => Ok(other),
    }
}

/// `deserialize_with` for `flush_interval`: a span from `1s` to `10m`.
fn flush_interval<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
    let raw = Raw::deserialize(d)?;
    let v = span(&raw.0, false)?;
    if v < Duration::from_secs(1) || v > Duration::from_secs(600) {
        return Err(de::Error::custom(format!(
            "flush_interval must be from 1s to 10m, found `{}`",
            raw.0
        )));
    }
    Ok(v)
}

/// True for lowercase letters, digits, `_`, `.`, `*` and `?` only.
fn glob_ok(glob: &str) -> bool {
    glob.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '*' | '?'))
}

/// Lists every bad glob in `exclude` and in the `entities` keys; `lar check` prints them.
pub fn validate(config: &HistoryConfig) -> Vec<String> {
    let bad = |place: &str, g: &String| {
        (!glob_ok(g)).then(|| {
            format!(
                "history.{place}: bad pattern `{g}`; use lowercase letters, digits, _ . * and ?"
            )
        })
    };
    let mut out: Vec<String> = config
        .exclude
        .iter()
        .filter_map(|g| bad("exclude", g))
        .collect();
    out.extend(config.entities.keys().filter_map(|g| bad("entities", g)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LarConfig;

    #[test]
    fn defaults() {
        let c = HistoryConfig::default();
        assert!(c.enabled);
        assert_eq!(c.path, PathBuf::from("history.db"));
        assert_eq!(
            c.keep_raw,
            KeepRaw::For(Duration::from_secs(365 * 24 * 3600))
        );
        assert_eq!(c.flush_interval, Duration::from_secs(30));
        assert!(c.exclude.is_empty());
        assert!(c.entities.is_empty());
    }

    #[test]
    fn lar_yaml_without_history_loads_with_defaults() {
        let c: LarConfig = serde_saphyr::from_str("time_zone: America/Los_Angeles\n").unwrap();
        assert_eq!(c.history, HistoryConfig::default());
    }

    #[test]
    fn history_section_parses() {
        let yaml = "history:\n  keep_raw: 30d\n  flush_interval: 10s\n  entities:\n    sensor.a:\n      min_interval: 5m\n      min_change: 0.5\n";
        let c: LarConfig = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(
            c.history.keep_raw,
            KeepRaw::For(Duration::from_secs(30 * 86400))
        );
        assert_eq!(c.history.flush_interval, Duration::from_secs(10));
        assert_eq!(c.history.entities.len(), 1);
    }
}
