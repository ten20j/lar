//! Hand-written `Deserialize` impls for the model types that accept HA's several spellings.
//!
//! How errors get their line numbers (found by experiment on serde-saphyr 2.1.1): an error made
//! while a value or a key is being deserialized (for example inside a `DeserializeSeed` for that
//! key) is stamped with that node's line and column. An error made in a visitor's own code, after
//! the map has been read, is stamped with the line where the map starts. So every check that can
//! be tied to one key (an unknown key, a bad duration, a `device_id` target) runs inside that
//! key's or value's deserialization; only whole-item checks (a missing field) point at the item.
//!
//! Each item is read as a typed map: [`collect`] reads keys one at a time, asks `allowed` which
//! keys fit what has been seen so far (the `trigger:` or `action:` key narrows the set), and reads
//! each value with the type its key name implies.
//!
//! Plain `String` fields keep unquoted `on` as the text "on" (serde-saphyr reads typed strings
//! literally), but the list-or-single scalars here go through `deserialize_any`, where `on`, `off`,
//! `yes` and `no` arrive as booleans. Those are rejected with "quote it".

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use jiff::SignedDuration;
use serde::Deserialize;
use serde::de::value::{
    BoolDeserializer, F64Deserializer, I64Deserializer, MapAccessDeserializer, StrDeserializer,
    U64Deserializer, UnitDeserializer,
};
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

use crate::duration::{self, Offset};
use crate::model::{
    Automation, Common, Condition, DurationSpec, Field, Mode, Script, Step, StepKind, SunEvent,
    Trigger,
};

// ---------------------------------------------------------------------------------------------
// Scalars and lists

/// A scalar read as text; numbers become their text, unquoted booleans are refused.
struct Sc(String);

/// Like [`Sc`], but YAML null (`~`) is allowed and becomes `None`.
struct OptSc(Option<String>);

struct ScVisitor;

impl ScVisitor {
    fn text(v: impl ToString) -> Option<String> {
        Some(v.to_string())
    }
}

impl<'de> Visitor<'de> for ScVisitor {
    type Value = Option<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Self::text(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Self::text(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Self::text(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(Self::text(v))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Err(E::custom(format!(
            "unquoted YAML boolean `{v}` (on/off/yes/no/true/false are booleans): quote it, for example \"on\""
        )))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
}

impl<'de> Deserialize<'de> for Sc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match deserializer.deserialize_any(ScVisitor)? {
            Some(s) => Ok(Sc(s)),
            None => Err(de::Error::custom("expected a string, found null")),
        }
    }
}

impl<'de> Deserialize<'de> for OptSc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ScVisitor).map(OptSc)
    }
}

/// One item or a list of items, as HA allows almost everywhere.
struct Many<T>(Vec<T>);

