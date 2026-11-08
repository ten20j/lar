//! The ntfy integration: a `notify.ntfy` action and a subscription to one topic.
//!
//! It exercises the two patterns Phase 1 integrations need: an outbound HTTP POST and a
//! long-lived event stream that must notice when it has gone stale and reconnect.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Health, Integration,
    MAX_STATE_LEN, PluginConfig, PluginError, Setup,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;
use tracing::{debug, warn};

#[cfg(test)]
mod tests;

const DEFAULT_SERVER: &str = "https://ntfy.sh";
const ENTITY: &str = "sensor.ntfy_last_message";
/// The longest wait between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// A connection that stayed up this long resets the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// A line longer than this without a newline means the server is not speaking ntfy.
const MAX_LINE_BYTES: usize = 1 << 20;
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(10);

fn default_server() -> String {
    DEFAULT_SERVER.to_string()
}

fn default_true() -> bool {
    true
}

fn default_idle_timeout() -> u64 {
    120
}

/// The contents of `plugins/ntfy.yaml`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NtfyConfig {
    /// The ntfy server's base URL (http or https).
    #[serde(default = "default_server")]
    pub server: String,
    /// The topic to publish to and subscribe to.
    pub topic: String,
    /// Whether to subscribe to the topic and keep `sensor.ntfy_last_message` up to date.
    #[serde(default = "default_true")]
    pub subscribe: bool,
    /// Reconnect if nothing (keepalives included) arrives for this many seconds.
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
}

impl NtfyConfig {
    fn validate(&mut self) -> Result<(), PluginError> {
        let server = self.server.trim().trim_end_matches('/');
        let host = server
            .strip_prefix("http://")
            .or_else(|| server.strip_prefix("https://"));
        if host.is_none_or(str::is_empty) {
            return Err(PluginError::Config(format!(
                "server must be an http:// or https:// URL, got {:?}",
                self.server
            )));
        }
        self.server = server.to_string();
        if self.topic.is_empty()
            || self.topic.contains(['/', '?', '#'])
            || self.topic.contains(char::is_whitespace)
        {
            return Err(PluginError::Config(
                "topic must be non-empty and contain no '/', '?', '#' or whitespace".into(),
            ));
        }
        if self.idle_timeout_secs == 0 {
            return Err(PluginError::Config(
                "idle_timeout_secs must be at least 1".into(),
            ));
        }
        Ok(())
    }
}

/// Publishes to and subscribes from an ntfy topic.
pub struct Ntfy {
    config: Option<NtfyConfig>,
    backoff_base: Duration,
}

impl Default for Ntfy {
    fn default() -> Self {
        Self {
            config: None,
            backoff_base: Duration::from_secs(1),
        }
    }
}

fn entity_id() -> Result<EntityId, PluginError> {
    EntityId::new(ENTITY).map_err(|e| PluginError::Other(e.into()))
}

#[async_trait]
impl Integration for Ntfy {
    fn domain(&self) -> &'static str {
        "ntfy"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(NtfyConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut parsed: NtfyConfig = config.parse()?;
        parsed.validate()?;
        self.config = Some(parsed);
        Ok(Setup {
            entities: vec![EntityDesc {
                id: entity_id()?,
                name: Some("ntfy last message".into()),
            }],
            actions: vec![ActionDesc {
                domain: "notify".into(),
                name: "ntfy".into(),
            }],
        })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let config = self
            .config
            .as_ref()
            .ok_or_else(|| PluginError::Config("run called before setup".into()))?;
        if !config.subscribe {
            ctx.cancelled().await;
            return Ok(());
        }
        let entity = entity_id()?;
        let mut last_id: Option<String> = None;
        let mut attempt: u32 = 0;
        loop {
            let started = Instant::now();
            let outcome = tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                r = read_stream(config, &ctx, &entity, &mut last_id) => r,
            };
            if ctx.is_cancelled() {
                return Ok(());
            }
            if started.elapsed() >= STABLE_AFTER {
                attempt = 0;
            }
            let delay = backoff_delay(self.backoff_base, attempt, jitter_fraction());
            attempt = attempt.saturating_add(1);
            let reason = outcome.err().unwrap_or_default();
            warn!(%reason, ?delay, "ntfy stream lost; reconnecting");
            ctx.set_health(Health::Degraded("reconnecting".into()));
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        if call.domain != "notify" || call.name != "ntfy" {
            return Err(PluginError::UnknownAction(format!(
                "{}.{}",
                call.domain, call.name
            )));
        }
        let config = self
            .config
            .as_ref()
            .ok_or_else(|| PluginError::Config("call before setup".into()))?;
        let data: NotifyData =
            serde_json::from_value(call.data).map_err(|e| PluginError::BadData(e.to_string()))?;
        if let Some(p) = data.priority
            && !(1..=5).contains(&p)
        {
            return Err(PluginError::BadData(format!(
                "priority must be 1 to 5, got {p}"
            )));
        }
        let mut body = json!({"topic": config.topic, "message": data.message});
        if let Some(obj) = body.as_object_mut() {
            if let Some(t) = data.title {
                obj.insert("title".into(), t.into());
            }
            if let Some(p) = data.priority {
                obj.insert("priority".into(), p.into());
            }
            if let Some(tags) = data.tags {
                obj.insert("tags".into(), tags.into());
            }
        }
        let resp = ctx
            .http()
            .post(&config.server)
            .timeout(PUBLISH_TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|e| PluginError::Other(anyhow::anyhow!("ntfy publish failed: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let snippet: String = text.chars().take(200).collect();
            return Err(PluginError::Other(anyhow::anyhow!(
                "ntfy publish failed: HTTP {status}: {snippet}"
            )));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| PluginError::Other(anyhow::anyhow!("ntfy reply was not JSON: {e}")))
    }
}

/// The `data` of a `notify.ntfy` call.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifyData {
    message: String,
    title: Option<String>,
    priority: Option<i64>,
    tags: Option<Vec<String>>,
}

/// The fields of an ntfy stream event that Lar reads; other fields are ignored.
#[derive(Deserialize)]
struct StreamEvent {
    event: String,
    id: Option<String>,
    time: Option<i64>,
    message: Option<String>,
    title: Option<String>,
    priority: Option<i64>,
    tags: Option<Vec<String>>,
}

/// Exponential backoff from `base`, capped at five minutes, with +-20 % jitter.
/// `fraction` is in `0.0..1.0`.
fn backoff_delay(base: Duration, attempt: u32, fraction: f64) -> Duration {
    let raw = base
        .saturating_mul(1u32 << attempt.min(20))
        .min(MAX_BACKOFF);
    raw.mul_f64(0.8 + 0.4 * fraction.clamp(0.0, 1.0))
}

/// A pseudo-random number in `0.0..1.0` without a rand crate: std seeds each `RandomState`
/// from the OS.
fn jitter_fraction() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    // 53 bits fit a f64 mantissa exactly.
    bits as f64 / (1u64 << 53) as f64
}

