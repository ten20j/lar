//! The Home Connect REST client.
//!
//! Endpoint paths, bodies and headers follow:
//! - <https://api-docs.home-connect.com/general/> (JSON media type, `data`/`error` envelopes, rate limits)
//! - <https://api-docs.home-connect.com/authorization/> (device flow: `grant_type=device_code`)
//! - <https://api-docs.home-connect.com/events/> (the event stream)
//! - <https://api-docs.home-connect.com/settings/> and <https://api-docs.home-connect.com/programs-and-options/>
//! - Home Assistant's client library, `aiohomeconnect` (MIT), for cross-checking paths and payloads.
//!
//! Every call takes the access token as an argument so the client holds no secrets and token
//! refresh stays the caller's job. Home Connect allows 50 requests a minute and 10 failing
//! requests in a row blocks the client, so nothing here retries on its own.

// Card HB is the first caller; drop this allow when it lands.
#![allow(dead_code)]

use std::fmt;
use std::time::Duration;

use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Client, Method, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::keys;

/// Home Connect's JSON media type, used for both `Accept` and `Content-Type`.
const MEDIA_TYPE: &str = "application/vnd.bsh.sdk.v1+json";
/// How long one ordinary request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// The URN form of the device grant (RFC 8628), which the mock also accepts.
pub(crate) const DEVICE_GRANT: &str = "device_code";

/// A token or code that must never reach a log: `Debug` prints a placeholder.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Secret(String);

impl Secret {
    /// Wraps a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw value, for putting in a request.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// A failed call. `status` is 0 when no HTTP reply arrived (the message is in `description`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HcError {
    /// The HTTP status, or 0 for a transport failure.
    pub status: u16,
    /// The error key, e.g. `SDK.Error.WrongDoorState`, or an OAuth code like `authorization_pending`.
    pub key: String,
    /// The human-readable description from the reply.
    pub description: String,
    /// A 429's `Retry-After`, when the server sent one.
    pub retry_after: Option<Duration>,
}

impl HcError {
    /// True for 401: the access token is expired or revoked, so refresh it.
    pub fn is_unauthorized(&self) -> bool {
        self.status == 401
    }

    /// True for 429.
    pub fn is_rate_limited(&self) -> bool {
        self.status == 429
    }

    /// True when no reply arrived at all.
    pub fn is_transport(&self) -> bool {
        self.status == 0
    }

    fn transport(e: &reqwest::Error) -> Self {
        // reqwest's Display can include the URL; there are no secrets in URLs here.
        Self {
            status: 0,
            key: "transport".into(),
            description: e.to_string(),
            retry_after: None,
        }
    }
}

impl fmt::Display for HcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Home Connect error {} {}: {}",
            self.status, self.key, self.description
        )
    }
}

impl std::error::Error for HcError {}

/// One paired appliance from `GET /api/homeappliances`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Appliance {
    /// The appliance id used in every path.
    #[serde(rename = "haId")]
    pub ha_id: String,
    /// The name the user gave it.
    #[serde(default)]
    pub name: String,
    /// The kind, e.g. `Dishwasher`.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// The brand, e.g. `Bosch`.
    #[serde(default)]
    pub brand: String,
    /// The model's VIB.
    #[serde(default)]
    pub vib: String,
    /// The model number.
    #[serde(rename = "enumber", default)]
    pub e_number: String,
    /// Whether the cloud can reach it right now.
    #[serde(default)]
    pub connected: bool,
}

/// A key with a value, as in statuses, settings and program options.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct KeyValue {
    /// The key.
    pub key: String,
    /// The value: a string, number or bool.
    #[serde(default)]
    pub value: Value,
    /// The unit, when there is one.
    #[serde(default)]
    pub unit: Option<String>,
}

/// The running (or ready-to-run) program.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct ActiveProgram {
    /// The program key.
    pub key: String,
    /// Its options.
    #[serde(default)]
    pub options: Vec<KeyValue>,
}

/// A program the appliance can start now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct AvailableProgram {
    /// The program key.
    pub key: String,
}

/// The reply to the device-authorization request.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct DeviceAuth {
    /// What to poll with.
    pub device_code: Secret,
    /// What the user types at `verification_uri`.
    pub user_code: String,
    /// Where the user signs in.
    pub verification_uri: String,
    /// The same with the code filled in, when offered.
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    /// Seconds until the code expires (300).
    pub expires_in: u64,
    /// Seconds between polls (5).
    pub interval: u64,
}

