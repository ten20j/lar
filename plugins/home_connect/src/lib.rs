//! The Home Connect integration (Phase 1 plan section 5.8 and card HB): sign-in, a dishwasher's
//! entities, the event stream with a silence watchdog, and `home_connect.refresh`.
//!
//! References: <https://api-docs.home-connect.com/> (authorization, events, settings, programs).
//! Why the watchdog and refresh exist: on Nov 5-7 HA's stream went quiet for 2.5 days while the
//! appliance still looked connected (plan section 2.1, D4).

mod api;
#[cfg(test)]
mod api_tests;
mod auth;
mod config;
mod entities;
mod keys;
mod sse;

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Ctx, EntityId, Health, Integration, PluginConfig, PluginError, Setup,
    slugify,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::api::{Appliance, HcApi, HcError};
use crate::auth::{Auth, Fail};
use crate::entities::{Dishwasher, Role, items_of};
use crate::sse::{SseEvent, SseParser};

pub use config::{DEFAULT_API_BASE, DEFAULT_SCOPE, HomeConnectConfig};

pub(crate) const NOT_SIGNED_IN: &str = "not signed in: press Connect on Lar's Home Connect page";
/// The longest wait between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// A session that lasted this long resets the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(60);

/// Timings that tests shorten.
#[derive(Clone, Copy)]
pub(crate) struct Timings {
    pub backoff_base: Duration,
    /// Replaces the server's device-flow poll interval.
    pub poll_interval: Option<Duration>,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            backoff_base: Duration::from_secs(2),
            poll_interval: None,
        }
    }
}

/// Shared by `run`, `call` and the sign-in poll task.
pub(crate) struct Inner {
    pub config: HomeConnectConfig,
    pub api: HcApi,
    pub auth: Auth,
    pub wake: Notify,
    pub login_task: Mutex<Option<JoinHandle<()>>>,
    pub timings: Timings,
    models: Mutex<Vec<Dishwasher>>,
}

/// Bosch/Siemens appliances through the Home Connect cloud.
#[derive(Default)]
pub struct HomeConnect {
    inner: Option<Arc<Inner>>,
    timings: Timings,
}

impl HomeConnect {
    /// Shortens the reconnect backoff and the sign-in poll interval. For tests only.
    #[doc(hidden)]
    pub fn with_test_timings(backoff_base: Duration, poll_interval: Duration) -> Self {
        Self {
            inner: None,
            timings: Timings {
                backoff_base,
                poll_interval: Some(poll_interval),
            },
        }
    }

    fn inner(&self) -> Result<&Arc<Inner>, PluginError> {
        self.inner
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }
}

fn validate(cfg: &mut HomeConnectConfig) -> Result<(), PluginError> {
    if cfg.client_id.trim().is_empty() {
        return Err(PluginError::Config("client_id must not be empty".into()));
    }
    if cfg.client_secret.trim().is_empty() {
        return Err(PluginError::Config(
            "client_secret must not be empty".into(),
        ));
    }
    if cfg.scope.trim().is_empty() {
        return Err(PluginError::Config("scope must not be empty".into()));
    }
    let base = cfg.api_base.trim().trim_end_matches('/');
    let host = base
        .strip_prefix("http://")
        .or_else(|| base.strip_prefix("https://"));
    if host.is_none_or(str::is_empty) {
        return Err(PluginError::Config(format!(
            "api_base must be an http:// or https:// URL, got {:?}",
            cfg.api_base
        )));
    }
    cfg.api_base = base.to_string();
    if cfg.stream_timeout_secs == 0 {
        return Err(PluginError::Config(
            "stream_timeout_secs must be at least 1".into(),
        ));
    }
    Ok(())
}

/// Exponential backoff from `base`, capped at five minutes, with +-20 % jitter.
fn backoff_delay(base: Duration, attempt: u32, fraction: f64) -> Duration {
    let raw = base
        .saturating_mul(1u32 << attempt.min(20))
        .min(MAX_BACKOFF);
    raw.mul_f64(0.8 + 0.4 * fraction.clamp(0.0, 1.0))
}

/// A pseudo-random number in `0.0..1.0` without a rand crate (std seeds `RandomState` from the OS).
fn jitter_fraction() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    // 53 bits fit an f64 mantissa exactly.
    bits as f64 / (1u64 << 53) as f64
}

/// The data of a STATUS, NOTIFY or EVENT frame.
#[derive(Deserialize)]
struct EventData {
    #[serde(rename = "haId")]
    ha_id: Option<String>,
}

#[derive(Deserialize)]
struct SelectData {
    option: String,
}

impl Inner {
    pub(crate) fn plugin_err(&self, f: &Fail) -> PluginError {
        PluginError::Other(anyhow!(self.auth.redact(&f.to_string())))
    }

