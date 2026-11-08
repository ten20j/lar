//! Plain data types shared by core, plugins and the config loader.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_saphyr::{DefaultMessageFormatter, MessageFormatter};

use crate::runs::RunRecord;

/// Free-form key/value attributes attached to a state.
pub type Attributes = serde_json::Map<String, serde_json::Value>;

/// The longest state string, counted in characters as Home Assistant does.
pub const MAX_STATE_LEN: usize = 255;
/// The state of an entity whose source cannot be reached.
pub const UNAVAILABLE: &str = "unavailable";
/// The state of an entity that has never reported.
pub const UNKNOWN: &str = "unknown";

/// The string given to [`EntityId::new`] was not a valid `domain.object_id`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid entity id {0:?}: expected `domain.object_id` in lowercase ASCII letters, digits and '_'"
)]
pub struct InvalidEntityId(pub String);

/// "domain.object_id"; each part non-empty, lowercase ASCII letters, digits and '_'.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntityId(String);

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl EntityId {
    /// Validates and wraps `s`.
    pub fn new(s: impl Into<String>) -> Result<Self, InvalidEntityId> {
        let s = s.into();
        // Exactly one dot, so `a.b.c` fails because `b.c` has a '.', which no part allows.
        match s.split_once('.') {
            Some((domain, object_id)) if valid_part(domain) && valid_part(object_id) => Ok(Self(s)),
            _ => Err(InvalidEntityId(s)),
        }
    }

    /// The part before the dot, for example `sensor`.
    pub fn domain(&self) -> &str {
        // The constructor guarantees exactly one '.', so the fallback never runs.
        self.0.split_once('.').map_or("", |(d, _)| d)
    }

    /// The part after the dot, for example `ntfy_last_message`.
    pub fn object_id(&self) -> &str {
        self.0.split_once('.').map_or("", |(_, o)| o)
    }

    /// The whole id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for EntityId {
    type Error = InvalidEntityId;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl From<EntityId> for String {
    fn from(id: EntityId) -> String {
        id.0
    }
}

/// One entity's state, shaped like HA's state object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The entity this state belongs to.
    pub entity_id: EntityId,
    /// At most [`MAX_STATE_LEN`] characters.
    pub state: String,
    /// Extra data, such as a unit or a title.
    pub attributes: Attributes,
    /// When `state` last changed value.
    pub last_changed: jiff::Timestamp,
    /// When `state` or `attributes` last changed.
    pub last_updated: jiff::Timestamp,
}

/// A plugin's health, as shown to the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub enum Health {
    /// Working normally.
    Ok,
    /// Working with reduced function; carries the reason.
    Degraded(String),
    /// Not working; carries the reason.
    Down(String),
}

/// Everything that travels on the event bus.
#[derive(Clone, Debug)]
pub enum Event {
    /// An entity's state or attributes changed.
    StateChanged {
        /// The entity that changed.
        entity_id: EntityId,
        /// The previous state, `None` for a new entity.
        old: Option<Arc<State>>,
        /// The new state.
        new: Arc<State>,
    },
    /// A plugin's health changed.
    PluginHealth {
        /// The plugin's domain.
        domain: &'static str,
        /// Its new health.
        health: Health,
    },
    /// An automation run finished (or was skipped as missed).
    AutomationRan {
        /// The full record of the run.
        record: Arc<RunRecord>,
    },
}

/// An entity a plugin declares in [`Setup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityDesc {
    /// The entity's id.
    pub id: EntityId,
    /// A friendly name, if any.
    pub name: Option<String>,
}

/// Whether an action is aimed at entities (routed by who owns each target, D1) or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    /// Has no target; one plugin owns the whole `domain.name`.
    Service,
    /// Aimed at entities; routed to the plugin that owns each target.
    Entity,
}

/// An action a plugin handles: domain "notify" + name "ntfy" is `notify.ntfy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDesc {
    /// The action's domain, for example `notify`.
    pub domain: String,
    /// The action's name, for example `ntfy`.
    pub name: String,
    /// Whether the action is routed by target entity.
    pub kind: ActionKind,
}

impl ActionDesc {
    /// A targetless action such as `notify.pushover` or `home_connect.refresh`.
    pub fn service(domain: &str, name: &str) -> Self {
        Self {
            domain: domain.to_string(),
            name: name.to_string(),
            kind: ActionKind::Service,
        }
    }

