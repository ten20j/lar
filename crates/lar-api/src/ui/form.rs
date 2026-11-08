//! Settings forms generated from a plugin's JSON Schema (Phase 1 plan, card U3).
//!
//! [`fields`] reads the schema, [`view`] turns fields plus current values into template data, and
//! [`parse`] turns a submitted form back into the JSON values `save_plugin_form` takes. Form
//! inputs are named `f_<field>` so they can never clash with `csrf`.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

/// The prefix of every generated input name.
pub const PREFIX: &str = "f_";

/// What kind of input a field gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Password,
    Integer,
    Number,
    Bool,
    Select,
    List,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Password => "password",
            Kind::Integer => "integer",
            Kind::Number => "number",
            Kind::Bool => "bool",
            Kind::Select => "select",
            Kind::List => "list",
        }
    }
}

/// One generated input.
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    pub help: Option<String>,
    pub default: Option<Value>,
    /// Required and not nullable: it must have a value.
    pub required: bool,
    pub advanced: bool,
    pub options: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

fn resolve<'a>(root: &'a Value, node: &'a Value) -> &'a Value {
    let mut node = node;
    for _ in 0..8 {
        let Some(target) = node.get("$ref").and_then(Value::as_str) else {
            break;
        };
        let Some(path) = target.strip_prefix("#/") else {
            break;
        };
        let mut cur = root;
        for part in path.split('/') {
            match cur.get(part) {
                Some(next) => cur = next,
                None => return node,
            }
        }
        node = cur;
    }
    node
}

/// What the type analysis of one property found.
struct Shape {
    kind: Kind,
    nullable: bool,
    options: Vec<String>,
}

fn is_null_schema(v: &Value) -> bool {
    v.get("type").and_then(Value::as_str) == Some("null")
}

fn shape(root: &Value, node: &Value) -> Option<Shape> {
    let n = resolve(root, node);
    // `Option<T>` as anyOf/oneOf with a null variant, or an enum written as oneOf of consts.
    for key in ["anyOf", "oneOf"] {
        let Some(variants) = n.get(key).and_then(Value::as_array) else {
            continue;
        };
        let consts: Vec<&str> = variants
            .iter()
            .filter_map(|v| v.get("const").and_then(Value::as_str))
            .collect();
        if !consts.is_empty() && consts.len() == variants.len() {
            return Some(Shape {
                kind: Kind::Select,
                nullable: false,
                options: consts.into_iter().map(str::to_owned).collect(),
            });
        }
        let nullable = variants.iter().any(is_null_schema);
        let rest: Vec<&Value> = variants.iter().filter(|v| !is_null_schema(v)).collect();
        if let [only] = rest[..] {
            let mut inner = shape(root, only)?;
            inner.nullable |= nullable;
            return Some(inner);
        }
        return None;
    }
    let mut nullable = false;
    let ty = match n.get("type") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(list)) => {
            let mut non_null = list
                .iter()
                .filter_map(Value::as_str)
                .filter(|t| *t != "null");
            nullable = list.iter().any(|t| t.as_str() == Some("null"));
            let first = non_null.next();
            if non_null.next().is_some() {
                return None;
            }
            first
        }
        _ => None,
    };
    if let Some(values) = n.get("enum").and_then(Value::as_array) {
        let mut options = Vec::new();
        for v in values {
            match v {
                Value::String(s) => options.push(s.clone()),
                Value::Null => nullable = true,
                _ => return None,
            }
        }
        return Some(Shape {
            kind: Kind::Select,
            nullable,
            options,
        });
    }
    let kind = match ty? {
        "string" => Kind::Text,
        "integer" => Kind::Integer,
        "number" => Kind::Number,
        "boolean" => Kind::Bool,
        "array" => {
            let items = resolve(root, n.get("items")?);
            if items.get("type").and_then(Value::as_str) != Some("string")
                || items.get("enum").is_some()
            {
                return None;
            }
            Kind::List
        }
        _ => return None,
    };
    Some(Shape {
        kind,
        nullable,
        options: Vec::new(),
    })
}

