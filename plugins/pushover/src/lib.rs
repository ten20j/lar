//! The Pushover integration (Phase 1 plan section 5.8): the `notify.pushover` action.
//!
//! References: <https://pushover.net/api> (message fields, limits, priority 2 rules and the
//! "4xx: don't retry, 5xx: retry no sooner than 5 s" guidance).

mod config;
#[cfg(test)]
mod tests;

use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Ctx, Health, Integration, PluginConfig, PluginError, Redactor, Setup,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::warn;

pub use config::{DEFAULT_API_BASE, PushoverConfig};

const MAX_MESSAGE_CHARS: usize = 1024;
const MAX_TITLE_CHARS: usize = 250;
const MIN_RETRY: u32 = 30;
const MAX_EXPIRE: u32 = 10_800;
const DEFAULT_RETRY: u32 = 60;
const DEFAULT_EXPIRE: u32 = 3_600;
/// Per request. Three of these plus two pauses is 28 s, inside the engine's 30 s call timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
/// Pushover asks for no retry sooner than this after a 5xx.
const RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_ATTEMPTS: u32 = 3;

/// Push notifications through pushover.net.
pub struct Pushover {
    config: Option<PushoverConfig>,
    redactor: Redactor,
    request_timeout: Duration,
    retry_delay: Duration,
}

impl Default for Pushover {
    fn default() -> Self {
        Self {
            config: None,
            redactor: Redactor::default(),
            request_timeout: REQUEST_TIMEOUT,
            retry_delay: RETRY_DELAY,
        }
    }
}

/// The `data` of a `notify.pushover` call.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifyData {
    message: String,
    title: Option<String>,
    priority: Option<i64>,
    sound: Option<String>,
    url: Option<String>,
    url_title: Option<String>,
    ttl: Option<u64>,
    retry: Option<u32>,
    expire: Option<u32>,
    device: Option<String>,
    #[serde(default)]
    html: bool,
}

impl PushoverConfig {
    /// Checks what serde can't, and normalises `api_base` and empty optional strings.
    fn validate(&mut self) -> Result<(), PluginError> {
        if self.token.trim().is_empty() {
            return Err(PluginError::Config("token must not be empty".into()));
        }
        if self.user.trim().is_empty() {
            return Err(PluginError::Config("user must not be empty".into()));
        }
        let base = self.api_base.trim().trim_end_matches('/');
        let host = base
            .strip_prefix("http://")
            .or_else(|| base.strip_prefix("https://"));
        if host.is_none_or(str::is_empty) {
            return Err(PluginError::Config(format!(
                "api_base must be an http:// or https:// URL, got {:?}",
                self.api_base
            )));
        }
        self.api_base = base.to_string();
        // The form says "leave empty", and an empty string would be sent as an empty field.
        self.device = self.device.take().filter(|s| !s.trim().is_empty());
        self.sound = self.sound.take().filter(|s| !s.trim().is_empty());
        Ok(())
    }
}

/// The first `max` characters of `text`, never splitting a character.
fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The form fields to send, with limits applied and the config's defaults filled in.
fn build_form(
    config: &PushoverConfig,
    data: NotifyData,
) -> Result<Vec<(&'static str, String)>, PluginError> {
    if data.message.is_empty() {
        return Err(PluginError::BadData("message must not be empty".into()));
    }
    let priority = data.priority.unwrap_or(0);
    if !(-2..=2).contains(&priority) {
        return Err(PluginError::BadData(format!(
            "priority must be -2 to 2, got {priority}"
        )));
    }
    let mut form = vec![
        ("token", config.token.clone()),
        ("user", config.user.clone()),
        ("message", truncate(&data.message, MAX_MESSAGE_CHARS)),
    ];
    let mut push = |key: &'static str, value: Option<String>| {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            form.push((key, v));
        }
    };
    push("title", data.title.map(|t| truncate(&t, MAX_TITLE_CHARS)));
    if priority != 0 {
        push("priority", Some(priority.to_string()));
    }
    push("sound", data.sound.or_else(|| config.sound.clone()));
    push("device", data.device.or_else(|| config.device.clone()));
    push("url", data.url);
    push("url_title", data.url_title);
    push("ttl", data.ttl.map(|t| t.to_string()));
    if priority == 2 {
        let retry = data
            .retry
            .unwrap_or(DEFAULT_RETRY)
            .clamp(MIN_RETRY, MAX_EXPIRE);
        let expire = data.expire.unwrap_or(DEFAULT_EXPIRE).clamp(1, MAX_EXPIRE);
        push("retry", Some(retry.to_string()));
        push("expire", Some(expire.to_string()));
    }
    if data.html {
        push("html", Some("1".into()));
    }
    Ok(form)
}