    /// An entity action such as `switch.turn_on` or `select.select_option`.
    pub fn entity(domain: &str, name: &str) -> Self {
        Self {
            domain: domain.to_string(),
            name: name.to_string(),
            kind: ActionKind::Entity,
        }
    }
}

/// A request to run an action.
#[derive(Clone, Debug)]
pub struct ActionCall {
    /// The action's domain.
    pub domain: String,
    /// The action's name.
    pub name: String,
    /// Entities the action targets, possibly none.
    pub target: Vec<EntityId>,
    /// Free-form arguments.
    pub data: serde_json::Value,
}

/// What a plugin declares during setup.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// Entities the plugin owns.
    pub entities: Vec<EntityDesc>,
    /// Actions the plugin handles.
    pub actions: Vec<ActionDesc>,
}

/// A plugin's YAML file, unparsed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginConfig {
    /// Where the file lives, for error messages.
    pub path: PathBuf,
    /// The file's text, with `!secret` references already replaced by their values.
    pub text: String,
    /// Secret values substituted into `text`. `parse` replaces each with `<secret>` in its
    /// error messages, because serde errors often quote the offending value.
    pub redact: Vec<String>,
}

impl PluginConfig {
    /// serde-saphyr; the error message includes path:line:column and never a secret value.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, PluginError> {
        serde_saphyr::from_str::<T>(&self.text).map_err(|e| {
            let prefix = match e.location() {
                Some(loc) => format!("{}:{}:{}", self.path.display(), loc.line(), loc.column()),
                None => self.path.display().to_string(),
            };
            // The default Display repeats the position and appends a source snippet, so take
            // just the message text and add the position once ourselves.
            let mut message = DefaultMessageFormatter
                .format_message(e.without_snippet())
                .into_owned();
            for secret in self.redact.iter().filter(|s| !s.is_empty()) {
                message = message.replace(secret.as_str(), "<secret>");
            }
            PluginError::Config(format!("{prefix}: {message}"))
        })
    }
}

/// Why a plugin operation failed.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The plugin's config file is wrong.
    #[error("config: {0}")]
    Config(String),
    /// No such action on this plugin.
    #[error("unknown action {0}")]
    UnknownAction(String),
    /// The action's data was rejected.
    #[error("bad action data: {0}")]
    BadData(String),
    /// Anything else.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Why a publish was refused.
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    /// The plugin never declared this entity.
    #[error("{0} is not an entity of this plugin")]
    NotOwned(EntityId),
    /// The state string exceeds [`MAX_STATE_LEN`].
    #[error("state is longer than 255 characters")]
    TooLong,
    /// Another plugin already owns this entity.
    #[error("{entity} is already owned by {owner}")]
    OwnedByOther {
        /// The contested entity.
        entity: EntityId,
        /// The domain of the plugin that owns it.
        owner: String,
    },
}

/// A boxed, sendable future, so traits can return futures without `async fn`.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Lowercase ASCII letters, digits and '_'. Other characters become '_', runs collapse, the ends
/// are trimmed, and an empty result becomes "unnamed".
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut pending_sep = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if pending_sep && !out.is_empty() {
                out.push('_');
            }
            pending_sep = false;
            out.push(c.to_ascii_lowercase());
        } else {
            pending_sep = true;
        }
    }
    if out.is_empty() {
        "unnamed".to_string()
    } else {
        out
    }
}

/// Replaces each secret value with `<secret>`. Longest values first, empty values ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Redactor(Vec<String>);

impl Redactor {
    /// Builds a redactor; empty values are dropped and the rest sorted longest first.
    pub fn new(values: Vec<String>) -> Self {
        let mut values: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        values.dedup();
        Self(values)
    }

