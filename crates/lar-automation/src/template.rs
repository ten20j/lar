//! Template rendering for action data and conditions, with Home Assistant's helpers.
//!
//! One shared [`minijinja::Environment`] with strict undefined handling, so a typo fails the run
//! instead of sending an empty alert. Globals: `now()`, `today_at()`, `as_timestamp()`, `states`
//! (callable, and `states.<domain>.<object_id>`), `is_state()`, `state_attr()`, `is_state_attr()`,
//! `has_value()` and `iif()`; the filters `is_state`, `state_attr`, `is_state_attr`, `has_value`,
//! `float(default)`, `int(default)` and `iif`. Variables (`trigger`, `wait`, `repeat`, ...) come
//! from the [`Vars`] passed to each render.
//!
//! Sources: <https://docs.rs/minijinja/3.1.0/minijinja/value/trait.Object.html> and
//! <https://www.home-assistant.io/docs/configuration/templating/> (the HA behavior mirrored here).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use jiff::Zoned;
use jiff::tz::TimeZone;
use lar_core::{Clock, StateReader};
use lar_plugin_api::State;
use minijinja::value::{Enumerator, Kwargs, Object, ObjectRepr};
use minijinja::{Environment, Error, ErrorKind, UndefinedBehavior};
// minijinja's value type, renamed because this module also uses serde_json's `Value`.
use minijinja::Value as Value_;
use serde_json::Value;

use crate::vars::Vars;

/// The shared template environment.
pub struct Templates {
    env: Environment<'static>,
}

impl Templates {
    /// Builds the environment; `now()` reads `clock` and formats in `tz`; state helpers read `states`.
    pub fn new(clock: Arc<dyn Clock>, tz: TimeZone, states: Arc<dyn StateReader>) -> Self {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);

        // Time helpers.
        let (c, z) = (clock.clone(), tz.clone());
        env.add_function("now", move || {
            Value_::from_object(DateObj(c.now().to_zoned(z.clone())))
        });
        let (c, z) = (clock, tz.clone());
        env.add_function("today_at", move |spec: Option<&str>| {
            today_at(&c.now().to_zoned(z.clone()), spec)
        });
        let z = tz.clone();
        env.add_function(
            "as_timestamp",
            move |v: Value_, default: Option<Value_>| match (to_timestamp(&v, &z), default) {
                (Some(ts), _) => Ok(Value_::from(ts)),
                (None, Some(d)) => Ok(d),
                (None, None) => Err(invalid(format!("as_timestamp: cannot read {v} as a date"))),
            },
        );

        // State helpers, as globals and (where HA allows it) as filters.
        env.add_global(
            "states",
            Value_::from_object(StatesObj {
                reader: states.clone(),
                tz: tz.clone(),
            }),
        );
        let r = states.clone();
        let f = move |id: &str, expected: Value_| is_state(&*r, id, &expected);
        env.add_function("is_state", f.clone());
        env.add_filter("is_state", f);
        let r = states.clone();
        let f = move |id: &str, name: &str| state_attr(&*r, id, name);
        env.add_function("state_attr", f.clone());
        env.add_filter("state_attr", f);
        let r = states.clone();
        // Like HA: a missing attribute is never equal to anything, not even `none`.
        let f = move |id: &str, name: &str, expected: Value_| {
            let attr = state_attr(&*r, id, name);
            !attr.is_none() && attr == expected
        };
        env.add_function("is_state_attr", f.clone());
        env.add_filter("is_state_attr", f);
        let r = states;
        let f = move |id: &str| {
            r.get(id)
                .is_some_and(|s| s.state != "unknown" && s.state != "unavailable")
        };
        env.add_function("has_value", f.clone());
        env.add_filter("has_value", f.clone());
        // HA also offers it as a test, for `select('has_value')`.
        env.add_test("has_value", f);