struct ManyVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Many<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ManyVisitor(PhantomData))
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for ManyVisitor<T> {
    type Value = Many<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an item or a list of items")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Many<T>, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element::<T>()? {
            out.push(item);
        }
        Ok(Many(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Many<T>, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(|t| Many(vec![t]))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Many<T>, E> {
        T::deserialize(StrDeserializer::<E>::new(v)).map(|t| Many(vec![t]))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Many<T>, E> {
        T::deserialize(I64Deserializer::<E>::new(v)).map(|t| Many(vec![t]))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Many<T>, E> {
        T::deserialize(U64Deserializer::<E>::new(v)).map(|t| Many(vec![t]))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Many<T>, E> {
        T::deserialize(F64Deserializer::<E>::new(v)).map(|t| Many(vec![t]))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Many<T>, E> {
        T::deserialize(BoolDeserializer::<E>::new(v)).map(|t| Many(vec![t]))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Many<T>, E> {
        T::deserialize(UnitDeserializer::<E>::new()).map(|t| Many(vec![t]))
    }
}

fn strings(m: Many<Sc>) -> Vec<String> {
    m.0.into_iter().map(|s| s.0).collect()
}

/// A string that must be one of `options`; the error lands on the value.
struct Choice(&'static [&'static str], &'static str);

impl<'de> DeserializeSeed<'de> for Choice {
    type Value = String;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        let s = String::deserialize(deserializer)?;
        if self.0.contains(&s.as_str()) {
            Ok(s)
        } else {
            Err(de::Error::custom(format!(
                "unknown {} `{s}` (expected {})",
                self.1,
                self.0.join(", ")
            )))
        }
    }
}

const PLATFORMS: &[&str] = &[
    "time",
    "state",
    "numeric_state",
    "sun",
    "homeassistant",
    "lar",
];
const CONDITIONS: &[&str] = &[
    "state",
    "numeric_state",
    "template",
    "time",
    "and",
    "or",
    "not",
];

// ---------------------------------------------------------------------------------------------
// The typed key/value reader

macro_rules! vals {
    ($($var:ident($ty:ty)),* $(,)?) => {
        /// A value read for one key, typed by the key's name.
        enum Val { $($var($ty),)* Skip }
        $(impl FromVal for $ty {
            fn from_val(v: Val) -> Option<Self> {
                if let Val::$var(x) = v { Some(x) } else { None }
            }
        })*
    };
}

trait FromVal: Sized {
    fn from_val(v: Val) -> Option<Self>;
}

vals!(
    Str(String),
    Strs(Vec<String>),
    OptStrs(Vec<Option<String>>),
    Bool(bool),
    Num(f64),
    Uint(u32),
    Dur(DurationSpec),
    Off(SignedDuration),
    JsonMap(Map<String, Value>),
    Json(Value),
    Conds(Vec<Condition>),
    Steps(Vec<Step>),
    Trigs(Vec<Trigger>),
    Branches(Vec<Branch>),
    Target(Target),
    Repeat(RepeatBody),
    ModeV(Mode),
    FieldMap(BTreeMap<String, Field>),
);

/// The keys read so far in one item.
#[derive(Default)]
struct Fields(BTreeMap<&'static str, Val>);

impl Fields {
    fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    fn get<T: FromVal>(&mut self, key: &str) -> Option<T> {
        self.0.remove(key).and_then(T::from_val)
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.0.get(key) {
            Some(Val::Str(s)) => Some(s),
            _ => None,
        }
    }

    /// A boolean key, left in place so that a condition step can read `enabled` as well.
    fn flag(&self, key: &str, default: bool) -> bool {
        match self.0.get(key) {
            Some(Val::Bool(b)) => *b,
            _ => default,
        }
    }

    fn require<T: FromVal>(&mut self, key: &str, what: &str) -> Result<T, String> {
        self.get(key).ok_or_else(|| format!("{what} needs `{key}`"))
    }
}

/// Reads the next value, typed by its key.
fn read<'de, A: MapAccess<'de>>(map: &mut A, key: &str) -> Result<Val, A::Error> {
    Ok(match key {
        "alias" | "description" | "id" | "attribute" | "value_template" | "wait_template"
        | "stop" | "action" | "response_variable" | "after" | "before" => {
            Val::Str(map.next_value()?)
        }
        "count" => Val::Str(map.next_value::<Sc>()?.0),
        "trigger" | "platform" => {
            Val::Str(map.next_value_seed(Choice(PLATFORMS, "trigger platform"))?)
        }
        "condition" => Val::Str(map.next_value_seed(Choice(CONDITIONS, "condition type"))?),
        "event" => Val::Str(map.next_value_seed(Choice(
            &["sunrise", "sunset", "start", "shutdown"],
            "trigger event",
        ))?),
        "at" | "weekday" | "entity_id" | "state" | "not_from" | "not_to" => {
            Val::Strs(strings(map.next_value()?))
        }
        "from" | "to" => Val::OptStrs(
            map.next_value::<Many<OptSc>>()?
                .0
                .into_iter()
                .map(|s| s.0)
                .collect(),
        ),
        "enabled" | "continue_on_error" | "continue_on_timeout" | "error" | "required" => {
            Val::Bool(map.next_value()?)
        }
        "above" | "below" => Val::Num(map.next_value()?),
        "max" => Val::Uint(map.next_value()?),
        "for" | "delay" | "timeout" => Val::Dur(map.next_value()?),
        "offset" => Val::Off(map.next_value::<Offset>()?.0),
        "data" => Val::JsonMap(map.next_value()?),
        "default" => Val::Json(map.next_value()?),
        "conditions" | "if" | "while" | "until" => {
            Val::Conds(map.next_value::<Many<Condition>>()?.0)
        }
        "then" | "else" | "sequence" | "actions" => Val::Steps(map.next_value::<Many<Step>>()?.0),
        "triggers" => Val::Trigs(map.next_value::<Many<Trigger>>()?.0),
        "parallel" => Val::Branches(map.next_value::<Many<Branch>>()?.0),
        "target" => Val::Target(map.next_value()?),
        "repeat" => Val::Repeat(map.next_value()?),
        "mode" => Val::ModeV(map.next_value()?),
        "fields" => Val::FieldMap(map.next_value()?),
        // `metadata`, `icon`, `selector`, `name` and `example` are accepted and ignored.
        _ => {
            map.next_value::<IgnoredAny>()?;
            Val::Skip
        }
    })
}

/// A map key that must be one of the allowed ones and not repeated; yields the static spelling.
struct KeySeed<'a> {
    allowed: &'a [&'static str],
    seen: &'a Fields,
}

impl<'de> DeserializeSeed<'de> for KeySeed<'_> {
    type Value = &'static str;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<&'static str, D::Error> {
        let key = String::deserialize(deserializer)?;
        match self.allowed.iter().copied().find(|k| *k == key) {
            Some(k) if self.seen.has(k) => Err(de::Error::custom(format!("duplicate key `{key}`"))),
            Some(k) => Ok(k),
            None => Err(de::Error::custom(format!(
                "unknown field `{key}` here (expected one of: {})",
                self.allowed.join(", ")
            ))),
        }
    }
}

/// Reads a whole map. `allowed` is asked before every key, so it can narrow as the kind appears.
fn collect<'de, A: MapAccess<'de>>(
    mut map: A,
    allowed: impl Fn(&Fields) -> Vec<&'static str>,
) -> Result<Fields, A::Error> {
    let mut fields = Fields::default();
    loop {
        let set = allowed(&fields);
        let seed = KeySeed {
            allowed: &set,
            seen: &fields,
        };
        let Some(key) = map.next_key_seed(seed)? else {
            break;
        };
        let value = read(&mut map, key)?;
        fields.0.insert(key, value);
    }
    // Keys that came before the one that fixed the kind were checked against the wide set only.
    let set = allowed(&fields);
    if let Some(k) = fields.0.keys().find(|k| !set.contains(k)) {
        return Err(de::Error::custom(format!(
            "`{k}` doesn't belong with the other keys of this item (expected one of: {})",
            set.join(", ")
        )));
    }
    Ok(fields)
}

fn concat(parts: &[&[&'static str]]) -> Vec<&'static str> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

macro_rules! map_type {
    ($ty:ty, $what:literal, $keys:expr, $build:expr) => {
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $ty;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str($what)
                    }
                    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<$ty, A::Error> {
                        let fields = collect(map, $keys)?;
                        ($build)(fields).map_err(de::Error::custom)
                    }
                }
                deserializer.deserialize_map(V)
            }
        }
    };
}

// ---------------------------------------------------------------------------------------------
// Key sets

fn fixed_keys(keys: &'static [&'static str]) -> impl Fn(&Fields) -> Vec<&'static str> {
    move |_| keys.to_vec()
}

