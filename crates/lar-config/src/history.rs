//! The `history:` section of `lar.yaml` (Phase 3 plan section 5.7).
//!
//! F0 wrote the types and defaults; card RU fills in the span parsers and `validate`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use serde::de::Deserializer;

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

/// `deserialize_with` for `keep_raw`: a span (`365d`) or `forever`, at least `1h`.
#[allow(unused_variables)] // card RU
fn keep_raw<'de, D: Deserializer<'de>>(d: D) -> Result<KeepRaw, D::Error> {
    todo!("card RU")
}

/// `deserialize_with` for an entity's optional `keep_raw`.
#[allow(unused_variables)] // card RU
fn opt_keep_raw<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeepRaw>, D::Error> {
    todo!("card RU")
}

/// `deserialize_with` for `min_interval`: a span of at most `1d`.
#[allow(unused_variables)] // card RU
fn opt_interval<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
    todo!("card RU")
}

/// `deserialize_with` for `min_change`: finite and not negative.
#[allow(unused_variables)] // card RU
fn opt_min_change<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    todo!("card RU")
}

/// `deserialize_with` for `flush_interval`: a span from `1s` to `10m`.
#[allow(unused_variables)] // card RU
fn flush_interval<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
    todo!("card RU")
}

/// Lists every bad glob in `exclude` and in the `entities` keys; `lar check` prints them.
#[allow(unused_variables)] // card RU
pub fn validate(config: &HistoryConfig) -> Vec<String> {
    todo!("card RU")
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
    #[ignore = "until card RU"]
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