/// A 4xx body's `errors` list joined up, or a short snippet when it isn't Pushover's JSON.
fn describe_rejection(status: reqwest::StatusCode, body: &str) -> String {
    let listed = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("errors").cloned())
        .and_then(|e| e.as_array().cloned())
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|s| !s.is_empty());
    let detail = listed.unwrap_or_else(|| truncate(body.trim(), 200));
    format!("Pushover rejected the message (HTTP {status}): {detail}")
}

impl Pushover {
    /// One attempt. `Ok(Ok(reply))` is a delivered message, `Ok(Err(..))` a final rejection and
    /// `Err(..)` something worth retrying.
    async fn attempt(
        &self,
        ctx: &Ctx,
        config: &PushoverConfig,
        form: &[(&'static str, String)],
    ) -> Result<Result<Value, String>, String> {
        let url = format!("{}/1/messages.json", config.api_base);
        let resp = ctx
            .http()
            .post(url)
            .timeout(self.request_timeout)
            .form(form)
            .send()
            .await
            .map_err(|e| format!("could not reach Pushover: {}", error_kind(&e)))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(format!("Pushover answered HTTP {status}"));
        }
        if !status.is_success() {
            return Ok(Err(describe_rejection(status, &body)));
        }
        match serde_json::from_str::<Value>(&body) {
            Ok(v) if v.get("status").and_then(Value::as_i64) == Some(1) => {
                let mut out = json!({"request": v.get("request").cloned().unwrap_or(Value::Null)});
                if let (Some(obj), Some(r)) = (out.as_object_mut(), v.get("receipt")) {
                    obj.insert("receipt".into(), r.clone());
                }
                Ok(Ok(out))
            }
            _ => Ok(Err(describe_rejection(status, &body))),
        }
    }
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

#[async_trait]
impl Integration for Pushover {
    fn domain(&self) -> &'static str {
        "pushover"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(PushoverConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut parsed: PushoverConfig = config.parse()?;
        parsed.validate()?;
        self.redactor = Redactor::new(vec![parsed.token.clone(), parsed.user.clone()]);
        self.config = Some(parsed);
        Ok(Setup {
            entities: vec![],
            actions: vec![ActionDesc::service("notify", "pushover")],
        })
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        if call.domain != "notify" || call.name != "pushover" {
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
        let form = build_form(config, data)?;

        let mut last = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            match self.attempt(ctx, config, &form).await {
                Ok(Ok(reply)) => {
                    ctx.set_health(Health::Ok);
                    return Ok(reply);
                }
                Ok(Err(rejection)) => {
                    let msg = self.redactor.apply(&rejection);
                    ctx.set_health(Health::Degraded(msg.clone()));
                    return Err(PluginError::Other(anyhow!(msg)));
                }
                Err(retryable) => {
                    last = self.redactor.apply(&retryable);
                    warn!(attempt, error = %last, "pushover send failed");
                }
            }
            if attempt < MAX_ATTEMPTS {
                tokio::select! {
                    () = ctx.cancelled() => {
                        return Err(PluginError::Other(anyhow!("cancelled while retrying")));
                    }
                    () = tokio::time::sleep(self.retry_delay) => {}
                }
            }
        }
        let msg = format!("Pushover send failed after {MAX_ATTEMPTS} attempts: {last}");
        ctx.set_health(Health::Degraded(msg.clone()));
        Err(PluginError::Other(anyhow!(msg)))
    }
}