const TRIGGER_COMMON: &[&str] = &["trigger", "platform", "id", "enabled"];

fn trigger_keys(f: &Fields) -> Vec<&'static str> {
    let kind = f.text("trigger").or_else(|| f.text("platform"));
    let own: &[&str] = match kind {
        Some("time") => &["at", "weekday"],
        Some("state") => &[
            "entity_id",
            "attribute",
            "from",
            "to",
            "not_from",
            "not_to",
            "for",
        ],
        Some("numeric_state") => &[
            "entity_id",
            "attribute",
            "value_template",
            "above",
            "below",
            "for",
        ],
        Some("sun") => &["event", "offset"],
        Some("homeassistant" | "lar") => &["event"],
        _ => &[
            "at",
            "weekday",
            "entity_id",
            "attribute",
            "from",
            "to",
            "not_from",
            "not_to",
            "for",
            "value_template",
            "above",
            "below",
            "event",
            "offset",
        ],
    };
    concat(&[TRIGGER_COMMON, own])
}

/// The keys of each condition type, besides `condition` and `enabled`.
fn condition_own_keys(kind: Option<&str>) -> &'static [&'static str] {
    match kind {
        Some("state") => &["entity_id", "state", "attribute", "for"],
        Some("numeric_state") => &["entity_id", "attribute", "value_template", "above", "below"],
        Some("template") => &["value_template"],
        Some("time") => &["after", "before", "weekday"],
        Some("and" | "or" | "not") => &["conditions"],
        _ => &[
            "entity_id",
            "state",
            "attribute",
            "for",
            "value_template",
            "above",
            "below",
            "after",
            "before",
            "weekday",
            "conditions",
        ],
    }
}

fn condition_keys(f: &Fields) -> Vec<&'static str> {
    concat(&[
        &["condition", "enabled"],
        condition_own_keys(f.text("condition")),
    ])
}

const STEP_COMMON: &[&str] = &["alias", "enabled", "continue_on_error", "metadata"];

/// In the order the plan gives; the first one present decides what the step is.
const STEP_KINDS: [&str; 8] = [
    "action",
    "delay",
    "wait_template",
    "repeat",
    "if",
    "parallel",
    "stop",
    "condition",
];

fn step_kind(f: &Fields) -> Option<&'static str> {
    STEP_KINDS.iter().copied().find(|k| f.has(k))
}

fn step_keys(f: &Fields) -> Vec<&'static str> {
    let own: Vec<&'static str> = match step_kind(f) {
        Some("action") => vec!["action", "target", "data", "response_variable"],
        Some("delay") => vec!["delay"],
        Some("wait_template") => vec!["wait_template", "timeout", "continue_on_timeout"],
        Some("repeat") => vec!["repeat"],
        Some("if") => vec!["if", "then", "else"],
        Some("parallel") => vec!["parallel"],
        Some("stop") => vec!["stop", "error"],
        Some("condition") => concat(&[&["condition"], condition_own_keys(f.text("condition"))]),
        _ => concat(&[
            &[
                "action",
                "target",
                "data",
                "response_variable",
                "delay",
                "wait_template",
                "timeout",
                "continue_on_timeout",
                "repeat",
                "if",
                "then",
                "else",
                "parallel",
                "stop",
                "error",
                "condition",
            ],
            condition_own_keys(None),
        ]),
    };
    concat(&[STEP_COMMON, &own])
}

