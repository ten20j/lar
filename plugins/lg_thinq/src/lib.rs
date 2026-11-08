//! The LG ThinQ Connect integration (Phase 1 plan section 5.8): `lg_thinq.refresh` and
//! `select.select_option` for dryers and washers.
//!
//! References:
//! - The official SDK, <https://github.com/thinq-connect/pythinqconnect> (Apache-2.0):
//!   `thinqconnect/thinq_api.py` for the headers, endpoints and `{"response"}` / `{"error"}`
//!   envelopes, `country.py` for regions and `devices/dryer.py` for the dryer's properties.
//! - The dryer profile,
//!   <https://thinq.developer.lge.com/en/cloud/docs/thinq-connect/device-profile/Dryer>
//!   (`runState.currentState`, `remoteControlEnable.remoteControlEnabled`,
//!   `operation.dryerOperationMode` = START, STOP or POWER_OFF).

mod config;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Health, Integration,
    PluginConfig, PluginError, Redactor, Setup, UNAVAILABLE, UNKNOWN, slugify,
};
use reqwest::Method;
use reqwest::header::HeaderValue;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use tracing::{info, warn};

pub use config::{LgThinqConfig, Region};

/// The public API key every SDK request carries (`thinqconnect/const.py`).
const API_KEY: &str = "v6GFvkweNo7DK7yD3ylIZ9w52aKBU0eJ7wLXkSR3";
const DEVICE_DRYER: &str = "DEVICE_DRYER";
const DEVICE_WASHER: &str = "DEVICE_WASHER";
/// What the select entity offers; each is sent upper-cased as the operation mode.
const OPTIONS: [&str; 3] = ["start", "stop", "power_off"];
/// kv key holding the stable `x-client-id`.
const CLIENT_ID_KEY: &str = "client_id";
/// Per request, well inside the engine's 30 s call timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// After a command, how often and for how long to look for the appliance's state to change.
const ACTION_POLL_EVERY: Duration = Duration::from_secs(5);
const ACTION_POLL_FOR: Duration = Duration::from_secs(120);
/// Consecutive failed requests before health goes `Down`.
const DOWN_AFTER: u32 = 3;

/// LG appliances through the ThinQ Connect cloud.
pub struct LgThinq {
    core: Option<Arc<Core>>,
    request_timeout: Duration,
    action_poll_every: Duration,
    action_poll_for: Duration,
}

impl Default for LgThinq {
    fn default() -> Self {
        Self {
            core: None,
            request_timeout: REQUEST_TIMEOUT,
            action_poll_every: ACTION_POLL_EVERY,
            action_poll_for: ACTION_POLL_FOR,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dryer,
    Washer,
}

impl Kind {
    /// The control property that carries START, STOP or POWER_OFF.
    fn mode_key(self) -> &'static str {
        match self {
            Kind::Dryer => "dryerOperationMode",
            Kind::Washer => "washerOperationMode",
        }
    }
}

/// One appliance and the entities that show it.
#[derive(Clone)]
struct Device {
    id: String,
    kind: Kind,
    status: EntityId,
    remote: EntityId,
    select: EntityId,
    /// The last `currentState` read, lowercased; what an action waits to see change.
    last_status: Option<String>,
}

/// Everything the background tasks share, behind one `Arc`.
struct Core {
    config: LgThinqConfig,
    base: String,
    redactor: Redactor,
    request_timeout: Duration,
    action_poll_every: Duration,
    action_poll_for: Duration,
    client_id: OnceCell<String>,
    devices: Mutex<Vec<Device>>,
    failures: AtomicU32,
}

/// The `data` of a `select.select_option` call.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectData {
    option: String,
}

