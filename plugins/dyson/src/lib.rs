//! The Dyson integration (Phase 2 plan section 5.4): Pure Hot+Cool Link (455) heaters over local MQTT.
//!
//! One MQTT connection per heater (`link`), entity actions that wait for the broker's PUBACK (D19),
//! and a health rule that alerts only on a lasting outage (D20).

use std::sync::Arc;
use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use futures_util::future::join_all;
use lar_mqtt::QoS;
use lar_plugin_api::{
    ActionCall, ActionDesc, Ctx, Health, Integration, PluginConfig, PluginError, Redactor, Setup,
    slugify,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::link::{Link, Settings};
use crate::protocol::{command_topic, state_set};

mod config;
pub mod entities;
pub mod import;
mod link;
pub mod protocol;

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod model_tests;

pub use config::{DeviceConfig, DysonConfig, MqttVersion, TemperatureUnit, validate};

/// The entity actions the plugin declares in setup, besides the service action `dyson.refresh`.
pub const ENTITY_ACTIONS: &[(&str, &str)] = &[
    ("fan", "turn_on"),
    ("fan", "turn_off"),
    ("fan", "set_percentage"),
    ("fan", "oscillate"),
    ("fan", "set_preset_mode"),
    ("climate", "turn_on"),
    ("climate", "turn_off"),
    ("climate", "set_hvac_mode"),
    ("climate", "set_temperature"),
    ("switch", "turn_on"),
    ("switch", "turn_off"),
];

/// Timings that tests shorten; `Default` gives the production values (D16, D20).
#[derive(Clone, Copy, Debug)]
pub struct Timings {
    /// The first reconnect delay.
    pub backoff_base: Duration,
    /// The longest reconnect delay.
    pub backoff_max: Duration,
    /// From SUBACK to the first CURRENT-STATE.
    pub first_state: Duration,
    /// How long an action waits for a connection (connect on demand).
    pub connect_wait: Duration,
    /// How long `dyson.refresh` waits for fresh state.
    pub refresh_wait: Duration,
    /// How long an outage is `Degraded` before it is `Down`.
    pub outage_grace: Duration,
    /// `None`: the config's value.
    pub environment_interval: Option<Duration>,
    /// `None`: max(3 x environment interval, 90 s).
    pub silence: Option<Duration>,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            first_state: Duration::from_secs(10),
            connect_wait: Duration::from_secs(10),
            refresh_wait: Duration::from_secs(5),
            outage_grace: Duration::from_secs(120),
            environment_interval: None,
            silence: None,
        }
    }
}

/// Everything `run` and `call` share, built by `setup`.
struct Inner {
    links: Vec<Link>,
    settings: Settings,
    /// Rings when any connection changes, so the health task recomputes at once.
    changed: Arc<Notify>,
}

/// The Dyson plugin.
#[derive(Default)]
pub struct Dyson {
    inner: Option<Arc<Inner>>,
    timings: Timings,
}

impl Dyson {
    /// A plugin with shortened timings, for tests.
    #[doc(hidden)]
    pub fn with_test_timings(t: Timings) -> Self {
        Self {
            inner: None,
            timings: t,
        }
    }

    fn inner(&self) -> Result<&Arc<Inner>, PluginError> {
        self.inner
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }
}

impl Inner {
    /// D20: `Ok` when all are up; `Degraded` during the grace period; then `Down`.
    fn health(&self) -> Health {
        let grace = self.settings.timings.outage_grace;
        let down: Vec<(&str, Duration, String)> = self
            .links
            .iter()
            .filter_map(|l| {
                l.down_info()
                    .map(|(age, why)| (l.cfg.name.as_str(), age, why))
            })
            .collect();
        if down.is_empty() {
            return Health::Ok;
        }
        let long: Vec<String> = down
            .iter()
            .filter(|(_, age, _)| *age >= grace)
            .map(|(name, _, why)| format!("{name}: {why}"))
            .collect();
        if long.is_empty() {
            let names: Vec<&str> = down.iter().map(|(n, _, _)| *n).collect();
            Health::Degraded(format!("reconnecting to {}", names.join(", ")))
        } else {
            Health::Down(long.join("; "))
        }
    }

    /// Recomputes health when a connection changes and on a timer (outages age into `Down`).
    async fn health_loop(&self, ctx: &Ctx) {
        let tick = (self.settings.timings.outage_grace / 4)
            .clamp(Duration::from_millis(50), Duration::from_secs(10));
        let mut last: Option<Health> = None;
        loop {
            let h = self.health();
            if last.as_ref() != Some(&h) {
                ctx.set_health(h.clone());
                last = Some(h);
            }
            tokio::select! {
                () = ctx.cancelled() => return,
                () = self.changed.notified() => {}
                () = tokio::time::sleep(tick) => {}
            }
        }
    }

    /// Sends one target's command and waits for the broker's PUBACK (D19).
    async fn send(
        &self,
        ctx: &Ctx,
        link: &Link,
        role: entities::Role,
        action: &str,
        data: &Value,
    ) -> Result<(), String> {
        let s = &self.settings;
        let client = link.ensure_connected(s).await?;
        // Read the state only now: a reconnect may have refreshed it while we waited.
        let fields = entities::command(role, action, data, &link.state(), s.unit)?;
        let topic = command_topic(&link.cfg.product_type, &link.cfg.serial);
        client
            .publish(
                &topic,
                state_set(ctx.now(), &fields),
                QoS::AtLeastOnce,
                false,
            )
            .await
            .map_err(|e| s.redact.apply(&e.to_string()))
    }

