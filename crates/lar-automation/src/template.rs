//! Template rendering for action data.
//!
//! One shared [`minijinja::Environment`] with strict undefined handling, so a typo fails the run
//! instead of sending an empty alert. Globals: `now()` and, per render, `trigger`.

use std::collections::BTreeMap;
use std::sync::Arc;

use lar_core::Clock;
use minijinja::{Environment, UndefinedBehavior, Value};

/// How a run was started; exposed to templates as `trigger.platform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// A timer fired.
    Time,
    /// `Runner::run_now`.
    Manual,
}

impl Platform {
    fn as_str(self) -> &'static str {
        match self {
            Platform::Time => "time",
            Platform::Manual => "manual",
        }
    }
}

/// The shared template environment.
pub struct Templates {
    env: Environment<'static>,
    clock: Arc<dyn Clock>,
    tz: jiff::tz::TimeZone,
}

impl Templates {
    /// Builds the environment; `now()` reads `clock` and formats in `tz`.
    pub fn new(clock: Arc<dyn Clock>, tz: jiff::tz::TimeZone) -> Self {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        let (c, z) = (clock.clone(), tz.clone());
        env.add_function("now", move || zoned_rfc3339(&*c, &z));
        Self { env, clock, tz }
    }

    /// Checks that `source` compiles (used by `validate`).
    pub fn check(&self, source: &str) -> Result<(), String> {
        self.env
            .template_from_str(source)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Renders one string.
    pub fn render_str(&self, source: &str, platform: Platform) -> Result<String, String> {
        let now = zoned_rfc3339(&*self.clock, &self.tz);
        let trigger: BTreeMap<&str, Value> = BTreeMap::from([
            ("platform", Value::from(platform.as_str())),
            ("now", Value::from(now)),
        ]);
        let ctx: BTreeMap<&str, Value> = BTreeMap::from([("trigger", Value::from(trigger))]);
        self.env
            .render_str(source, Value::from(ctx))
            .map_err(|e| e.to_string())
    }

    /// Renders every string in `value`, recursively through objects and arrays.
    /// Results stay strings; other types pass through unchanged.
    pub fn render_value(
        &self,
        value: &serde_json::Value,
        platform: Platform,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value as J;
        Ok(match value {
            J::String(s) => J::String(self.render_str(s, platform)?),
            J::Array(a) => J::Array(
                a.iter()
                    .map(|v| self.render_value(v, platform))
                    .collect::<Result<_, _>>()?,
            ),
            J::Object(o) => J::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), self.render_value(v, platform)?)))
                    .collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }
}

/// RFC 3339 with the offset of `tz`, e.g. `2026-11-07T12:00:00-08:00`.
fn zoned_rfc3339(clock: &dyn Clock, tz: &jiff::tz::TimeZone) -> String {
    let z = clock.now().to_zoned(tz.clone());
    z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