/// The fields of a plugin's schema, or `None` when any property is a shape the form can't draw
/// (the page then offers the raw text editor only).
pub fn fields(schema: &Value) -> Option<Vec<Field>> {
    let props = schema.get("properties")?.as_object()?;
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for (name, node) in props {
        let shape = shape(schema, node)?;
        let resolved = resolve(schema, node);
        let meta = |key: &str| node.get(key).or_else(|| resolved.get(key));
        let secret = meta("writeOnly").and_then(Value::as_bool) == Some(true);
        let kind = match shape.kind {
            Kind::Text if secret => Kind::Password,
            Kind::Password => return None,
            k => k,
        };
        out.push(Field {
            name: name.clone(),
            kind,
            help: meta("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            default: meta("default").filter(|d| !d.is_null()).cloned(),
            required: required.contains(&name.as_str()) && !shape.nullable,
            advanced: meta("x-lar-advanced").and_then(Value::as_bool) == Some(true),
            options: shape.options,
            min: meta("minimum").and_then(Value::as_f64),
            max: meta("maximum").and_then(Value::as_f64),
        });
    }
    Some(out)
}

/// The names of the fields that hold secrets.
pub fn secret_names(fields: &[Field]) -> Vec<&str> {
    fields
        .iter()
        .filter(|f| f.kind == Kind::Password)
        .map(|f| f.name.as_str())
        .collect()
}

fn display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|i| match i {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Template data for each field. Values come from `submitted` when re-showing a failed save
/// (never for secrets), else from `current`. A secret's value is never included at all.
pub fn view(
    fields: &[Field],
    current: &Map<String, Value>,
    submitted: Option<&HashMap<String, String>>,
    secrets_set: &[String],
) -> Vec<Value> {
    fields
        .iter()
        .map(|f| {
            let key = format!("{PREFIX}{}", f.name);
            let (value, checked) = if f.kind == Kind::Password {
                (String::new(), false)
            } else if let Some(sub) = submitted {
                let v = sub.get(&key).cloned().unwrap_or_default();
                let checked = v == "true";
                (v, checked)
            } else {
                let cur = current.get(&f.name);
                let checked = match cur.or(f.default.as_ref()) {
                    Some(Value::Bool(b)) => *b,
                    _ => false,
                };
                (cur.map(display).unwrap_or_default(), checked)
            };
            let secret_set = f.kind == Kind::Password && secrets_set.contains(&f.name);
            let placeholder = if secret_set {
                "set; leave empty to keep".to_owned()
            } else {
                f.default.as_ref().map(display).unwrap_or_default()
            };
            json!({
                "id": key,
                "name": f.name,
                "kind": f.kind.name(),
                "help": f.help,
                "placeholder": placeholder,
                "required": f.required && !secret_set,
                "advanced": f.advanced,
                "options": f.options,
                "value": value,
                "checked": checked,
                "step": if f.kind == Kind::Integer { "1" } else { "any" },
                "min": bound(f.min),
                "max": bound(f.max),
            })
        })
        .collect()
}

/// A limit as JSON: whole numbers without a decimal point, so `min="0"` rather than `"0.0"`.
fn bound(b: Option<f64>) -> Value {
    match b {
        #[allow(clippy::cast_possible_truncation)]
        Some(n) if n.fract() == 0.0 && n.abs() < 9e15 => json!(n as i64),
        Some(n) => json!(n),
        None => Value::Null,
    }
}

fn in_range(f: &Field, n: f64) -> Result<(), String> {
    if let Some(min) = f.min
        && n < min
    {
        return Err(format!("{}: must be at least {min}.", f.name));
    }
    if let Some(max) = f.max
        && n > max
    {
        return Err(format!("{}: must be at most {max}.", f.name));
    }
    Ok(())
}

/// Converts a submitted form to values by schema type. A blank optional field, and a blank
/// secret (which means "keep"), are left out. Returns every problem found.
pub fn parse(
    fields: &[Field],
    submitted: &HashMap<String, String>,
    secrets_set: &[String],
) -> Result<Map<String, Value>, Vec<String>> {
    let mut values = Map::new();
    let mut errors = Vec::new();
    for f in fields {
        let key = format!("{PREFIX}{}", f.name);
        let raw = submitted.get(&key).map(String::as_str);
        let text = raw.unwrap_or("").trim();
        if f.kind == Kind::Bool {
            if let Some(r) = raw {
                values.insert(f.name.clone(), Value::Bool(r == "true"));
            }
            continue;
        }
        if text.is_empty() {
            let kept = f.kind == Kind::Password && secrets_set.contains(&f.name);
            if f.required && !kept {
                errors.push(format!("{}: a value is required.", f.name));
            }
            continue;
        }
        match f.kind {
            Kind::Text | Kind::Password => {
                // Secrets are not trimmed: the value is exactly what was typed.
                let v = if f.kind == Kind::Password {
                    raw.unwrap_or("")
                } else {
                    text
                };
                values.insert(f.name.clone(), Value::String(v.to_owned()));
            }
            Kind::Integer => {
                let parsed = text
                    .parse::<i64>()
                    .map(Value::from)
                    .or_else(|_| text.parse::<u64>().map(Value::from));
                match parsed {
                    Ok(v) => match in_range(f, v.as_f64().unwrap_or(0.0)) {
                        Ok(()) => {
                            values.insert(f.name.clone(), v);
                        }
                        Err(e) => errors.push(e),
                    },
                    Err(_) => errors.push(format!("{}: must be a whole number.", f.name)),
                }
            }
            Kind::Number => match text
                .parse::<f64>()
                .ok()
                .and_then(|n| serde_json::Number::from_f64(n).map(|num| (n, num)))
            {
                Some((n, num)) => match in_range(f, n) {
                    Ok(()) => {
                        values.insert(f.name.clone(), Value::Number(num));
                    }
                    Err(e) => errors.push(e),
                },
                None => errors.push(format!("{}: must be a number.", f.name)),
            },
            Kind::Select => {
                if f.options.iter().any(|o| o == text) {
                    values.insert(f.name.clone(), Value::String(text.to_owned()));
                } else {
                    errors.push(format!("{}: choose one of the listed values.", f.name));
                }
            }
            Kind::List => {
                let items: Vec<Value> = text
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.to_owned()))
                    .collect();
                if items.is_empty() {
                    if f.required {
                        errors.push(format!("{}: a value is required.", f.name));
                    }
                } else {
                    values.insert(f.name.clone(), Value::Array(items));
                }
            }
            Kind::Bool => {}
        }
    }
    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}