fn branch_keys(f: &Fields) -> Vec<&'static str> {
    if f.has("sequence") {
        vec!["alias", "sequence"]
    } else if step_kind(f).is_some() {
        step_keys(f)
    } else {
        concat(&[&step_keys(f), &["sequence"]])
    }
}

// ---------------------------------------------------------------------------------------------
// Builders

fn build_trigger(mut f: Fields) -> Result<Trigger, String> {
    let kind = match (f.get::<String>("trigger"), f.get::<String>("platform")) {
        (Some(k), _) | (None, Some(k)) => k,
        (None, None) => {
            return Err(
                "a trigger needs `trigger:` (time, state, numeric_state, sun or homeassistant)"
                    .into(),
            );
        }
    };
    let common = Common {
        id: f.get("id"),
        enabled: f.flag("enabled", true),
    };
    let what = format!("a `{kind}` trigger");
    Ok(match kind.as_str() {
        "time" => Trigger::Time {
            at: f.require("at", &what)?,
            weekday: f.get("weekday").unwrap_or_default(),
            common,
        },
        "state" => Trigger::State {
            entity_id: f.require("entity_id", &what)?,
            attribute: f.get("attribute"),
            from: f.get("from"),
            to: f.get("to"),
            not_from: f.get("not_from").unwrap_or_default(),
            not_to: f.get("not_to").unwrap_or_default(),
            for_: f.get("for"),
            common,
        },
        "numeric_state" => Trigger::NumericState {
            entity_id: f.require("entity_id", &what)?,
            attribute: f.get("attribute"),
            value_template: f.get("value_template"),
            above: f.get("above"),
            below: f.get("below"),
            for_: f.get("for"),
            common,
        },
        "homeassistant" | "lar" => {
            let event: String = f.require("event", &what)?;
            // `shutdown` is HA's too, but Lar has no hook for it yet.
            if event != "start" {
                return Err(format!(
                    "`event: {event}` is not supported on {what}: Lar supports only `start`"
                ));
            }
            Trigger::Start { common }
        }
        _ => {
            let event: String = f.require("event", &what)?;
            Trigger::Sun {
                event: match event.as_str() {
                    "sunrise" => SunEvent::Sunrise,
                    "sunset" => SunEvent::Sunset,
                    _ => {
                        return Err(format!(
                            "`event: {event}` is not a sun event (expected sunrise or sunset)"
                        ));
                    }
                },
                offset: f.get("offset").unwrap_or(SignedDuration::ZERO),
                common,
            }
        }
    })
}

fn build_condition(f: &mut Fields) -> Result<Condition, String> {
    let kind: String = f.require("condition", "a condition")?;
    let enabled = f.flag("enabled", true);
    let what = format!("a `{kind}` condition");
    Ok(match kind.as_str() {
        "state" => Condition::State {
            entity_id: f.require("entity_id", &what)?,
            state: f.require("state", &what)?,
            attribute: f.get("attribute"),
            for_: f.get("for"),
            enabled,
        },
        "numeric_state" => Condition::NumericState {
            entity_id: f.require("entity_id", &what)?,
            attribute: f.get("attribute"),
            value_template: f.get("value_template"),
            above: f.get("above"),
            below: f.get("below"),
            enabled,
        },
        "template" => Condition::Template {
            value_template: f.require("value_template", &what)?,
            enabled,
        },
        "time" => Condition::Time {
            after: f.get("after"),
            before: f.get("before"),
            weekday: f.get("weekday").unwrap_or_default(),
            enabled,
        },
        other => {
            let conditions = f.require("conditions", &what)?;
            match other {
                "and" => Condition::And {
                    conditions,
                    enabled,
                },
                "or" => Condition::Or {
                    conditions,
                    enabled,
                },
                _ => Condition::Not {
                    conditions,
                    enabled,
                },
            }
        }
    })
}

fn build_step(mut f: Fields) -> Result<Step, String> {
    let alias = f.get("alias");
    let enabled = f.flag("enabled", true);
    let continue_on_error = f.flag("continue_on_error", false);
    let kind = match step_kind(&f) {
        Some("action") => StepKind::Call {
            action: f.require("action", "a step")?,
            target: f.get::<Target>("target").map(|t| t.0).unwrap_or_default(),
            data: f.get("data").unwrap_or_default(),
            response_variable: f.get("response_variable"),
        },
        Some("delay") => StepKind::Delay(f.require("delay", "a step")?),
        Some("wait_template") => StepKind::WaitTemplate {
            template: f.require("wait_template", "a step")?,
            timeout: f.get("timeout"),
            continue_on_timeout: f.flag("continue_on_timeout", true),
        },
        Some("repeat") => {
            let r: RepeatBody = f.require("repeat", "a step")?;
            StepKind::Repeat {
                count: r.count,
                while_: r.while_,
                until: r.until,
                sequence: r.sequence,
            }
        }
        Some("if") => StepKind::If {
            conditions: f.require("if", "a step")?,
            then: f.require("then", "an `if` step")?,
            else_: f.get("else").unwrap_or_default(),
        },
        Some("parallel") => {
            let branches: Vec<Branch> = f.require("parallel", "a step")?;
            StepKind::Parallel(branches.into_iter().map(|b| b.0).collect())
        }
        Some("stop") => StepKind::Stop {
            reason: f.require("stop", "a step")?,
            error: f.flag("error", false),
        },
        Some(_) => StepKind::Condition(build_condition(&mut f)?),
        None => {
            return Err(format!("a step needs one of: {}", STEP_KINDS.join(", ")));
        }
    };
    Ok(Step {
        alias,
        enabled,
        continue_on_error,
        kind,
    })
}