/// Tokens from the token endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Tokens {
    /// For `Authorization: Bearer`.
    pub access_token: Secret,
    /// To get the next access token; kept for good.
    #[serde(default)]
    pub refresh_token: Option<Secret>,
    /// Seconds the access token lasts (86,400).
    pub expires_in: u64,
    /// The scopes granted.
    #[serde(default)]
    pub scope: Option<String>,
}

/// One answer to polling the token endpoint.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DevicePoll {
    /// The user has not approved yet; ask again after the interval.
    Pending,
    /// Ask less often: add 5 s to the interval.
    SlowDown,
    /// Approved.
    Tokens(Tokens),
}

/// The Home Connect REST client.
#[derive(Clone)]
pub(crate) struct HcApi {
    http: Client,
    base: String,
}

impl fmt::Debug for HcApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HcApi").field("base", &self.base).finish()
    }
}

impl HcApi {
    /// A client for `base` (e.g. `https://api.home-connect.com`; a trailing slash is dropped).
    pub fn new(http: Client, base: &str) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
        }
    }

    fn api(&self, path: &str) -> String {
        format!("{}/api/homeappliances{path}", self.base)
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Response, HcError> {
        let resp = req.send().await.map_err(|e| HcError::transport(&e))?;
        if resp.status().is_success() {
            Ok(resp)
        } else {
            Err(error_from(resp).await)
        }
    }

    /// One JSON call; returns the `data` member, or `None` for an empty (204) reply.
    async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Result<Option<Value>, HcError> {
        let mut req = self
            .http
            .request(method, self.api(path))
            .timeout(REQUEST_TIMEOUT)
            .bearer_auth(token)
            .header(ACCEPT, MEDIA_TYPE)
            .header(ACCEPT_LANGUAGE, "en-US");
        if let Some(b) = body {
            req = req.header(CONTENT_TYPE, MEDIA_TYPE).body(b.to_string());
        }
        let resp = self.send(req).await?;
        let text = resp.text().await.map_err(|e| HcError::transport(&e))?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut v: Value = serde_json::from_str(&text).map_err(|e| HcError {
            status: 200,
            key: "bad_json".into(),
            description: e.to_string(),
            retry_after: None,
        })?;
        Ok(v.get_mut("data").map(Value::take))
    }

    async fn get_typed<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        token: &str,
        field: Option<&str>,
    ) -> Result<T, HcError> {
        let data = self.call(Method::GET, path, token, None).await?;
        let mut data = data.unwrap_or(Value::Null);
        let inner = match field {
            Some(f) => data.get_mut(f).map(Value::take).unwrap_or(Value::Null),
            None => data,
        };
        serde_json::from_value(inner).map_err(|e| HcError {
            status: 200,
            key: "unexpected_shape".into(),
            description: e.to_string(),
            retry_after: None,
        })
    }

    /// `GET /api/homeappliances`: every paired appliance.
    pub async fn appliances(&self, token: &str) -> Result<Vec<Appliance>, HcError> {
        self.get_typed("", token, Some("homeappliances")).await
    }

    /// `GET .../status`: door state, operation state, remote-start flags and so on.
    pub async fn status(&self, token: &str, ha_id: &str) -> Result<Vec<KeyValue>, HcError> {
        self.get_typed(&format!("/{ha_id}/status"), token, Some("status"))
            .await
    }

    /// `GET .../settings/{key}`.
    pub async fn setting(&self, token: &str, ha_id: &str, key: &str) -> Result<KeyValue, HcError> {
        self.get_typed(&format!("/{ha_id}/settings/{key}"), token, None)
            .await
    }

    /// `GET .../programs/active`; HTTP 404 (`SDK.Error.NoProgramActive`) means none, so `None`.
    pub async fn active_program(
        &self,
        token: &str,
        ha_id: &str,
    ) -> Result<Option<ActiveProgram>, HcError> {
        match self
            .get_typed(&format!("/{ha_id}/programs/active"), token, None)
            .await
        {
            Ok(p) => Ok(Some(p)),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `GET .../programs/available`.
    pub async fn available_programs(
        &self,
        token: &str,
        ha_id: &str,
    ) -> Result<Vec<AvailableProgram>, HcError> {
        self.get_typed(
            &format!("/{ha_id}/programs/available"),
            token,
            Some("programs"),
        )
        .await
    }

    /// `PUT .../settings/BSH.Common.Setting.PowerState`. Turning on can answer 504 yet still
    /// work (seen on Oct 5-7), so callers should confirm by reading the state back.
    pub async fn set_power(&self, token: &str, ha_id: &str, on: bool) -> Result<(), HcError> {
        let value = if on { keys::POWER_ON } else { keys::POWER_OFF };
        let body = json!({"data": {"key": keys::POWER_STATE, "value": value}});
        let path = format!("/{ha_id}/settings/{}", keys::POWER_STATE);
        self.call(Method::PUT, &path, token, Some(body)).await?;
        Ok(())
    }

    /// `PUT .../programs/active` with no options.
    pub async fn start_program(&self, token: &str, ha_id: &str, key: &str) -> Result<(), HcError> {
        let body = json!({"data": {"key": key, "options": []}});
        self.call(
            Method::PUT,
            &format!("/{ha_id}/programs/active"),
            token,
            Some(body),
        )
        .await?;
        Ok(())
    }

    /// `PUT .../commands/BSH.Common.Command.ResumeProgram`.
    pub async fn resume(&self, token: &str, ha_id: &str) -> Result<(), HcError> {
        let body = json!({"data": {"key": keys::RESUME_COMMAND, "value": true}});
        let path = format!("/{ha_id}/commands/{}", keys::RESUME_COMMAND);
        self.call(Method::PUT, &path, token, Some(body)).await?;
        Ok(())
    }

    /// `GET /api/homeappliances/events`. The response body is the endless event stream, so it has
    /// no overall timeout; the caller watches for silence instead.
    pub async fn events(&self, token: &str) -> Result<Response, HcError> {
        let req = self
            .http
            .get(self.api("/events"))
            .bearer_auth(token)
            .header(ACCEPT, "text/event-stream")
            .header(ACCEPT_LANGUAGE, "en-US");
        self.send(req).await
    }

    fn oauth(&self, path: &str) -> String {
        format!("{}/security/oauth/{path}", self.base)
    }

    async fn oauth_post(&self, path: &str, form: &[(&str, &str)]) -> Result<Response, HcError> {
        let req = self
            .http
            .post(self.oauth(path))
            .timeout(REQUEST_TIMEOUT)
            .header(ACCEPT, "application/json")
            .form(form);
        self.send(req).await
    }

    /// Starts the device flow: the user then opens `verification_uri` and enters `user_code`.
    pub async fn device_start(&self, client_id: &str, scope: &str) -> Result<DeviceAuth, HcError> {
        let resp = self
            .oauth_post(
                "device_authorization",
                &[("client_id", client_id), ("scope", scope)],
            )
            .await?;
        parse_json(resp).await
    }

    /// Polls the token endpoint once. `authorization_pending` and `slow_down` are normal answers;
    /// `access_denied` and `expired_token` come back as errors with that key.
    pub async fn device_poll(
        &self,
        client_id: &str,
        client_secret: &str,
        device_code: &str,
    ) -> Result<DevicePoll, HcError> {
        let form = [
            ("grant_type", DEVICE_GRANT),
            ("device_code", device_code),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ];
        match self.oauth_post("token", &form).await {
            Ok(resp) => Ok(DevicePoll::Tokens(parse_json(resp).await?)),
            Err(e) if e.key == "authorization_pending" => Ok(DevicePoll::Pending),
            Err(e) if e.key == "slow_down" => Ok(DevicePoll::SlowDown),
            Err(e) => Err(e),
        }
    }

    /// Trades a refresh token for a new access token (limit: 10 a minute, 100 a day).
    pub async fn refresh(
        &self,
        client_secret: &str,
        refresh_token: &str,
    ) -> Result<Tokens, HcError> {
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_secret", client_secret),
        ];
        parse_json(self.oauth_post("token", &form).await?).await
    }
}

