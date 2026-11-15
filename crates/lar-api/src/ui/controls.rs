//! The entity page's controls (§5.7): which forms an entity gets, and how a submitted form
//! becomes the `data` of an action call. Both are pure so tests can call them directly.

use lar_plugin_api::State;
use serde_json::{Map, Value, json};

/// The kind of input a control draws.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlKind {
    /// A single button; sends `{}`.
    Button,
    /// A select over fixed options, preselecting `selected`.
    Select {
        /// The allowed values.
        options: Vec<String>,
        /// The value shown first.
        selected: Option<String>,
    },
    /// A number input.
    Number {
        /// Lowest allowed value.
        min: Option<f64>,
        /// Highest allowed value.
        max: Option<f64>,
        /// The input step.
        step: f64,
        /// The prefilled value.
        value: Option<f64>,
        /// Whether only whole numbers are accepted.
        integer: bool,
    },
    /// A select of "on" and "off" for `fan.oscillate`.
    OnOff {
        /// Whether the entity currently oscillates.
        current: Option<bool>,
    },
    /// The fallback: a JSON object typed by hand.
    Json,
}

/// One form on the entity page.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// The action, as `domain.name`.
    pub action: String,
    /// The text on the submit button.
    pub label: String,
    /// The input it draws.
    pub kind: ControlKind,
}

impl Control {
    /// The control as a template value.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("action".into(), json!(self.action));
        m.insert("label".into(), json!(self.label));
        let kind = match &self.kind {
            ControlKind::Button => "button",
            ControlKind::Select { options, selected } => {
                m.insert("options".into(), json!(options));
                m.insert("selected".into(), json!(selected));
                "select"
            }
            ControlKind::Number {
                min,
                max,
                step,
                value,
                ..
            } => {
                m.insert("min".into(), min.map_or(Value::Null, number));
                m.insert("max".into(), max.map_or(Value::Null, number));
                m.insert("step".into(), number(*step));
                m.insert("value".into(), value.map_or(Value::Null, number));
                "number"
            }
            ControlKind::OnOff { current } => {
                m.insert("options".into(), json!(["on", "off"]));
                m.insert(
                    "selected".into(),
                    json!(current.map(|c| if c { "on" } else { "off" })),
                );
                "select"
            }
            ControlKind::Json => "json",
        };
        m.insert("kind".into(), json!(kind));
        Value::Object(m)
    }
}

/// A float as a JSON number, without a trailing `.0` when it is whole.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        // Checked just above: whole and well inside i64 range.
        #[allow(clippy::cast_possible_truncation)]
        return json!(n as i64);
    }
    json!(n)
}

fn label_of(action: &str) -> String {
    let name = action.split_once('.').map_or(action, |(_, n)| n);
    let mut text = name.replace('_', " ");
    if let Some(first) = text.get(..1) {
        let upper = first.to_uppercase();
        text.replace_range(..1, &upper);
    }
    text
}

fn strings(state: &State, key: &str) -> Vec<String> {
    state
        .attributes
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn num(state: &State, key: &str) -> Option<f64> {
    state.attributes.get(key).and_then(Value::as_f64)
}

/// A one-tap on/off button for the entity list (D117).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toggle {
    /// The action to call, such as `switch.turn_off`.
    pub action: String,
    /// "Turn on" or "Turn off".
    pub label: &'static str,
    /// Whether the entity is on now.
    pub on: bool,
}