    fn models(&self) -> MutexGuard<'_, Vec<Dishwasher>> {
        self.models.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with_model<R>(&self, ha_id: &str, f: impl FnOnce(&mut Dishwasher) -> R) -> Option<R> {
        self.models().iter_mut().find(|m| m.ha_id == ha_id).map(f)
    }

    /// Runs `f` with a valid token; after a 401 it refreshes once and tries again.
    async fn authed<T, F, Fut>(&self, ctx: &Ctx, f: F) -> Result<T, Fail>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<T, HcError>>,
    {
        let token = self.auth.access_token(ctx, &self.api, &self.config).await?;
        match f(token.expose().to_string()).await {
            Err(e) if e.is_unauthorized() => {
                self.auth
                    .refresh_after_401(ctx, &self.api, &self.config, &token)
                    .await?;
                let again = self.auth.access_token(ctx, &self.api, &self.config).await?;
                f(again.expose().to_string()).await.map_err(Fail::Api)
            }
            r => r.map_err(Fail::Api),
        }
    }

    /// Declares new dishwashers and updates `connected` for known ones.
    fn adopt(&self, ctx: &Ctx, list: &[Appliance]) -> Result<(), Fail> {
        let mut models = self.models();
        for m in models.iter_mut() {
            m.reachable = list.iter().any(|a| a.ha_id == m.ha_id);
        }
        // Appliances found now are published by `sync_one` once their status is read. Publishing
        // them here, with nothing read yet, showed every entity as `unknown` for about a second
        // after each start: a gap in their history at every restart.
        let known = models.len();
        for a in list {
            if !a.kind.eq_ignore_ascii_case("Dishwasher") {
                debug!(kind = %a.kind, name = %a.name, "unsupported Home Connect appliance type");
                continue;
            }
            if let Some(m) = models.iter_mut().find(|m| m.ha_id == a.ha_id) {
                m.connected = a.connected;
                continue;
            }
            let base = slugify(&a.name);
            let mut prefix = base.clone();
            let mut n = 2;
            while models
                .iter()
                .any(|m| m.ids.power.object_id() == format!("{prefix}_power"))
            {
                prefix = format!("{base}_{n}");
                n += 1;
            }
            let m = Dishwasher::new(&a.ha_id, &a.name, &prefix, a.connected)
                .map_err(|e| Fail::Other(e.to_string()))?;
            ctx.add_entities(&m.descs())
                .map_err(|e| Fail::Other(format!("could not add entities: {e}")))?;
            info!(name = %a.name, %prefix, "found Home Connect dishwasher");
            models.push(m);
        }
        for m in models.iter_mut().take(known) {
            m.publish(ctx);
        }
        Ok(())
    }

    fn set_all_reachable(&self, ctx: &Ctx, reachable: bool) {
        for m in self.models().iter_mut() {
            m.reachable = reachable;
            m.publish(ctx);
        }
    }