        // Conversions that fall back to a default instead of failing.
        env.add_filter("float", |v: Value_, d: Option<Value_>, kw: Kwargs| {
            let default = d.or_else(|| kw.get::<Option<Value_>>("default").ok().flatten());
            match parse_float(&v) {
                Some(f) => Ok(Value_::from(f)),
                None => default.ok_or_else(|| invalid(format!("float: cannot convert {v}"))),
            }
        });
        env.add_filter("int", |v: Value_, d: Option<Value_>, kw: Kwargs| {
            let default = d.or_else(|| kw.get::<Option<Value_>>("default").ok().flatten());
            match parse_int(&v) {
                Some(i) => Ok(Value_::from(i)),
                None => default.ok_or_else(|| invalid(format!("int: cannot convert {v}"))),
            }
        });
        let iif = |v: Value_, t: Option<Value_>, f: Option<Value_>, n: Option<Value_>| {
            let if_false = f.unwrap_or_else(|| Value_::from(false));
            if v.is_none() {
                return n.unwrap_or(if_false);
            }
            if v.is_true() {
                t.unwrap_or_else(|| Value_::from(true))
            } else {
                if_false
            }
        };
        env.add_function("iif", iif);
        env.add_filter("iif", iif);

        Self { env }
    }

    /// Whether `s` contains template syntax; strings without it are never rendered or converted.
    pub fn is_template(s: &str) -> bool {
        s.contains("{{") || s.contains("{%")
    }

    /// Checks that `source` compiles (used by `validate`).
    pub fn check(&self, source: &str) -> Result<(), String> {
        self.env
            .template_from_str(source)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Renders one string with `vars` as the context.
    pub fn render_str(&self, source: &str, vars: &Vars) -> Result<String, String> {
        self.env
            .render_str(source, vars.to_template_value())
            .map_err(|e| e.to_string())
    }

    /// Renders every template string in `value`, recursively through objects and arrays, and
    /// converts each result to a native type the way HA does. Other values pass through unchanged.
    pub fn render_value(&self, value: &Value, vars: &Vars) -> Result<Value, String> {
        Ok(match value {
            Value::String(s) if Self::is_template(s) => native(&self.render_str(s, vars)?),
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|v| self.render_value(v, vars))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), self.render_value(v, vars)?)))
                    .collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }

    /// Renders `source` and reads the result as HA's `result_as_boolean` does.
    pub fn eval_bool(&self, source: &str, vars: &Vars) -> Result<bool, String> {
        let text = self.render_str(source, vars)?;
        let text = text.trim().to_lowercase();
        Ok(match text.as_str() {
            "true" | "yes" | "on" | "enable" | "1" => true,
            other => other.parse::<f64>().is_ok_and(|n| n != 0.0 && !n.is_nan()),
        })
    }
}

fn invalid(msg: String) -> Error {
    Error::new(ErrorKind::InvalidOperation, msg)
}

/// HA's native-type parsing of a rendered string (after trimming).
fn native(rendered: &str) -> Value {
    let t = rendered.trim();
    match t {
        "true" | "True" => return Value::Bool(true),
        "false" | "False" => return Value::Bool(false),
        "none" | "None" => return Value::Null,
        _ => {}
    }
    if t.starts_with('[') || t.starts_with('{') {
        if let Ok(v) = serde_json::from_str(t) {
            return v;
        }
        // minijinja prints maps and string lists Python-style with single quotes, as HA's
        // templates do; accept that when swapping the quotes is unambiguous.
        if !t.contains(['"', '\\'])
            && let Ok(v) = serde_json::from_str(&t.replace('\'', "\""))
        {
            return v;
        }
        return Value::String(t.to_owned());
    }
    // "007" and "1_000" stay text (Python's literal_eval rejects them too), so a PIN or an id
    // that merely looks numeric is not mangled.
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    let leading_zero = digits.len() > 1
        && digits.starts_with('0')
        && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    if !leading_zero && digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        if let Ok(i) = t.parse::<i64>() {
            return Value::from(i);
        }
        let integer_looking = digits.bytes().all(|b| b.is_ascii_digit());
        if !integer_looking
            && let Ok(f) = t.parse::<f64>()
            && f.is_finite()
            && let Some(n) = serde_json::Number::from_f64(f)
        {
            return Value::Number(n);
        }
    }
    Value::String(t.to_owned())
}

