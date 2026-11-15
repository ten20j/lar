//! The configuration structs (Phase 1 plan section 5.5).
//!
//! Types with hand-written `Deserialize` impls (everything that accepts HA's several spellings)
//! get them in `parse.rs`, card C1.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::time::Duration;

use lar_plugin_api::{PluginConfig, Redactor};
use serde::Deserialize;
use serde_json::Value;

use crate::duration;

/// Everything loaded from one config directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The directory the config was read from.
    pub dir: PathBuf,
    /// The contents of `lar.yaml`.
    pub lar: LarConfig,
    /// Plugin files by domain (the file stem); kept as text for the plugin to parse.
    pub plugins: BTreeMap<String, PluginConfig>,
    /// Every automation file, parsed.
    pub automations: Vec<Automation>,
    /// Every script file, parsed.
    pub scripts: Vec<Script>,
    /// Every secret value, for traces and logs.
    pub redact: Redactor,
}

fn thirty_minutes() -> Duration {
    Duration::from_secs(30 * 60)
}

fn ten_minutes() -> Duration {
    Duration::from_secs(10 * 60)
}

/// The contents of `lar.yaml`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LarConfig {
    /// IANA name; None = the system's zone.
    pub time_zone: Option<String>,
    /// Home latitude; the sun trigger needs it.
    pub latitude: Option<f64>,
    /// Home longitude; the sun trigger needs it.
    pub longitude: Option<f64>,
    /// Home elevation in metres.
    pub elevation: Option<f64>,
    /// REST API settings (any listen address is allowed, D7).
    #[serde(default)]
    pub api: ApiConfig,
    /// Persistence settings.
    #[serde(default)]
    pub store: StoreConfig,
    /// How late a missed time trigger may still run after a restart; default 30 minutes.
    #[serde(default = "thirty_minutes", deserialize_with = "duration::fixed")]
    pub catch_up: Duration,
    /// Failure alerts and success reports; absent = none.
    pub monitor: Option<MonitorConfig>,
    /// History recording and charts; absent = the defaults (Phase 3).
    #[serde(default)]
    pub history: crate::history::HistoryConfig,
}

/// The `monitor:` section of `lar.yaml`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MonitorConfig {
    /// Notify actions tried in order until one works, for example `[notify.pushover, notify.ntfy]`.
    pub notify: OneOrMany<String>,
    /// Merged into failure alerts.
    #[serde(default)]
    pub data: serde_json::Map<String, Value>,
    /// Merged into success reports.
    #[serde(default)]
    pub report_data: serde_json::Map<String, Value>,
    /// Report every run (not just failures) through this local date, inclusive.
    pub report_every_run_until: Option<jiff::civil::Date>,
    /// How long a plugin may be down before the monitor alerts; default 10 minutes.
    #[serde(default = "ten_minutes", deserialize_with = "duration::fixed")]
    pub plugin_down_after: Duration,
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

/// One automation file (`Deserialize` in `parse.rs`).
#[derive(Debug, Clone, PartialEq)]
pub struct Automation {
    /// Unique id; equals the file stem.
    pub id: String,
    /// Display name.
    pub alias: Option<String>,
    /// Free-text description.
    pub description: Option<String>,
    /// When to run; the earliest deadline wins.
    pub triggers: Vec<Trigger>,
    /// All must hold for the actions to run.
    pub conditions: Vec<Condition>,
    /// What to do, in order.
    pub actions: Vec<Step>,
    /// What to do if a run is still going when the next is due.
    pub mode: Mode,
    /// With `queued` or `parallel`, how many runs at once.
    pub max: Option<u32>,
}

/// One script file (`Deserialize` in `parse.rs`); the file stem is its id.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// The file stem.
    pub id: String,
    /// Display name.
    pub alias: Option<String>,
    /// Free-text description.
    pub description: Option<String>,
    /// Declared inputs.
    pub fields: BTreeMap<String, Field>,
    /// What to do, in order.
    pub sequence: Vec<Step>,
    /// What to do if a run is requested while one is going.
    pub mode: Mode,
    /// With `queued` or `parallel`, how many runs at once.
    pub max: Option<u32>,
}

