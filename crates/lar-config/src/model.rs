//! The configuration structs (Phase 0 plan section 5.6).

use std::collections::BTreeMap;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;

use lar_plugin_api::PluginConfig;
use serde::Deserialize;

/// Everything loaded from one config directory.
#[derive(Debug, Clone)]
pub struct Config {
    /// The directory the config was read from.
    pub dir: PathBuf,
    /// The contents of `lar.yaml`.
    pub lar: LarConfig,
    /// Plugin files by domain (the file stem); kept as text for the plugin to parse.
    pub plugins: BTreeMap<String, PluginConfig>,
    /// Every automation file, parsed.
    pub automations: Vec<Automation>,
}

/// The contents of `lar.yaml`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LarConfig {
    /// IANA name; None = the system's zone.
    pub time_zone: Option<String>,
    /// REST API settings.
    #[serde(default)]
    pub api: ApiConfig,
    /// Persistence settings.
    #[serde(default)]
    pub store: StoreConfig,
}

/// REST API settings.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ApiConfig {
    /// Address to listen on; default 127.0.0.1:8124.
    pub listen: SocketAddr,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8124)),
        }
    }
}

/// Persistence settings.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StoreConfig {
    /// Database file; default "lar.db", relative to the config dir.
    pub path: PathBuf,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            path: PathBuf::from("lar.db"),
        }
    }
}

/// HA's current automation syntax (`triggers:` / `trigger:`, `actions:` / `action:`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Automation {
    /// Unique id; equals the file stem.
    pub id: String,
    /// Display name.
    pub alias: Option<String>,
    /// Free-text description.
    pub description: Option<String>,
    /// When to run; the earliest deadline wins.
    pub triggers: Vec<Trigger>,
    /// What to do, in order.
    pub actions: Vec<ActionStep>,
    /// What to do if a run is still going when the next is due.
    #[serde(default)]
    pub mode: Mode,
}

/// When an automation runs.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "trigger", rename_all = "snake_case")]
pub enum Trigger {
    /// Every day (or on the listed weekdays) at a local time.
    Time {
        /// `H:MM`, `HH:MM` or `HH:MM:SS`.
        at: String,
        /// `mon` ... `sun`; empty = every day.
        #[serde(default)]
        weekday: OneOrMany<String>,
    },
}

/// One step of an automation.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ActionStep {
    /// "notify.ntfy"
    pub action: String,
    /// Entities the action targets.
    #[serde(default)]
    pub target: Option<Target>,
    /// Arguments; strings are templates.
    #[serde(default)]
    pub data: serde_json::Map<String, serde_json::Value>,
}

/// The entities an action step targets.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// One entity id or a list.
    pub entity_id: OneOrMany<String>,
}

/// What happens when a run is due while another is still going.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Skip the new run.
    #[default]
    Single,
}

/// A value written as either one item or a list, as HA allows.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    /// A single item.
    One(T),
    /// A list of items.
    Many(Vec<T>),
}

impl<T> OneOrMany<T> {
    /// Flattens to a `Vec`.
    pub fn into_vec(self) -> Vec<T> {
        match self {
            OneOrMany::One(x) => vec![x],
            OneOrMany::Many(v) => v,
        }
    }
}

impl<T> Default for OneOrMany<T> {
    fn default() -> Self {
        OneOrMany::Many(Vec::new())
    }
}

/// One problem found in the config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The file with the problem.
    pub path: PathBuf,
    /// 1-based line, when known.
    pub line: Option<usize>,
    /// 1-based column, when known.
    pub column: Option<usize>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ConfigError {
    /// "path:line:column: message" (line/column omitted when unknown).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, ":{l}:{c}")?,
            (Some(l), None) => write!(f, ":{l}")?,
            _ => {}
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Every problem found; the loader reports them all at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigErrors(pub Vec<ConfigError>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_or_many() {
        assert_eq!(OneOrMany::One(1).into_vec(), vec![1]);
        assert_eq!(OneOrMany::Many(vec![1, 2]).into_vec(), vec![1, 2]);
        assert!(OneOrMany::<u8>::default().into_vec().is_empty());
    }

    #[test]
    fn config_error_display() {
        let mut e = ConfigError {
            path: "automations/x.yaml".into(),
            line: Some(3),
            column: Some(5),
            message: "bad".into(),
        };
        assert_eq!(e.to_string(), "automations/x.yaml:3:5: bad");
        e.line = None;
        e.column = None;
        assert_eq!(e.to_string(), "automations/x.yaml: bad");
        let both = ConfigErrors(vec![e.clone(), e]);
        assert_eq!(both.to_string().lines().count(), 2);
    }

    #[test]
    fn defaults() {
        let c: LarConfig = serde_saphyr::from_str("time_zone: America/Los_Angeles\n").unwrap();
        assert_eq!(c.api.listen.to_string(), "127.0.0.1:8124");
        assert_eq!(c.store.path, PathBuf::from("lar.db"));
    }

    #[test]
    fn automation_parses() {
        let yaml = r#"
id: spike_tick
alias: Phase 0 midnight tick
triggers:
  - trigger: time
    at: "00:00:00"
    weekday: [mon, tue]
actions:
  - action: notify.ntfy
    target:
      entity_id: sensor.x
    data:
      message: "hi {{ now() }}"
"#;
        let a: Automation = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(a.mode, Mode::Single);
        let Trigger::Time { at, weekday } = &a.triggers[0];
        assert_eq!(at, "00:00:00");
        assert_eq!(weekday.clone().into_vec(), vec!["mon", "tue"]);
        assert_eq!(a.actions[0].data["message"], "hi {{ now() }}");
    }
}