fn parse_float(v: &Value_) -> Option<f64> {
    if v.is_number() {
        return f64::try_from(v.clone()).ok();
    }
    v.as_str()?.trim().parse::<f64>().ok()
}

fn parse_int(v: &Value_) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    // HA's `int("3.7")` is 3: go through float, truncating.
    let f = parse_float(v)?;
    #[allow(clippy::cast_possible_truncation)]
    (f.is_finite() && f.abs() < 9.0e18).then(|| f.trunc() as i64)
}

fn json_to_value(v: &Value) -> Value_ {
    let mut vars = Vars::new();
    vars.set("v", v.clone());
    vars.to_template_value()
        .get_attr("v")
        .unwrap_or_else(|_| Value_::from(()))
}

fn is_state(reader: &dyn StateReader, id: &str, expected: &Value_) -> bool {
    let Some(s) = reader.get(id) else {
        return false;
    };
    match expected.try_iter() {
        Ok(items) if expected.as_str().is_none() => {
            items.into_iter().any(|e| s.state == e.to_string())
        }
        _ => s.state == expected.to_string(),
    }
}

fn state_attr(reader: &dyn StateReader, id: &str, name: &str) -> Value_ {
    reader
        .get(id)
        .and_then(|s| s.attributes.get(name).map(json_to_value))
        .unwrap_or_else(|| Value_::from(()))
}

/// The template form of a state: HA's state object.
fn state_value(s: &State, tz: &TimeZone) -> Value_ {
    let object_id = s.entity_id.object_id();
    let name = s
        .attributes
        .get("friendly_name")
        .and_then(Value::as_str)
        .unwrap_or(object_id);
    let date = |t: jiff::Timestamp| Value_::from_object(DateObj(t.to_zoned(tz.clone())));
    let fields = [
        ("entity_id", Value_::from(s.entity_id.as_str())),
        ("state", Value_::from(s.state.as_str())),
        (
            "attributes",
            json_to_value(&Value::Object(s.attributes.clone())),
        ),
        ("last_changed", date(s.last_changed)),
        ("last_updated", date(s.last_updated)),
        ("domain", Value_::from(s.entity_id.domain())),
        ("object_id", Value_::from(object_id)),
        ("name", Value_::from(name)),
    ];
    Value_::from(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<BTreeMap<String, Value_>>(),
    )
}

/// The global `states`: callable as `states(id)`, and `states.<domain>` gives a [`DomainObj`].
struct StatesObj {
    reader: Arc<dyn StateReader>,
    tz: TimeZone,
}

impl fmt::Debug for StatesObj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("states")
    }
}

impl Object for StatesObj {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value_) -> Option<Value_> {
        Some(Value_::from_object(DomainObj {
            reader: self.reader.clone(),
            tz: self.tz.clone(),
            domain: key.as_str()?.to_owned(),
        }))
    }

    fn call(
        self: &Arc<Self>,
        _state: &mut minijinja::State<'_, '_>,
        args: &[Value_],
    ) -> Result<Value_, Error> {
        let id = args
            .first()
            .and_then(Value_::as_str)
            .ok_or_else(|| invalid("states() takes an entity id".into()))?;
        Ok(Value_::from(
            self.reader
                .get(id)
                .map_or_else(|| "unknown".to_owned(), |s| s.state.clone()),
        ))
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<states>")
    }
}

/// `states.<domain>`: looks up `<object_id>` and iterates over the domain's state objects.
struct DomainObj {
    reader: Arc<dyn StateReader>,
    tz: TimeZone,
    domain: String,
}

impl fmt::Debug for DomainObj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "states.{}", self.domain)
    }
}

impl Object for DomainObj {
    fn get_value(self: &Arc<Self>, key: &Value_) -> Option<Value_> {
        let id = format!("{}.{}", self.domain, key.as_str()?);
        self.reader.get(&id).map(|s| state_value(&s, &self.tz))
    }

    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Iterable
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Values(
            self.reader
                .all()
                .iter()
                .filter(|s| s.entity_id.domain() == self.domain)
                .map(|s| state_value(s, &self.tz))
                .collect(),
        )
    }
}

/// A moment in the home zone, as returned by `now()` and `today_at()`.
#[derive(Debug)]
struct DateObj(Zoned);