/// A script input. `selector`, `name` and `example` are accepted and ignored.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Free-text description.
    pub description: Option<String>,
    /// Whether callers must supply it.
    pub required: bool,
    /// Used when the caller omits it.
    pub default: Option<Value>,
}

/// What happens when a run is requested while another is still going.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Skip the new run.
    #[default]
    Single,
    /// Cancel the running one and start the new one.
    Restart,
    /// Wait for the running one, then run.
    Queued,
    /// Run side by side.
    Parallel,
}

/// A duration written as `HH:MM:SS`, seconds, a map, or a template (`Deserialize` in `parse.rs`).
#[derive(Debug, Clone, PartialEq)]
pub enum DurationSpec {
    /// A fixed length.
    Fixed(Duration),
    /// Rendered when used.
    Template(String),
}

/// Fields shared by every trigger.
#[derive(Debug, Clone, PartialEq)]
pub struct Common {
    /// The trigger's optional id, shown in traces.
    pub id: Option<String>,
    /// False = the trigger is ignored.
    pub enabled: bool,
}

/// When an automation runs (`Deserialize` in `parse.rs`).
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// At local times, on the listed weekdays (empty = every day).
    Time {
        /// `H:MM`, `HH:MM`, `HH:MM:SS` or an entity id.
        at: Vec<String>,
        /// `mon` ... `sun`; empty = every day.
        weekday: Vec<String>,
        /// Shared fields.
        common: Common,
    },
    /// An entity's state (or attribute) changed.
    State {
        /// Entities to watch.
        entity_id: Vec<String>,
        /// Watch this attribute instead of the state.
        attribute: Option<String>,
        /// Previous values; `None` inside the list is YAML `~`.
        from: Option<Vec<Option<String>>>,
        /// New values; `to: ~` is `Some(vec![None])`.
        to: Option<Vec<Option<String>>>,
        /// Previous values that do not fire.
        not_from: Vec<String>,
        /// New values that do not fire.
        not_to: Vec<String>,
        /// How long the new value must hold.
        for_: Option<DurationSpec>,
        /// Shared fields.
        common: Common,
    },
    /// A number crossed a threshold.
    NumericState {
        /// Entities to watch.
        entity_id: Vec<String>,
        /// Watch this attribute instead of the state.
        attribute: Option<String>,
        /// Template that yields the number.
        value_template: Option<String>,
        /// Fires when the value rises above this.
        above: Option<f64>,
        /// Fires when the value falls below this.
        below: Option<f64>,
        /// How long it must hold.
        for_: Option<DurationSpec>,
        /// Shared fields.
        common: Common,
    },
    /// Sunrise or sunset, with an offset.
    Sun {
        /// Which event.
        event: SunEvent,
        /// Added to the event time (may be negative).
        offset: jiff::SignedDuration,
        /// Shared fields.
        common: Common,
    },
    /// Once, when the runner starts (`trigger: homeassistant` or `lar`, `event: start`).
    Start {
        /// Shared fields.
        common: Common,
    },
}

/// Which sun event a trigger follows.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SunEvent {
    /// The sun rises.
    Sunrise,
    /// The sun sets.
    Sunset,
}

