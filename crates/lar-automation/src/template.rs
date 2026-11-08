//! Template rendering for action data and conditions.
//!
//! One shared [`minijinja::Environment`] with strict undefined handling, so a typo fails the run
//! instead of sending an empty alert. Globals: `now()`; variables (`trigger`, `wait`, `repeat`, ...)
//! come from the [`Vars`] passed to each render. Card T adds HA's state helpers and native types.

use std::sync::Arc;

use lar_core::{Clock, StateReader};
use minijinja::{Environment, UndefinedBehavior};
use serde_json::Value;

use crate::vars::Vars;

/// The shared template environment.
pub struct Templates {
    env: Environment<'static>,
    // Card T's `today_at()`, `states()`, `is_state()` and friends read these three.
    #[allow(dead_code)]
    clock: Arc<dyn Clock>,
    #[allow(dead_code)]
    tz: jiff::tz::TimeZone,
    #[allow(dead_code)]
    states: Arc<dyn StateReader>,
}

impl Templates {
    /// Builds the environment; `now()` reads `clock` and formats in `tz`; state helpers read `states`.
    pub fn new(
        clock: Arc<dyn Clock>,
        tz: jiff::tz::TimeZone,
        states: Arc<dyn StateReader>,
    ) -> Self {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        let (c, z) = (clock.clone(), tz.clone());
        env.add_function("now", move || zoned_rfc3339(&*c, &z));
        Self {
            env,
            clock,
            tz,
            states,
        }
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

    /// Renders every string in `value`, recursively through objects and arrays.
    /// Results stay strings (card T adds native types); other types pass through unchanged.
    pub fn render_value(&self, value: &Value, vars: &Vars) -> Result<Value, String> {
        Ok(match value {
            Value::String(s) => Value::String(self.render_str(s, vars)?),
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

/// RFC 3339 with the offset of `tz`, e.g. `2026-11-07T12:00:00-08:00`.
fn zoned_rfc3339(clock: &dyn Clock, tz: &jiff::tz::TimeZone) -> String {
    let z = clock.now().to_zoned(tz.clone());
    z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