impl DateObj {
    fn iso(&self) -> String {
        self.0.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    }

    fn seconds(&self) -> f64 {
        let ts = self.0.timestamp();
        #[allow(clippy::cast_precision_loss)]
        let secs = ts.as_second() as f64 + f64::from(ts.subsec_nanosecond()) / 1e9;
        secs
    }
}

impl Object for DateObj {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value_) -> Option<Value_> {
        let z = &self.0;
        Some(match key.as_str()? {
            "year" => Value_::from(i64::from(z.year())),
            "month" => Value_::from(i64::from(z.month())),
            "day" => Value_::from(i64::from(z.day())),
            "hour" => Value_::from(i64::from(z.hour())),
            "minute" => Value_::from(i64::from(z.minute())),
            "second" => Value_::from(i64::from(z.second())),
            "microsecond" => Value_::from(i64::from(z.subsec_nanosecond() / 1000)),
            "weekday" => Value_::from(i64::from(z.weekday().to_monday_zero_offset())),
            "isoweekday" => Value_::from(i64::from(z.weekday().to_monday_one_offset())),
            _ => return None,
        })
    }

    fn call_method(
        self: &Arc<Self>,
        _state: &mut minijinja::State<'_, '_>,
        method: &str,
        args: &[Value_],
    ) -> Result<Value_, Error> {
        match method {
            "isoformat" => Ok(Value_::from(self.iso())),
            "timestamp" => Ok(Value_::from(self.seconds())),
            "strftime" => {
                let fmt = args
                    .first()
                    .and_then(Value_::as_str)
                    .ok_or_else(|| invalid("strftime() takes a format string".into()))?;
                jiff::fmt::strtime::format(fmt, &self.0)
                    .map(Value_::from)
                    .map_err(|e| invalid(format!("strftime: {e}")))
            }
            _ => Err(Error::from(ErrorKind::UnknownMethod)),
        }
    }

    fn custom_cmp(self: &Arc<Self>, other: &minijinja::value::DynObject) -> Option<Ordering> {
        let other = other.downcast_ref::<DateObj>()?;
        Some(self.0.timestamp().cmp(&other.0.timestamp()))
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.iso())
    }
}

/// `today_at("HH:MM[:SS]")`: that wall-clock time on `now`'s date; midnight without an argument.
fn today_at(now: &Zoned, spec: Option<&str>) -> Result<Value_, Error> {
    let bad = || invalid(format!("today_at: expected HH:MM[:SS], got {spec:?}"));
    let (h, m, s) = match spec {
        None => (0, 0, 0),
        Some(spec) => {
            let mut parts = spec.trim().split(':').map(|p| p.parse::<i8>().ok());
            let h = parts.next().flatten().ok_or_else(bad)?;
            let m = parts.next().flatten().ok_or_else(bad)?;
            let s = match parts.next() {
                None => 0,
                Some(s) => s.ok_or_else(bad)?,
            };
            if parts.next().is_some() {
                return Err(bad());
            }
            (h, m, s)
        }
    };
    let time = jiff::civil::Time::new(h, m, s, 0).map_err(|_| bad())?;
    now.date()
        .to_datetime(time)
        .to_zoned(now.time_zone().clone())
        .map(|z| Value_::from_object(DateObj(z)))
        .map_err(|e| invalid(format!("today_at: {e}")))
}

/// Seconds since the epoch of a date object, a number or an RFC 3339 / local ISO string.
fn to_timestamp(v: &Value_, tz: &TimeZone) -> Option<f64> {
    if let Some(d) = v.as_object().and_then(|o| o.downcast_ref::<DateObj>()) {
        return Some(d.seconds());
    }
    if v.is_number() {
        return parse_float(v);
    }
    let s = v.as_str()?.trim();
    let ts = s.parse::<jiff::Timestamp>().ok().or_else(|| {
        s.parse::<jiff::civil::DateTime>()
            .ok()?
            .to_zoned(tz.clone())
            .ok()
            .map(|z| z.timestamp())
    })?;
    Some(DateObj(ts.to_zoned(tz.clone())).seconds())
}