/// A one-tap on/off button for the entity list, or `None` (D117). The entity must be `on` or
/// `off`, and its owner must list a plain `<domain>.turn_on` and `<domain>.turn_off`.
pub fn quick_toggle(s: &State, actions: &[String]) -> Option<Toggle> {
    let on = match s.state.as_str() {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    let domain = s.entity_id.domain();
    let has = |name: &str| {
        let full = format!("{domain}.{name}");
        actions.contains(&full)
    };
    if !(has("turn_on") && has("turn_off")) {
        return None;
    }
    let (name, label) = if on {
        ("turn_off", "Turn off")
    } else {
        ("turn_on", "Turn on")
    };
    Some(Toggle {
        action: format!("{domain}.{name}"),
        label,
        on,
    })
}

/// Builds the controls of `state`'s entity from the actions its owner registered. Only actions
/// in the entity's own domain count; a select or number whose attributes are missing falls back
/// to the JSON textarea so the action stays reachable.
pub fn controls_for(state: &State, owner_actions: &[String]) -> Vec<Control> {
    let domain = state.entity_id.domain();
    let mut out = Vec::new();
    for action in owner_actions {
        let Some((d, name)) = action.split_once('.') else {
            continue;
        };
        if d != domain {
            continue;
        }
        let kind = match (d, name) {
            (_, "turn_on" | "turn_off" | "toggle") | ("button", "press") => ControlKind::Button,
            ("climate", "set_hvac_mode") => {
                select_or_json(strings(state, "hvac_modes"), Some(state.state.clone()))
            }
            ("climate", "set_temperature") => ControlKind::Number {
                min: num(state, "min_temp"),
                max: num(state, "max_temp"),
                step: num(state, "target_temp_step").unwrap_or(1.0),
                value: num(state, "temperature"),
                integer: false,
            },
            ("fan", "set_percentage") => ControlKind::Number {
                min: Some(0.0),
                max: Some(100.0),
                step: num(state, "percentage_step").unwrap_or(1.0),
                value: num(state, "percentage"),
                integer: true,
            },
            ("fan", "oscillate") => ControlKind::OnOff {
                current: state.attributes.get("oscillating").and_then(Value::as_bool),
            },
            ("fan", "set_preset_mode") => select_or_json(
                strings(state, "preset_modes"),
                state
                    .attributes
                    .get("preset_mode")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            ),
            ("select", "select_option") => {
                select_or_json(strings(state, "options"), Some(state.state.clone()))
            }
            _ => ControlKind::Json,
        };
        out.push(Control {
            action: action.clone(),
            label: label_of(action),
            kind,
        });
    }
    out
}

fn select_or_json(options: Vec<String>, selected: Option<String>) -> ControlKind {
    if options.is_empty() {
        ControlKind::Json
    } else {
        ControlKind::Select { options, selected }
    }
}

/// Turns a submitted value `v` (or `data` for the fallback) into the action's `data`, or says
/// what is wrong with it.
pub fn parse_submission(
    control: &Control,
    v: Option<&str>,
    data: Option<&str>,
) -> Result<Value, String> {
    let action = control.action.as_str();
    let name = action.split_once('.').map_or(action, |(_, n)| n);
    match &control.kind {
        ControlKind::Button => Ok(json!({})),
        ControlKind::Select { options, .. } => {
            let v = v.ok_or("Choose a value.")?;
            if !options.iter().any(|o| o == v) {
                return Err(format!("\"{v}\" is not one of the choices."));
            }
            let key = match name {
                "set_hvac_mode" => "hvac_mode",
                "set_preset_mode" => "preset_mode",
                _ => "option",
            };
            Ok(json!({ key: v }))
        }
        ControlKind::OnOff { .. } => match v {
            Some("on") => Ok(json!({ "oscillating": true })),
            Some("off") => Ok(json!({ "oscillating": false })),
            _ => Err("Choose on or off.".into()),
        },
        ControlKind::Number {
            min, max, integer, ..
        } => {
            let text = v.map(str::trim).filter(|t| !t.is_empty());
            let text = text.ok_or("Enter a number.")?;
            let n: f64 = text
                .parse()
                .ok()
                .filter(|n: &f64| n.is_finite())
                .ok_or_else(|| format!("\"{text}\" is not a number."))?;
            if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                return Err(format!(
                    "{text} is out of range ({} to {}).",
                    min.map_or("any".into(), |m| m.to_string()),
                    max.map_or("any".into(), |m| m.to_string())
                ));
            }
            if *integer && n.fract() != 0.0 {
                return Err(format!("{text} is not a whole number."));
            }
            let value = number(n);
            let key = if name == "set_percentage" {
                "percentage"
            } else {
                "temperature"
            };
            Ok(json!({ key: value }))
        }
        ControlKind::Json => {
            let text = data.map(str::trim).unwrap_or_default();
            if text.is_empty() {
                return Ok(json!({}));
            }
            match serde_json::from_str::<Value>(text) {
                Ok(v @ Value::Object(_)) => Ok(v),
                Ok(_) => Err("The data must be a JSON object.".into()),
                Err(e) => Err(format!("The data is not valid JSON: {e}")),
            }
        }
    }
}