impl LgThinqConfig {
    /// Checks what serde can't and normalises `country`.
    fn validate(&mut self) -> Result<(), PluginError> {
        if self.access_token.trim().is_empty() {
            return Err(PluginError::Config("access_token must not be empty".into()));
        }
        self.access_token = self.access_token.trim().to_string();
        if HeaderValue::from_str(&format!("Bearer {}", self.access_token)).is_err() {
            return Err(PluginError::Config(
                "access_token contains characters that cannot be sent in a header".into(),
            ));
        }
        let country = self.country.trim().to_ascii_uppercase();
        if country.len() != 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(PluginError::Config(format!(
                "country must be a two-letter code such as US, got {:?}",
                self.country
            )));
        }
        self.country = country;
        if let Some(base) = &self.api_base {
            let base = base.trim().trim_end_matches('/');
            let host = base
                .strip_prefix("http://")
                .or_else(|| base.strip_prefix("https://"));
            if host.is_none_or(str::is_empty) {
                return Err(PluginError::Config(format!(
                    "api_base must be an http:// or https:// URL, got {base:?}"
                )));
            }
            self.api_base = Some(base.to_string());
        }
        Ok(())
    }

    /// `api_base` if set, else `https://api-{region}.lgthinq.com` (`thinq_api.py`).
    fn base_url(&self) -> String {
        match &self.api_base {
            Some(base) => base.clone(),
            None => {
                let region = match self.region {
                    Region::Aic => "aic",
                    Region::Eic => "eic",
                    Region::Kic => "kic",
                };
                format!("https://api-{region}.lgthinq.com")
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicking task must not wedge every later call.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A short reason for a transport error that cannot carry a URL or other detail.
fn error_kind(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timed out"
    } else if e.is_connect() {
        "connection failed"
    } else {
        "request failed"
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "the system random generator failed".to_string())?;
    Ok(bytes)
}

/// URL-safe base64 without padding (RFC 4648 section 5), written by hand to avoid a dependency.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        // A chunk of k bytes yields k + 1 symbols.
        for i in 0..=chunk.len() {
            let index = usize::try_from((n >> (18 - 6 * i)) & 0x3f).unwrap_or(0);
            out.push(char::from(ALPHABET[index]));
        }
    }
    out
}

/// `x-message-id`: 16 random bytes as 22 URL-safe base64 characters (`_generate_message_id`).
fn message_id() -> Result<String, String> {
    Ok(base64url(&random_bytes::<16>()?))
}