/// The first `MAX_STATE_LEN` characters of `text`, never splitting a character.
fn truncate_state(text: &str) -> String {
    text.chars().take(MAX_STATE_LEN).collect()
}

/// An id is sent back in `?since=`, so only pass on ones that need no URL escaping.
fn is_url_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// One connection: returns when the stream ends, fails or goes silent; `Err` says why.
async fn read_stream(
    config: &NtfyConfig,
    ctx: &Ctx,
    entity: &EntityId,
    last_id: &mut Option<String>,
) -> Result<(), String> {
    let idle = Duration::from_secs(config.idle_timeout_secs);
    let mut url = format!("{}/{}/json", config.server, config.topic);
    if let Some(id) = last_id.as_deref() {
        url.push_str("?since=");
        url.push_str(id);
    }
    let mut resp = tokio::time::timeout(idle, ctx.http().get(&url).send())
        .await
        .map_err(|_| "timed out connecting".to_string())?
        .map_err(|e| format!("connect failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = tokio::time::timeout(idle, resp.chunk())
            .await
            .map_err(|_| format!("silent for {}s", config.idle_timeout_secs))?
            .map_err(|e| format!("read failed: {e}"))?
            .ok_or_else(|| "stream ended".to_string())?;
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            handle_line(ctx, entity, last_id, &line);
        }
        if buf.len() > MAX_LINE_BYTES {
            return Err("line too long".into());
        }
    }
}

fn handle_line(ctx: &Ctx, entity: &EntityId, last_id: &mut Option<String>, line: &[u8]) {
    let line = String::from_utf8_lossy(line);
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    let event: StreamEvent = match serde_json::from_str(line) {
        Ok(e) => e,
        Err(e) => {
            warn!(error = %e, "skipping unparseable ntfy line");
            return;
        }
    };
    match event.event.as_str() {
        "open" => ctx.set_health(Health::Ok),
        "message" => {
            if let Some(id) = event.id.as_deref().filter(|id| is_url_safe_id(id)) {
                *last_id = Some(id.to_string());
            }
            let time = event
                .time
                .and_then(|t| jiff::Timestamp::from_second(t).ok())
                .unwrap_or_else(|| ctx.now());
            let mut attrs = Attributes::new();
            attrs.insert("title".into(), json!(event.title));
            attrs.insert("priority".into(), json!(event.priority.unwrap_or(3)));
            attrs.insert("tags".into(), json!(event.tags.unwrap_or_default()));
            attrs.insert("ntfy_id".into(), json!(event.id));
            attrs.insert("time".into(), json!(time.to_string()));
            let state = truncate_state(event.message.as_deref().unwrap_or(""));
            if let Err(e) = ctx.publish(entity, state, attrs) {
                warn!(error = %e, "could not publish ntfy sensor state");
            }
        }
        "keepalive" => {}
        other => debug!(event = other, "ignoring ntfy event"),
    }
}