/// A `parallel:` branch: one step, or a `sequence:` of steps.
struct Branch(Vec<Step>);

fn build_branch(mut f: Fields) -> Result<Branch, String> {
    if f.has("sequence") {
        return f.require("sequence", "a branch").map(Branch);
    }
    build_step(f).map(|s| Branch(vec![s]))
}

/// The map under `repeat:`.
struct RepeatBody {
    count: Option<String>,
    while_: Vec<Condition>,
    until: Vec<Condition>,
    sequence: Vec<Step>,
}

fn build_repeat(mut f: Fields) -> Result<RepeatBody, String> {
    if !(f.has("count") || f.has("while") || f.has("until")) {
        return Err("`repeat` needs one of `count`, `while` or `until`".into());
    }
    Ok(RepeatBody {
        count: f.get("count"),
        while_: f.get("while").unwrap_or_default(),
        until: f.get("until").unwrap_or_default(),
        sequence: f.require("sequence", "`repeat`")?,
    })
}

fn build_field(mut f: Fields) -> Result<Field, String> {
    Ok(Field {
        description: f.get("description"),
        required: f.flag("required", false),
        default: f.get("default"),
    })
}

fn build_automation(mut f: Fields) -> Result<Automation, String> {
    let what = "an automation";
    Ok(Automation {
        id: f.require("id", what)?,
        alias: f.get("alias"),
        description: f.get("description"),
        triggers: f.require("triggers", what)?,
        conditions: f.get("conditions").unwrap_or_default(),
        actions: f.require("actions", what)?,
        mode: f.get("mode").unwrap_or_default(),
        max: f.get("max"),
    })
}

/// The file stem is the script's id; the loader fills it in after parsing.
fn build_script(mut f: Fields) -> Result<Script, String> {
    Ok(Script {
        id: String::new(),
        alias: f.get("alias"),
        description: f.get("description"),
        fields: f.get("fields").unwrap_or_default(),
        sequence: f.require("sequence", "a script")?,
        mode: f.get("mode").unwrap_or_default(),
        max: f.get("max"),
    })
}

map_type!(Trigger, "a trigger", trigger_keys, build_trigger);
map_type!(Step, "a step", step_keys, build_step);
map_type!(Branch, "a step or a `sequence:`", branch_keys, build_branch);
map_type!(
    RepeatBody,
    "a `repeat:` map",
    fixed_keys(&["count", "while", "until", "sequence"]),
    build_repeat
);
map_type!(
    Field,
    "a script field",
    fixed_keys(&[
        "description",
        "required",
        "default",
        "selector",
        "name",
        "example"
    ]),
    build_field
);
map_type!(
    Automation,
    "an automation",
    fixed_keys(&[
        "id",
        "alias",
        "description",
        "triggers",
        "conditions",
        "actions",
        "mode",
        "max"
    ]),
    build_automation
);
map_type!(
    Script,
    "a script",
    fixed_keys(&[
        "alias",
        "description",
        "icon",
        "fields",
        "sequence",
        "mode",
        "max"
    ]),
    build_script
);

// ---------------------------------------------------------------------------------------------
// Conditions (a map, or a bare template string), durations and targets

impl<'de> Deserialize<'de> for Condition {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Condition;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a condition (a map, or a bare template string)")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Condition, E> {
                Ok(Condition::Template {
                    value_template: v.to_string(),
                    enabled: true,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Condition, A::Error> {
                let mut fields = collect(map, condition_keys)?;
                build_condition(&mut fields).map_err(de::Error::custom)
            }
        }
        deserializer.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for DurationSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        duration::spec(deserializer)
    }
}