/// A test that must hold (`Deserialize` in `parse.rs`).
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// An entity is in one of the states.
    State {
        /// Entities to test; all must match.
        entity_id: Vec<String>,
        /// Accepted states.
        state: Vec<String>,
        /// Test this attribute instead of the state.
        attribute: Option<String>,
        /// How long it must have held.
        for_: Option<DurationSpec>,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// A number is within bounds.
    NumericState {
        /// Entities to test.
        entity_id: Vec<String>,
        /// Test this attribute instead of the state.
        attribute: Option<String>,
        /// Template that yields the number.
        value_template: Option<String>,
        /// Must be above this.
        above: Option<f64>,
        /// Must be below this.
        below: Option<f64>,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// A template renders true; a bare string such as `"{{ … }}"` is shorthand for this.
    Template {
        /// The template.
        value_template: String,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// The local time is in a window, on given weekdays.
    Time {
        /// Window start.
        after: Option<String>,
        /// Window end.
        before: Option<String>,
        /// Allowed weekdays; empty = any.
        weekday: Vec<String>,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// All hold.
    And {
        /// The nested conditions.
        conditions: Vec<Condition>,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// At least one holds.
    Or {
        /// The nested conditions.
        conditions: Vec<Condition>,
        /// False = the condition counts as true.
        enabled: bool,
    },
    /// None holds.
    Not {
        /// The nested conditions.
        conditions: Vec<Condition>,
        /// False = the condition counts as true.
        enabled: bool,
    },
}

/// One step of an automation or script (`Deserialize` in `parse.rs`).
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Display name.
    pub alias: Option<String>,
    /// False = skipped.
    pub enabled: bool,
    /// An error in this step does not end the run.
    pub continue_on_error: bool,
    /// What the step does.
    pub kind: StepKind,
}

/// What a step does.
#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    /// Calls an action or script.
    Call {
        /// `domain.name`, or `script.<id>`.
        action: String,
        /// Target entity ids.
        target: Vec<String>,
        /// Arguments; strings are templates.
        data: serde_json::Map<String, Value>,
        /// Stores the action's response under this name.
        response_variable: Option<String>,
    },
    /// Waits a fixed time.
    Delay(DurationSpec),
    /// Waits until a template renders true.
    WaitTemplate {
        /// The template.
        template: String,
        /// Gives up after this long.
        timeout: Option<DurationSpec>,
        /// On timeout, carry on (default true, as in HA).
        continue_on_timeout: bool,
    },
    /// Repeats a sequence.
    Repeat {
        /// A number or a template, as a string.
        count: Option<String>,
        /// Keep going while these hold.
        while_: Vec<Condition>,
        /// Stop once these hold.
        until: Vec<Condition>,
        /// The body.
        sequence: Vec<Step>,
    },
    /// Branches on conditions.
    If {
        /// The test.
        conditions: Vec<Condition>,
        /// Runs when true.
        then: Vec<Step>,
        /// Runs when false.
        else_: Vec<Step>,
    },
    /// Runs branches side by side; each is one step or a `sequence:` of steps.
    Parallel(Vec<Vec<Step>>),
    /// Ends the run.
    Stop {
        /// Shown in the run's outcome.
        reason: String,
        /// True = the run counts as failed.
        error: bool,
    },
    /// Ends the run quietly if false.
    Condition(Condition),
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
        assert_eq!(c.catch_up, Duration::from_secs(1800));
        assert!(c.monitor.is_none());
    }

    #[test]
    fn monitor_parses_with_defaults() {
        let c: LarConfig = serde_saphyr::from_str(
            "monitor:\n  notify: notify.pushover\n  report_every_run_until: 2026-11-20\n",
        )
        .unwrap();
        let m = c.monitor.unwrap();
        assert_eq!(m.notify.into_vec(), vec!["notify.pushover"]);
        assert_eq!(m.plugin_down_after, Duration::from_secs(600));
        assert_eq!(
            m.report_every_run_until,
            Some(jiff::civil::date(2026, 11, 20))
        );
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
        let Trigger::Time { at, weekday, .. } = &a.triggers[0] else {
            panic!("not a time trigger");
        };
        assert_eq!(at, &["00:00:00"]);
        assert_eq!(weekday, &["mon", "tue"]);
        let StepKind::Call { data, .. } = &a.actions[0].kind else {
            panic!("not a call");
        };
        assert_eq!(data["message"], "hi {{ now() }}");
    }
}