/// A version 4 UUID, for `x-client-id`.
fn uuid_v4() -> Result<String, String> {
    let mut b = random_bytes::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn other(message: String) -> PluginError {
    PluginError::Other(anyhow!(message))
}

impl Core {
    /// The stable client id: read from kv, or made and stored on first use.
    async fn client_id(&self, ctx: &Ctx) -> Result<&str, String> {
        self.client_id
            .get_or_try_init(|| async {
                let stored = ctx
                    .kv_get_json::<String>(CLIENT_ID_KEY)
                    .await
                    .map_err(|e| e.to_string())?;
                match stored {
                    Some(id) => Ok(id),
                    None => {
                        let id = uuid_v4()?;
                        ctx.kv_put_json(CLIENT_ID_KEY, &id);
                        Ok(id)
                    }
                }
            })
            .await
            .map(String::as_str)
    }

    /// One request, with health bookkeeping. Errors are `"<code>: <message>"` and redacted.
    async fn request(
        &self,
        ctx: &Ctx,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let result = self
            .send(ctx, method, path, body)
            .await
            .map_err(|e| self.redactor.apply(&e));
        match &result {
            Ok(_) => {
                self.failures.store(0, Ordering::Relaxed);
                ctx.set_health(Health::Ok);
            }
            Err(msg) => {
                let n = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(path, failures = n, error = %msg, "ThinQ request failed");
                if n >= DOWN_AFTER {
                    ctx.set_health(Health::Down(msg.clone()));
                }
            }
        }
        result
    }

    async fn send(
        &self,
        ctx: &Ctx,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let client_id = self.client_id(ctx).await?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.config.access_token))
            .map_err(|_| "access_token cannot be sent in a header".to_string())?;
        auth.set_sensitive(true);
        let control = method == Method::POST;
        let mut req = ctx
            .http()
            .request(method, format!("{}/{path}", self.base))
            .timeout(self.request_timeout)
            .header("authorization", auth)
            .header("x-country", &self.config.country)
            .header("x-message-id", message_id()?)
            .header("x-client-id", client_id)
            .header("x-api-key", API_KEY)
            .header("x-service-phase", "OP");
        if control {
            req = req.header("x-conditional-control", "true");
        }
        if let Some(body) = &body {
            req = req.json(body);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("could not reach LG ThinQ: {}", error_kind(&e)))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|_| "could not read LG ThinQ's reply".to_string())?;
        let parsed: Option<Value> = serde_json::from_str(&text).ok();
        if status.is_success() {
            return Ok(parsed
                .and_then(|mut v| v.get_mut("response").map(Value::take))
                .unwrap_or(Value::Null));
        }
        let error = parsed.as_ref().and_then(|v| v.get("error"));
        let field = |name: &str| error.and_then(|e| e.get(name)).and_then(Value::as_str);
        Err(match (field("code"), field("message")) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (Some(code), None) => code.to_string(),
            _ => format!("HTTP {status}"),
        })
    }

    fn publish(&self, ctx: &Ctx, entity: &EntityId, state: &str, attributes: Attributes) {
        if let Err(e) = ctx.publish(entity, state, attributes) {
            warn!(%entity, error = %e, "could not publish");
        }
    }

    fn select_attributes() -> Attributes {
        let mut attrs = Attributes::new();
        attrs.insert("options".into(), json!(OPTIONS));
        attrs
    }

    /// Lists the appliances and declares entities for the dryers and washers. Does nothing if
    /// that already happened (the supervisor may restart `run`).
    async fn discover(&self, ctx: &Ctx) -> Result<(), PluginError> {
        if !lock(&self.devices).is_empty() {
            return Ok(());
        }
        let list = self
            .request(ctx, Method::GET, "devices", None)
            .await
            .map_err(other)?;
        let items = list
            .as_array()
            .ok_or_else(|| other("the device list was not a list".into()))?;
        let mut prefixes = HashSet::new();
        let mut devices = Vec::new();
        let mut descs = Vec::new();
        for item in items {
            let info = &item["deviceInfo"];
            let device_type = info["deviceType"].as_str().unwrap_or_default();
            let alias = info["alias"].as_str().unwrap_or_default();
            let (Some(id), Some(kind)) = (
                item["deviceId"].as_str(),
                match device_type {
                    DEVICE_DRYER => Some(Kind::Dryer),
                    DEVICE_WASHER => Some(Kind::Washer),
                    _ => None,
                },
            ) else {
                info!(
                    device_type,
                    alias, "skipping an LG appliance Lar doesn't handle"
                );
                continue;
            };
            let base = slugify(alias);
            let mut prefix = base.clone();
            let mut n = 2;
            while !prefixes.insert(prefix.clone()) {
                prefix = format!("{base}_{n}");
                n += 1;
            }
            let entity = |domain: &str, suffix: &str| {
                EntityId::new(format!("{domain}.{prefix}_{suffix}"))
                    .map_err(|e| other(e.to_string()))
            };
            let device = Device {
                id: id.to_string(),
                kind,
                status: entity("sensor", "current_status")?,
                remote: entity("binary_sensor", "remote_start")?,
                select: entity("select", "operation")?,
                last_status: None,
            };
            for (id, what) in [
                (&device.status, "current status"),
                (&device.remote, "remote start"),
                (&device.select, "operation"),
            ] {
                descs.push(EntityDesc {
                    id: id.clone(),
                    name: Some(format!("{alias} {what}")),
                });
            }
            devices.push(device);
        }
        ctx.add_entities(&descs).map_err(|e| other(e.to_string()))?;
        for d in &devices {
            self.publish(ctx, &d.select, UNKNOWN, Self::select_attributes());
        }
        *lock(&self.devices) = devices;
        Ok(())
    }

    /// Reads one appliance's state and publishes it; on failure its entities go `unavailable`.
    /// Returns the new `currentState`, lowercased.
    async fn refresh_one(&self, ctx: &Ctx, device: &Device) -> Result<String, String> {
        let path = format!("devices/{}/state", device.id);
        let result = match self.request(ctx, Method::GET, &path, None).await {
            // Some devices answer a list with one dict per location; the first is the one we want.
            Ok(Value::Array(mut list)) if !list.is_empty() => Ok(list.swap_remove(0)),
            Ok(Value::Array(_)) => Err("the appliance's state was an empty list".to_string()),
            Ok(state) => Ok(state),
            Err(e) => Err(e),
        };
        match result {
            Ok(state) => {
                let status = state["runState"]["currentState"]
                    .as_str()
                    .map_or_else(|| UNKNOWN.to_string(), str::to_lowercase);
                let remote = match state["remoteControlEnable"]["remoteControlEnabled"].as_bool() {
                    Some(true) => "on",
                    Some(false) => "off",
                    None => UNKNOWN,
                };
                self.publish(ctx, &device.status, &status, Attributes::new());
                self.publish(ctx, &device.remote, remote, Attributes::new());
                self.publish(ctx, &device.select, UNKNOWN, Self::select_attributes());
                if let Some(d) = lock(&self.devices).iter_mut().find(|d| d.id == device.id) {
                    d.last_status = Some(status.clone());
                }
                Ok(status)
            }
            Err(e) => {
                self.publish(ctx, &device.status, UNAVAILABLE, Attributes::new());
                self.publish(ctx, &device.remote, UNAVAILABLE, Attributes::new());
                self.publish(ctx, &device.select, UNAVAILABLE, Self::select_attributes());
                Err(e)
            }
        }
    }

    /// Refreshes every appliance; returns the first error after trying them all.
    async fn refresh_all(&self, ctx: &Ctx) -> Result<(), String> {
        let devices = lock(&self.devices).clone();
        let mut first_error = None;
        for device in &devices {
            if let Err(e) = self.refresh_one(ctx, device).await {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// After a command, polls until the appliance's state changes, the budget runs out or the
    /// plugin is cancelled. Runs in the background so the action can return at once.
    fn watch(self: &Arc<Self>, ctx: &Ctx, device: Device) {
        let core = Arc::clone(self);
        let ctx = ctx.clone();
        let before = device.last_status.clone();
        tokio::spawn(async move {
            let every = core.action_poll_every.max(Duration::from_millis(1));
            let polls = core.action_poll_for.as_millis() / every.as_millis();
            for _ in 0..polls {
                tokio::select! {
                    () = ctx.cancelled() => return,
                    () = tokio::time::sleep(every) => {}
                }
                match core.refresh_one(&ctx, &device).await {
                    Ok(status) if Some(&status) != before.as_ref() => return,
                    Ok(_) => {}
                    Err(e) => warn!(error = %e, "polling after a command failed"),
                }
            }
        });
    }
}

impl LgThinq {
    fn core(&self) -> Result<&Arc<Core>, PluginError> {
        self.core
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }

    async fn select_option(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        let core = self.core()?;
        let data: SelectData =
            serde_json::from_value(call.data).map_err(|e| PluginError::BadData(e.to_string()))?;
        let option = data.option.trim().to_lowercase();
        if !OPTIONS.contains(&option.as_str()) {
            return Err(PluginError::BadData(format!(
                "option must be one of {}, got {:?}",
                OPTIONS.join(", "),
                data.option
            )));
        }
        if call.target.is_empty() {
            return Err(PluginError::BadData(
                "select.select_option needs a target".into(),
            ));
        }
        let devices = lock(&core.devices).clone();
        let mut targets = Vec::new();
        for target in &call.target {
            let device = devices
                .iter()
                .find(|d| &d.select == target)
                .ok_or_else(|| PluginError::BadData(format!("{target} is not an LG appliance")))?;
            targets.push(device.clone());
        }
        for device in targets {
            let body = json!({"operation": {device.kind.mode_key(): option.to_uppercase()}});
            let path = format!("devices/{}/control", device.id);
            core.request(ctx, Method::POST, &path, Some(body))
                .await
                .map_err(other)?;
            core.watch(ctx, device);
        }
        Ok(Value::Null)
    }
}

#[async_trait]
impl Integration for LgThinq {
    fn domain(&self) -> &'static str {
        "lg_thinq"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(LgThinqConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut parsed: LgThinqConfig = config.parse()?;
        parsed.validate()?;
        self.core = Some(Arc::new(Core {
            base: parsed.base_url(),
            redactor: Redactor::new(vec![parsed.access_token.clone()]),
            config: parsed,
            request_timeout: self.request_timeout,
            action_poll_every: self.action_poll_every,
            action_poll_for: self.action_poll_for,
            client_id: OnceCell::new(),
            devices: Mutex::new(Vec::new()),
            failures: AtomicU32::new(0),
        }));
        Ok(Setup {
            entities: vec![],
            actions: vec![
                ActionDesc::service("lg_thinq", "refresh"),
                ActionDesc::entity("select", "select_option"),
            ],
        })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let core = Arc::clone(self.core()?);
        tokio::select! {
            () = ctx.cancelled() => return Ok(()),
            found = core.discover(&ctx) => found?,
        }
        tokio::select! {
            () = ctx.cancelled() => return Ok(()),
            read = core.refresh_all(&ctx) => {
                if let Err(e) = read {
                    warn!(error = %e, "first read of the appliances failed");
                }
            }
        }
        if core.config.poll_interval_secs == 0 {
            ctx.cancelled().await;
            return Ok(());
        }
        let every = Duration::from_secs(core.config.poll_interval_secs);
        loop {
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                () = tokio::time::sleep(every) => {}
            }
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                read = core.refresh_all(&ctx) => {
                    if let Err(e) = read {
                        warn!(error = %e, "background read of the appliances failed");
                    }
                }
            }
        }
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        match (call.domain.as_str(), call.name.as_str()) {
            ("lg_thinq", "refresh") => {
                let core = self.core()?;
                let count = lock(&core.devices).len();
                if count == 0 {
                    return Err(other("no appliances found yet; try again shortly".into()));
                }
                core.refresh_all(ctx).await.map_err(other)?;
                Ok(json!({"devices": count}))
            }
            ("select", "select_option") => self.select_option(ctx, call).await,
            _ => Err(PluginError::UnknownAction(format!(
                "{}.{}",
                call.domain, call.name
            ))),
        }
    }
}