    /// `s` with every secret value replaced by `<secret>`.
    pub fn apply(&self, s: &str) -> String {
        let mut out = s.to_string();
        for v in &self.0 {
            out = out.replace(v.as_str(), "<secret>");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_examples() {
        assert_eq!(slugify("Dishwasher"), "dishwasher");
        assert_eq!(slugify("LG Dryer 2"), "lg_dryer_2");
        assert_eq!(slugify(" Ève's  room "), "ve_s_room");
        assert_eq!(slugify("!!!"), "unnamed");
        assert_eq!(slugify(""), "unnamed");
    }

    #[test]
    fn redactor_longest_first_and_ignores_empty() {
        let r = Redactor::new(vec!["abc".into(), String::new(), "abcdef".into()]);
        assert_eq!(r.apply("x abcdef y abc"), "x <secret> y <secret>");
        assert_eq!(Redactor::new(vec![String::new()]).apply("same"), "same");
    }

    #[test]
    fn action_desc_constructors() {
        assert_eq!(ActionDesc::service("notify", "x").kind, ActionKind::Service);
        assert_eq!(
            ActionDesc::entity("switch", "turn_on").kind,
            ActionKind::Entity
        );
    }

    #[test]
    fn entity_id_valid() {
        let id = EntityId::new("sensor.ntfy_last_message").unwrap();
        assert_eq!(id.domain(), "sensor");
        assert_eq!(id.object_id(), "ntfy_last_message");
        assert_eq!(id.as_str(), "sensor.ntfy_last_message");
        assert_eq!(id.to_string(), "sensor.ntfy_last_message");
        assert!(EntityId::new("light.a1").is_ok());
        assert!(EntityId::new("a._").is_ok());
    }

    #[test]
    fn entity_id_invalid() {
        for bad in [
            "Sensor.x",
            "sensor",
            "sensor.",
            ".x",
            "a.b.c",
            "sensor.x-y",
            "",
            ".",
            "sensor.X",
            "sénsor.x",
            "a b.c",
        ] {
            let err = EntityId::new(bad).unwrap_err();
            assert_eq!(err.0, bad);
            assert!(err.to_string().contains(bad));
        }
    }

    #[test]
    fn entity_id_serde_validates() {
        let id: EntityId = serde_json::from_str("\"sensor.x\"").unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"sensor.x\"");
        assert!(serde_json::from_str::<EntityId>("\"Sensor.x\"").is_err());
    }

    #[test]
    fn health_serializes_like_ha_status() {
        assert_eq!(
            serde_json::to_string(&Health::Ok).unwrap(),
            r#"{"status":"ok"}"#
        );
        assert_eq!(
            serde_json::to_string(&Health::Down("boom".into())).unwrap(),
            r#"{"status":"down","reason":"boom"}"#
        );
    }

    #[test]
    fn state_round_trips_through_json() {
        let ts: jiff::Timestamp = "2026-11-07T20:00:00Z".parse().unwrap();
        let state = State {
            entity_id: EntityId::new("sensor.x").unwrap(),
            state: "on".into(),
            attributes: Attributes::new(),
            last_changed: ts,
            last_updated: ts,
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<State>(&json).unwrap(), state);
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Demo {
        topic: String,
    }

    #[test]
    fn parse_error_names_path_and_line() {
        let cfg = PluginConfig {
            path: PathBuf::from("plugins/ntfy.yaml"),
            text: "topic: t\n\nbogus: 1\n".into(),
            redact: vec![],
        };
        let err = cfg.parse::<Demo>().unwrap_err().to_string();
        assert!(err.starts_with("config: plugins/ntfy.yaml:"), "{err}");
        // `bogus` is on line 3.
        assert!(err.contains("plugins/ntfy.yaml:3:"), "{err}");
        assert_eq!(err.matches("plugins/ntfy.yaml").count(), 1, "{err}");
        assert!(!err.contains("line 3"), "{err}");
    }

    #[test]
    fn parse_ok() {
        let cfg = PluginConfig {
            path: "p.yaml".into(),
            text: "topic: abc\n".into(),
            redact: vec![],
        };
        assert_eq!(cfg.parse::<Demo>().unwrap().topic, "abc");
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)] // only the parse error matters
    struct Port {
        port: u16,
    }

    #[test]
    fn parse_error_redacts_secret_values() {
        // As if `port: !secret p` had been substituted with a bad value.
        let cfg = PluginConfig {
            path: "plugins/x.yaml".into(),
            text: "port: hunter2-not-a-number\n".into(),
            redact: vec!["hunter2-not-a-number".into()],
        };
        let err = cfg.parse::<Port>().unwrap_err().to_string();
        assert!(!err.contains("hunter2"), "{err}");
    }
}