async fn parse_json<T: for<'de> Deserialize<'de>>(resp: Response) -> Result<T, HcError> {
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(|e| HcError::transport(&e))?;
    serde_json::from_str(&text).map_err(|e| HcError {
        status,
        key: "unexpected_shape".into(),
        // serde's message names fields but never echoes values.
        description: e.to_string(),
        retry_after: None,
    })
}

/// Builds an [`HcError`] from a non-2xx reply. Both Home Connect's `{"error":{"key","description"}}`
/// and OAuth's `{"error":"code","error_description":"..."}` shapes are understood.
async fn error_from(resp: Response) -> HcError {
    let status = resp.status();
    let retry_after = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    let text = resp.text().await.unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let (key, description) = match &v["error"] {
        Value::Object(o) => (
            o.get("key").and_then(Value::as_str).unwrap_or_default(),
            o.get("description")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        Value::String(code) => (
            code.as_str(),
            v["error_description"].as_str().unwrap_or_default(),
        ),
        _ => ("", ""),
    };
    let key = if key.is_empty() {
        default_key(status)
    } else {
        key.to_string()
    };
    HcError {
        status: status.as_u16(),
        key,
        description: description.to_string(),
        retry_after,
    }
}

fn default_key(status: StatusCode) -> String {
    format!("http.{}", status.as_u16())
}