    /// Lists appliances, then reads each dishwasher's state. On failure the affected entities
    /// become `unavailable` (D4).
    async fn sync(&self, ctx: &Ctx) -> Result<(), Fail> {
        let api = &self.api;
        let list = match self
            .authed(ctx, |t| async move { api.appliances(&t).await })
            .await
        {
            Ok(l) => l,
            Err(e) => {
                self.set_all_reachable(ctx, false);
                return Err(e);
            }
        };
        self.adopt(ctx, &list)?;
        let ids: Vec<String> = self.models().iter().map(|m| m.ha_id.clone()).collect();
        let mut first = None;
        for id in ids {
            if let Err(e) = self.sync_one(ctx, &id).await {
                self.with_model(&id, |m| {
                    m.reachable = false;
                    m.publish(ctx);
                });
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Reads one appliance's status, power and active program, and publishes.
    async fn sync_one(&self, ctx: &Ctx, ha_id: &str) -> Result<(), Fail> {
        let api = &self.api;
        let Some((connected, have_programs)) =
            self.with_model(ha_id, |m| (m.connected, !m.programs.is_empty()))
        else {
            return Ok(());
        };
        if !connected {
            self.with_model(ha_id, |m| {
                m.reachable = true;
                m.publish(ctx);
            });
            return Ok(());
        }
        if !have_programs {
            // Not fatal: an appliance that is off may refuse, and a refresh tries again.
            match self
                .authed(
                    ctx,
                    |t| async move { api.available_programs(&t, ha_id).await },
                )
                .await
            {
                Ok(p) => {
                    self.with_model(ha_id, |m| m.set_programs(&p));
                }
                Err(e) if is_fatal(&e) => return Err(e),
                Err(e) => {
                    warn!(error = %self.auth.redact(&e.to_string()), "could not list programs")
                }
            }
        }
        let status = self
            .authed(ctx, |t| async move { api.status(&t, ha_id).await })
            .await?;
        let power = self
            .authed(ctx, |t| async move {
                api.setting(&t, ha_id, keys::POWER_STATE).await
            })
            .await?;
        let active = self
            .authed(ctx, |t| async move { api.active_program(&t, ha_id).await })
            .await?;
        self.with_model(ha_id, |m| {
            for item in status.iter().chain(std::iter::once(&power)) {
                m.apply(item);
            }
            match &active {
                Some(p) => {
                    m.set_active(Some(&p.key));
                    for o in &p.options {
                        m.apply(o);
                    }
                }
                None => m.set_active(None),
            }
            m.reachable = true;
            m.publish(ctx);
        });
        Ok(())
    }

    async fn handle_event(&self, ctx: &Ctx, ev: SseEvent) -> Result<bool, Fail> {
        let kind = ev.event.to_ascii_uppercase();
        let ha_of = |data: &str| -> Option<String> {
            serde_json::from_str::<EventData>(data)
                .ok()
                .and_then(|d| d.ha_id)
                .or_else(|| ev.id.clone())
        };
        match kind.as_str() {
            "KEEP-ALIVE" => {}
            "STATUS" | "NOTIFY" | "EVENT" => {
                if ev.data.trim().is_empty() {
                    return Ok(false);
                }
                let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                    warn!("skipping unparseable Home Connect event");
                    return Ok(false);
                };
                if let Some(ha_id) = ha_of(&ev.data) {
                    let items = items_of(&v);
                    self.with_model(&ha_id, |m| {
                        for i in &items {
                            m.apply(i);
                        }
                        m.publish(ctx);
                    });
                }
            }
            "CONNECTED" => {
                if let Some(ha_id) = ha_of(&ev.data) {
                    self.with_model(&ha_id, |m| {
                        m.connected = true;
                        m.publish(ctx);
                    });
                    self.sync_one(ctx, &ha_id).await?;
                }
            }
            "DISCONNECTED" => {
                if let Some(ha_id) = ha_of(&ev.data) {
                    self.with_model(&ha_id, |m| {
                        m.connected = false;
                        m.publish(ctx);
                    });
                }
            }
            "PAIRED" | "DEPAIRED" => {
                info!(event = %kind, "appliances changed; listing them again");
                return Ok(true);
            }
            other => debug!(event = other, "ignoring Home Connect event"),
        }
        Ok(false)
    }

    /// One connection. `Ok(())` means appliances changed and the loop should start over at once;
    /// every other way out is an `Err` saying why.
    async fn session(&self, ctx: &Ctx) -> Result<(), Fail> {
        let api = &self.api;
        // Subscribe before reading state, so no event falls between the two.
        let mut resp = self
            .authed(ctx, |t| async move { api.events(&t).await })
            .await?;
        self.sync(ctx).await?;
        ctx.set_health(Health::Ok);
        let limit = Duration::from_secs(self.config.stream_timeout_secs);
        let mut parser = SseParser::new();
        loop {
            let chunk = match tokio::time::timeout(limit, resp.chunk()).await {
                Err(_) => {
                    return Err(Fail::Other(format!(
                        "no data from the event stream for {}s",
                        self.config.stream_timeout_secs
                    )));
                }
                Ok(Err(e)) => return Err(Fail::Other(format!("stream read failed: {e}"))),
                Ok(Ok(None)) => return Err(Fail::Other("event stream ended".into())),
                Ok(Ok(Some(c))) => c,
            };
            let events = parser
                .feed(&chunk)
                .map_err(|e| Fail::Other(e.to_string()))?;
            for ev in events {
                if self.handle_event(ctx, ev).await? {
                    return Ok(());
                }
            }
        }
    }

    async fn run_loop(&self, ctx: Ctx) -> Result<(), PluginError> {
        let mut attempt: u32 = 0;
        loop {
            if ctx.is_cancelled() {
                return Ok(());
            }
            if !self.auth.has_tokens(&ctx).await {
                ctx.set_health(Health::Down(NOT_SIGNED_IN.into()));
                tokio::select! {
                    () = ctx.cancelled() => return Ok(()),
                    () = self.wake.notified() => {}
                }
                continue;
            }
            let started = Instant::now();
            let outcome = tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                () = self.wake.notified() => Ok(()),
                r = self.session(&ctx) => r,
            };
            let Err(fail) = outcome else {
                attempt = 0;
                continue;
            };
            if matches!(fail, Fail::NotSignedIn) {
                continue;
            }
            if started.elapsed() >= STABLE_AFTER {
                attempt = 0;
            }
            let mut delay = backoff_delay(self.timings.backoff_base, attempt, jitter_fraction());
            if let Some(ra) = fail.retry_after() {
                delay = delay.max(ra);
            }
            attempt = attempt.saturating_add(1);
            warn!(reason = %self.auth.redact(&fail.to_string()), ?delay, "Home Connect stream lost; reconnecting");
            ctx.set_health(Health::Degraded("reconnecting".into()));
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                () = self.wake.notified() => {}
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    fn find(&self, target: &EntityId, role: Role) -> Result<String, PluginError> {
        self.models()
            .iter()
            .find(|m| m.is(role, target))
            .map(|m| m.ha_id.clone())
            .ok_or_else(|| {
                PluginError::BadData(format!(
                    "{target} is not a Home Connect entity that supports this action (or appliances are not loaded yet)"
                ))
            })
    }

    async fn entity_action(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        if call.target.is_empty() {
            return Err(PluginError::BadData(format!(
                "{}.{} needs a target entity",
                call.domain, call.name
            )));
        }
        let api = &self.api;
        let fail = |f: Fail| self.plugin_err(&f);
        for target in &call.target {
            match (call.domain.as_str(), call.name.as_str()) {
                ("switch", n @ ("turn_on" | "turn_off")) => {
                    let ha_id = self.find(target, Role::Power)?;
                    let on = n == "turn_on";
                    let id = ha_id.as_str();
                    self.authed(ctx, |t| async move { api.set_power(&t, id, on).await })
                        .await
                        .map_err(fail)?;
                }
                ("select", "select_option") => {
                    let ha_id = self.find(target, Role::ActiveProgram)?;
                    let data: SelectData = serde_json::from_value(call.data.clone())
                        .map_err(|e| PluginError::BadData(e.to_string()))?;
                    let key = self
                        .with_model(&ha_id, |m| m.resolve_option(&data.option))
                        .ok_or_else(|| PluginError::BadData("unknown appliance".into()))?
                        .map_err(PluginError::BadData)?;
                    let (id, k) = (ha_id.as_str(), key.as_str());
                    self.authed(ctx, |t| async move { api.start_program(&t, id, k).await })
                        .await
                        .map_err(fail)?;
                }
                ("button", "press") => {
                    let ha_id = self.find(target, Role::Resume)?;
                    let id = ha_id.as_str();
                    self.authed(ctx, |t| async move { api.resume(&t, id).await })
                        .await
                        .map_err(fail)?;
                    let now = ctx.now().to_string();
                    self.with_model(&ha_id, |m| {
                        m.pressed(&now);
                        m.publish(ctx);
                    });
                }
                (d, n) => return Err(PluginError::UnknownAction(format!("{d}.{n}"))),
            }
        }
        Ok(Value::Null)
    }
}

/// True for errors that make the whole sync pointless (sign-in or transport problems).
fn is_fatal(f: &Fail) -> bool {
    match f {
        Fail::NotSignedIn => true,
        Fail::Api(e) => e.is_transport() || e.is_rate_limited() || e.status >= 500,
        Fail::Other(_) => false,
    }
}

#[async_trait]
impl Integration for HomeConnect {
    fn domain(&self) -> &'static str {
        "home_connect"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(HomeConnectConfig)
    }

    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut parsed: HomeConnectConfig = config.parse()?;
        validate(&mut parsed)?;
        let api = HcApi::new(ctx.http().clone(), &parsed.api_base);
        let auth = Auth::new(&parsed.client_secret);
        self.inner = Some(Arc::new(Inner {
            config: parsed,
            api,
            auth,
            wake: Notify::new(),
            login_task: Mutex::new(None),
            timings: self.timings,
            models: Mutex::new(Vec::new()),
        }));
        Ok(Setup {
            entities: vec![],
            actions: vec![
                ActionDesc::service("home_connect", "refresh"),
                ActionDesc::service("home_connect", "login"),
                ActionDesc::entity("switch", "turn_on"),
                ActionDesc::entity("switch", "turn_off"),
                ActionDesc::entity("select", "select_option"),
                ActionDesc::entity("button", "press"),
            ],
        })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let inner = self.inner()?.clone();
        let result = inner.run_loop(ctx).await;
        if let Some(h) = inner
            .login_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            h.abort();
        }
        result
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        let inner = self.inner()?;
        match (call.domain.as_str(), call.name.as_str()) {
            ("home_connect", "refresh") => {
                inner.sync(ctx).await.map_err(|f| inner.plugin_err(&f))?;
                let n = inner.models().len();
                Ok(json!({"appliances": n}))
            }
            ("home_connect", "login") => inner.login(ctx).await,
            _ => inner.entity_action(ctx, call).await,
        }
    }
}