/// `target:`; only `entity_id` is supported.
struct Target(Vec<String>);

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Key;
        impl<'de> DeserializeSeed<'de> for Key {
            type Value = ();
            fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
                match String::deserialize(d)?.as_str() {
                    "entity_id" => Ok(()),
                    "device_id" | "area_id" | "floor_id" | "label_id" => Err(de::Error::custom(
                        "device and area targets aren't supported; use entity_id",
                    )),
                    other => Err(de::Error::custom(format!(
                        "unknown field `{other}` in target (expected entity_id)"
                    ))),
                }
            }
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Target;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a target map with `entity_id`")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Target, A::Error> {
                let mut ids = Vec::new();
                while map.next_key_seed(Key)?.is_some() {
                    ids.extend(strings(map.next_value()?));
                }
                Ok(Target(ids))
            }
        }
        deserializer.deserialize_map(V)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn auto(yaml: &str) -> Automation {
        serde_saphyr::from_str(yaml).unwrap_or_else(|e| panic!("{e}"))
    }

    fn err(yaml: &str) -> serde_saphyr::Error {
        serde_saphyr::from_str::<Automation>(yaml).expect_err("expected an error")
    }

    fn line(e: &serde_saphyr::Error) -> Option<u64> {
        e.location().map(|l| l.line())
    }

    fn step(yaml: &str) -> Step {
        serde_saphyr::from_str(yaml).unwrap_or_else(|e| panic!("{e}"))
    }

    fn wrap(body: &str) -> String {
        format!("id: t\ntriggers:\n  - trigger: time\n    at: \"07:00\"\nactions:\n{body}")
    }

    #[test]
    fn every_trigger_kind_with_every_option() {
        let a = auto(
            r#"
id: t
triggers:
  - trigger: time
    at: ["07:00", "sensor.wake"]
    weekday: sat
    id: weekend
    enabled: false
  - platform: state
    entity_id: sensor.a
    attribute: mode
    from: ["a", ~]
    to: ~
    not_from: x
    not_to: [yy, zz]
    for: {minutes: 2}
  - trigger: numeric_state
    entity_id: [sensor.a, sensor.b]
    value_template: "{{ state.state | float }}"
    above: 1
    below: 9.5
    for: "{{ 5 }}"
  - trigger: sun
    event: sunset
    offset: "-00:30:00"
actions: [{delay: 5}]
"#,
        );
        assert_eq!(a.triggers.len(), 4);
        assert_eq!(
            a.triggers[0],
            Trigger::Time {
                at: vec!["07:00".into(), "sensor.wake".into()],
                weekday: vec!["sat".into()],
                common: Common {
                    id: Some("weekend".into()),
                    enabled: false
                },
            }
        );
        let Trigger::State {
            from,
            to,
            not_to,
            for_,
            attribute,
            ..
        } = &a.triggers[1]
        else {
            panic!("{:?}", a.triggers[1]);
        };
        assert_eq!(from, &Some(vec![Some("a".to_string()), None]));
        assert_eq!(to, &Some(vec![None]));
        assert_eq!(not_to, &["yy", "zz"]);
        assert_eq!(attribute.as_deref(), Some("mode"));
        assert_eq!(for_, &Some(DurationSpec::Fixed(Duration::from_secs(120))));
        let Trigger::NumericState {
            entity_id,
            above,
            below,
            for_,
            ..
        } = &a.triggers[2]
        else {
            panic!("{:?}", a.triggers[2]);
        };
        assert_eq!(entity_id.len(), 2);
        assert_eq!((*above, *below), (Some(1.0), Some(9.5)));
        assert_eq!(for_, &Some(DurationSpec::Template("{{ 5 }}".into())));
        assert_eq!(
            a.triggers[3],
            Trigger::Sun {
                event: SunEvent::Sunset,
                offset: SignedDuration::from_secs(-1800),
                common: Common {
                    id: None,
                    enabled: true
                },
            }
        );
    }

    #[test]
    fn every_condition_kind_and_the_template_shorthand() {
        let a = auto(
            r#"
id: t
triggers: [{trigger: time, at: "07:00"}]
conditions:
  - "{{ is_state('a.b', 'on') }}"
  - {condition: state, entity_id: a.b, state: ["on", "off"], attribute: x, for: "00:01:00", enabled: false}
  - {condition: numeric_state, entity_id: a.b, above: 1, below: 2, value_template: "{{ 1 }}"}
  - {condition: template, value_template: "{{ true }}"}
  - {condition: time, after: "07:00", before: "08:00", weekday: [mon, tue]}
  - {condition: and, conditions: ["{{ 1 }}", {condition: or, conditions: "{{ 2 }}"}]}
  - {condition: not, conditions: [{condition: state, entity_id: a.b, state: x}]}
actions: [{delay: 5}]
"#,
        );
        assert_eq!(a.conditions.len(), 7);
        assert_eq!(
            a.conditions[0],
            Condition::Template {
                value_template: "{{ is_state('a.b', 'on') }}".into(),
                enabled: true
            }
        );
        assert!(matches!(
            &a.conditions[1],
            Condition::State { state, for_: Some(DurationSpec::Fixed(d)), enabled: false, .. }
                if state.len() == 2 && *d == Duration::from_secs(60)
        ));
        let Condition::And { conditions, .. } = &a.conditions[5] else {
            panic!()
        };
        assert!(
            matches!(&conditions[1], Condition::Or { conditions, .. } if conditions.len() == 1)
        );
        assert!(matches!(&a.conditions[6], Condition::Not { .. }));
    }

    #[test]
    fn every_step_kind_with_every_option() {
        let a = auto(&wrap(
            r#"  - alias: call
    action: notify.ntfy
    target: {entity_id: [a.b, c.d]}
    data: {message: "hi", n: 3, nested: {x: [1, 2]}}
    response_variable: out
    continue_on_error: true
    enabled: false
    metadata: {anything: 1}
  - delay: {seconds: 5}
  - wait_template: "{{ true }}"
    timeout: "00:02:00"
    continue_on_timeout: false
  - repeat:
      count: 3
      sequence: {action: a.b}
  - repeat:
      while: "{{ x }}"
      sequence: [{action: a.b}]
  - repeat:
      until: [{condition: state, entity_id: a.b, state: run}]
      sequence: [{action: a.b}]
  - if: "{{ x }}"
    then: {action: a.b}
    else:
      - action: c.d
  - parallel:
      - action: a.b
      - alias: seq
        sequence:
          - action: c.d
          - delay: 1
  - stop: all done
    error: true
  - condition: template
    value_template: "{{ ok }}"
    enabled: false
"#,
        ));
        let acts = &a.actions;
        assert_eq!(acts.len(), 10);
        let StepKind::Call {
            action,
            target,
            data,
            response_variable,
        } = &acts[0].kind
        else {
            panic!()
        };
        assert_eq!((action.as_str(), target.len()), ("notify.ntfy", 2));
        assert_eq!(data["nested"]["x"][1], 2);
        assert_eq!(response_variable.as_deref(), Some("out"));
        assert!(acts[0].continue_on_error && !acts[0].enabled);
        assert_eq!(acts[0].alias.as_deref(), Some("call"));
        assert_eq!(
            acts[1].kind,
            StepKind::Delay(DurationSpec::Fixed(Duration::from_secs(5)))
        );
        assert!(matches!(
            &acts[2].kind,
            StepKind::WaitTemplate { timeout: Some(DurationSpec::Fixed(d)), continue_on_timeout: false, .. }
                if *d == Duration::from_secs(120)
        ));
        assert!(matches!(
            &acts[3].kind,
            StepKind::Repeat { count: Some(c), sequence, .. } if c == "3" && sequence.len() == 1
        ));
        assert!(matches!(&acts[4].kind, StepKind::Repeat { while_, .. } if while_.len() == 1));
        assert!(matches!(&acts[5].kind, StepKind::Repeat { until, .. } if until.len() == 1));
        assert!(matches!(
            &acts[6].kind,
            StepKind::If { conditions, then, else_ } if conditions.len() == 1 && then.len() == 1 && else_.len() == 1
        ));
        let StepKind::Parallel(branches) = &acts[7].kind else {
            panic!()
        };
        assert_eq!((branches[0].len(), branches[1].len()), (1, 2));
        assert_eq!(
            acts[8].kind,
            StepKind::Stop {
                reason: "all done".into(),
                error: true
            }
        );
        assert!(!acts[9].enabled);
        assert!(matches!(
            &acts[9].kind,
            StepKind::Condition(Condition::Template { enabled: false, .. })
        ));
    }

    #[test]
    fn wait_template_defaults_to_continue_on_timeout() {
        let s = step("wait_template: \"{{ x }}\"\n");
        assert!(matches!(
            s.kind,
            StepKind::WaitTemplate {
                timeout: None,
                continue_on_timeout: true,
                ..
            }
        ));
        assert!(s.enabled && !s.continue_on_error);
    }

    #[test]
    fn keys_may_come_in_any_order() {
        let a = auto(&wrap(
            "  - data: {a: 1}\n    continue_on_error: true\n    action: a.b\n",
        ));
        assert!(a.actions[0].continue_on_error);
        let a = auto(
            "id: t\nactions: [{delay: 1}]\ntriggers:\n  - at: \"07:00\"\n    id: x\n    trigger: time\n",
        );
        assert!(matches!(&a.triggers[0], Trigger::Time { .. }));
    }

    #[test]
    fn unquoted_on_is_rejected_with_quote_advice_and_quoted_is_fine() {
        // serde-saphyr hands `on` to a `deserialize_any` visitor as a boolean (YAML 1.1 style),
        // while a typed `String` keeps the text. The list-or-single fields refuse the boolean.
        let e = err(&wrap(
            "  - condition: state\n    entity_id: a.b\n    state: on\n",
        ));
        assert!(e.to_string().contains("quote it"), "{e}");
        assert_eq!(line(&e), Some(8));
        for ok in ["\"on\"", "['on']", "[\"on\", off2]", "run"] {
            let a = auto(&wrap(&format!(
                "  - condition: state\n    entity_id: a.b\n    state: {ok}\n"
            )));
            assert!(matches!(&a.actions[0].kind, StepKind::Condition(_)), "{ok}");
        }
        // Inside a list the typed read is not used either: still refused.
        let e = err(&wrap(
            "  - condition: state\n    entity_id: a.b\n    state: [on]\n",
        ));
        assert!(e.to_string().contains("quote it"), "{e}");
        // A plain string field keeps unquoted `on` as text.
        let a = auto(&wrap("  - action: a.b\n    alias: on\n"));
        assert_eq!(a.actions[0].alias.as_deref(), Some("on"));
    }

    #[test]
    fn numbers_become_state_text() {
        let a = auto(&wrap(
            "  - condition: state\n    entity_id: a.b\n    state: [1, 2.5, \"x\"]\n",
        ));
        let StepKind::Condition(Condition::State { state, .. }) = &a.actions[0].kind else {
            panic!()
        };
        assert_eq!(state, &["1", "2.5", "x"]);
    }

    #[test]
    fn error_unknown_step_key_names_the_line() {
        let e = err(&wrap("  - action: a.b\n  - action: c.d\n    colour: red\n"));
        assert_eq!(line(&e), Some(8), "{e}");
        assert!(e.to_string().contains("colour"), "{e}");
    }

    #[test]
    fn error_step_with_no_kind_points_at_the_step() {
        let e = err(&wrap("  - action: a.b\n  - alias: lonely\n"));
        assert_eq!(line(&e), Some(7), "{e}");
        assert!(e.to_string().contains("needs one of"), "{e}");
    }

    #[test]
    fn error_two_step_kinds() {
        let e = err(&wrap("  - action: a.b\n    delay: 5\n"));
        assert_eq!(line(&e), Some(7), "{e}");
        assert!(e.to_string().contains("delay"), "{e}");
    }

    #[test]
    fn error_unknown_trigger_platform() {
        let e = err("id: t\ntriggers:\n  - trigger: webhook\nactions: []\n");
        assert_eq!(line(&e), Some(3), "{e}");
        assert!(e.to_string().contains("webhook"), "{e}");
    }

    #[test]
    fn error_trigger_key_from_another_kind() {
        let e = err(
            "id: t\ntriggers:\n  - trigger: time\n    at: \"07:00\"\n    above: 3\nactions: []\n",
        );
        assert_eq!(line(&e), Some(5), "{e}");
        assert!(e.to_string().contains("above"), "{e}");
        // Before the kind is known the wide set applies, so the error moves to the item.
        let e = err("id: t\ntriggers:\n  - above: 3\n    trigger: time\n    at: x\nactions: []\n");
        assert_eq!(line(&e), Some(3), "{e}");
    }

    #[test]
    fn error_device_and_area_targets() {
        for key in ["device_id", "area_id"] {
            let e = err(&wrap(&format!(
                "  - action: a.b\n    target:\n      {key}: abc\n"
            )));
            assert_eq!(line(&e), Some(8), "{key}: {e}");
            assert!(
                e.to_string()
                    .contains("device and area targets aren't supported; use entity_id"),
                "{e}"
            );
        }
    }

    #[test]
    fn error_bad_duration_has_the_value_line() {
        let e = err(&wrap("  - delay: soon\n"));
        assert_eq!(line(&e), Some(6), "{e}");
        assert!(e.to_string().contains("soon"), "{e}");
        let e = err(&wrap("  - wait_template: x\n    timeout: {weeks: 1}\n"));
        assert_eq!(line(&e), Some(7), "{e}");
        assert!(e.to_string().contains("weeks"), "{e}");
    }

    #[test]
    fn error_missing_fields_and_unknown_condition() {
        let e = err("id: t\nactions: []\n");
        assert!(e.to_string().contains("needs `triggers`"), "{e}");
        let e = err(&wrap("  - condition: zone\n"));
        assert_eq!(line(&e), Some(6), "{e}");
        assert!(e.to_string().contains("zone"), "{e}");
        let e = err(&wrap("  - if: \"{{ x }}\"\n"));
        assert!(e.to_string().contains("needs `then`"), "{e}");
        let e = err(&wrap("  - repeat:\n      sequence: [{delay: 1}]\n"));
        assert!(e.to_string().contains("count"), "{e}");
    }

    #[test]
    fn script_hides_ha_only_keys_and_has_no_id() {
        let s: Script = serde_saphyr::from_str(
            r#"
alias: Run it
icon: mdi:play
fields:
  speed:
    description: how fast
    required: true
    default: 3
    selector: {number: {min: 1}}
    name: Speed
    example: 4
  plain: {}
mode: queued
max: 4
sequence:
  - action: a.b
    metadata: {}
"#,
        )
        .unwrap();
        assert_eq!(s.id, "");
        assert_eq!((s.mode, s.max), (Mode::Queued, Some(4)));
        assert!(s.fields["speed"].required);
        assert_eq!(s.fields["speed"].default, Some(Value::from(3)));
        assert_eq!(s.fields["plain"].description, None);
        let e = serde_saphyr::from_str::<Script>("id: x\nsequence: []\n").unwrap_err();
        assert!(e.to_string().contains("unknown field `id`"), "{e}");
    }
}