    async fn entity_action(&self, ctx: &Ctx, call: &ActionCall) -> Result<Value, PluginError> {
        let action = format!("{}.{}", call.domain, call.name);
        if call.target.is_empty() {
            return Err(PluginError::BadData(format!(
                "{action} needs a target entity"
            )));
        }
        let mut jobs = Vec::new();
        for target in &call.target {
            let (link, role) = self
                .links
                .iter()
                .find_map(|l| l.ids.role(target).map(|r| (l, r)))
                .ok_or_else(|| PluginError::BadData(format!("{target} is not a Dyson entity")))?;
            // Reject bad data before anything is sent to any device.
            entities::command(role, &action, &call.data, &link.state(), self.settings.unit)
                .map_err(|e| PluginError::BadData(format!("{target}: {e}")))?;
            jobs.push((target, link, role));
        }
        let results = join_all(jobs.iter().map(|(target, link, role)| {
            let action = action.as_str();
            async move {
                self.send(ctx, link, *role, action, &call.data)
                    .await
                    .map_err(|e| format!("{target}: {e}"))
            }
        }))
        .await;
        let failures: Vec<String> = results.into_iter().filter_map(Result::err).collect();
        if failures.is_empty() {
            Ok(Value::Null)
        } else {
            Err(PluginError::Other(anyhow!(failures.join("; "))))
        }
    }

    /// `dyson.refresh`: asks every Dyson for fresh state and waits for it.
    async fn refresh(&self, ctx: &Ctx) -> Result<Value, PluginError> {
        let s = &self.settings;
        let results = join_all(self.links.iter().map(|link| async move {
            let name = &link.cfg.name;
            let client = link
                .ensure_connected(s)
                .await
                .map_err(|e| format!("{name}: {e}"))?;
            let mut rx = link.seq_rx();
            let before = *rx.borrow();
            link.request_all(&client, ctx.now())
                .await
                .map_err(|e| format!("{name}: {}", s.redact.apply(&e.to_string())))?;
            let fresh = matches!(
                tokio::time::timeout(s.timings.refresh_wait, rx.wait_for(|n| *n > before)).await,
                Ok(Ok(_))
            );
            if fresh {
                Ok(())
            } else {
                Err(format!(
                    "{name}: no fresh state within {}s",
                    s.timings.refresh_wait.as_secs_f64().ceil()
                ))
            }
        }))
        .await;
        let answered = results.iter().filter(|r| r.is_ok()).count();
        let failures: Vec<String> = results.into_iter().filter_map(Result::err).collect();
        if failures.is_empty() {
            Ok(json!({"devices": answered}))
        } else {
            Err(PluginError::Other(anyhow!(failures.join("; "))))
        }
    }
}

#[async_trait]
impl Integration for Dyson {
    fn domain(&self) -> &'static str {
        "dyson"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(DysonConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut cfg: DysonConfig = config.parse()?;
        validate(&mut cfg)?;
        let changed = Arc::new(Notify::new());
        let mut entities = Vec::new();
        let mut links = Vec::new();
        for d in &cfg.devices {
            let ids = entities::Ids::new(&slugify(&d.name))
                .map_err(|e| PluginError::Config(e.to_string()))?;
            entities.extend(ids.descs(&d.name));
            links.push(Link::new(d.clone(), ids, changed.clone()));
        }
        let env_interval = self
            .timings
            .environment_interval
            .unwrap_or(Duration::from_secs(cfg.environment_interval_secs));
        let silence = self
            .timings
            .silence
            .unwrap_or_else(|| (env_interval * 3).max(Duration::from_secs(90)));
        let secrets = cfg.devices.iter().map(|d| d.credential.clone()).collect();
        let settings = Settings {
            timings: self.timings,
            env_interval,
            silence,
            protocol: cfg.mqtt_version.protocol(),
            unit: cfg.temperature_unit,
            redact: Redactor::new(secrets),
        };
        self.inner = Some(Arc::new(Inner {
            links,
            settings,
            changed,
        }));
        let mut actions: Vec<ActionDesc> = ENTITY_ACTIONS
            .iter()
            .map(|(d, n)| ActionDesc::entity(d, n))
            .collect();
        actions.push(ActionDesc::service("dyson", "refresh"));
        Ok(Setup { entities, actions })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let inner = self.inner()?.clone();
        // No publish before the first connection attempt: the states restored from `lar.db`
        // stay until the device answers (about half a second) or the attempt fails, which
        // publishes `unavailable`. Publishing the empty cache here left a one-second gap in
        // every entity's history at each restart.
        let links = join_all(inner.links.iter().map(|l| l.run(&ctx, &inner.settings)));
        tokio::join!(links, inner.health_loop(&ctx));
        Ok(())
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        let inner = self.inner()?;
        let key = (call.domain.as_str(), call.name.as_str());
        if key == ("dyson", "refresh") {
            inner.refresh(ctx).await
        } else if ENTITY_ACTIONS.contains(&key) {
            inner.entity_action(ctx, &call).await
        } else {
            Err(PluginError::UnknownAction(format!("{}.{}", key.0, key.1)))
        }
    }
}
