//! The LG ThinQ Connect mock: devices, state and control.
//!
//! Modelled on the official SDK, <https://github.com/thinq-connect/pythinqconnect> (Apache-2.0;
//! `thinqconnect/thinq_api.py` for headers, endpoints and the `{"response"}` / `{"error"}`
//! envelopes) and the dryer profile,
//! <https://thinq.developer.lge.com/en/cloud/docs/thinq-connect/device-profile/Dryer>.
//!
//! Every request is checked for the headers the real API requires and answered with a 400 and a
//! clear message when one is missing or malformed. The default device is one dryer, alias
//! "Dryer", remote control on, state `INITIAL`. A `START` command moves it to `RUNNING` after
//! the run delay. Hooks steer the mock and a request log shows what the plugin sent.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

/// The public API key the SDK sends in `x-api-key` (`thinqconnect/const.py`).
pub const API_KEY: &str = "v6GFvkweNo7DK7yD3ylIZ9w52aKBU0eJ7wLXkSR3";
/// The id of the dryer the mock starts with.
pub const DRYER_ID: &str = "dryer-1";

/// One request the mock saw.
#[derive(Clone, Debug)]
pub struct RequestRecord {
    /// `GET` or `POST`.
    pub method: String,
    /// The path under `/thinq`, for example `/devices/dryer-1/state`.
    pub path: String,
    /// Header names (lowercase) to values. The `authorization` value is kept as sent.
    pub headers: BTreeMap<String, String>,
    /// The JSON body of a control request.
    pub body: Option<Value>,
}

struct Device {
    id: String,
    device_type: String,
    alias: String,
    remote: bool,
    state: String,
    /// Bumped by every control command so a late `RUNNING` transition can tell it was overtaken.
    epoch: u64,
}

struct Inner {
    devices: Vec<Device>,
    /// Accepted token; `None` accepts any non-empty one.
    token: Option<String>,
    run_delay: Duration,
    fail_remaining: u32,
    fail_status: u16,
    list_shape: bool,
    requests: Vec<RequestRecord>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            devices: vec![Device {
                id: DRYER_ID.into(),
                device_type: "DEVICE_DRYER".into(),
                alias: "Dryer".into(),
                remote: true,
                state: "INITIAL".into(),
                epoch: 0,
            }],
            token: None,
            run_delay: Duration::from_secs(1),
            fail_remaining: 0,
            fail_status: 500,
            list_shape: false,
            requests: Vec::new(),
        }
    }
}

/// Test hooks for the ThinQ mock.
#[derive(Clone, Default)]
pub struct Handle(Arc<Mutex<Inner>>);

impl Handle {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking test thread must not hide what was recorded.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only this personal access token is accepted; anything else gets a 401 (code 1103).
    pub fn set_token(&self, token: &str) {
        self.lock().token = Some(token.to_string());
    }

    /// Turns remote control on or off on the first device (the dryer).
    pub fn set_remote(&self, on: bool) {
        if let Some(d) = self.lock().devices.first_mut() {
            d.remote = on;
        }
    }

    /// Forces the first device's `currentState`, for example `"END"`.
    pub fn set_state(&self, state: &str) {
        if let Some(d) = self.lock().devices.first_mut() {
            d.state = state.to_string();
            d.epoch += 1;
        }
    }

    /// The first device's current `currentState`.
    pub fn state(&self) -> String {
        self.lock()
            .devices
            .first()
            .map(|d| d.state.clone())
            .unwrap_or_default()
    }

    /// How long a `START` takes to reach `RUNNING`. Default 1 s.
    pub fn set_run_delay(&self, delay: Duration) {
        self.lock().run_delay = delay;
    }

    /// Answers the next `n` requests that pass header checks with `status` and an error body.
    pub fn fail_next(&self, n: u32, status: u16) {
        let mut inner = self.lock();
        inner.fail_remaining = n;
        inner.fail_status = status;
    }

    /// While set, `state` answers a list holding one dict instead of a bare dict, the other shape
    /// the API uses (one entry per location).
    pub fn set_list_shape(&self, on: bool) {
        self.lock().list_shape = on;
    }

    /// Adds another device. `device_type` is for example `DEVICE_WASHER`; its remote control is
    /// on and its state `INITIAL`.
    pub fn add_device(&self, id: &str, device_type: &str, alias: &str) {
        self.lock().devices.push(Device {
            id: id.into(),
            device_type: device_type.into(),
            alias: alias.into(),
            remote: true,
            state: "INITIAL".into(),
            epoch: 0,
        });
    }

    /// Every request seen so far, oldest first, including rejected ones.
    pub fn requests(&self) -> Vec<RequestRecord> {
        self.lock().requests.clone()
    }
}

/// The mock's routes, served under `/thinq`.
pub fn router(h: Handle) -> Router {
    Router::new()
        .route("/devices", get(devices))
        .route("/devices/{id}/state", get(state))
        .route("/devices/{id}/profile", get(profile))
        .route("/devices/{id}/control", post(control))
        .with_state(h)
}

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let body = json!({"error": {"code": code, "message": message.into()}});
    (status, Json(body)).into_response()
}

fn ok(response: Value) -> Response {
    Json(json!({"response": response})).into_response()
}

fn is_url_safe_base64(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// True for `8-4-4-4-12` hex digits.
fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    parts.len() == 5
        && parts
            .iter()
            .zip(lens)
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The first header problem, if any, in the wording of the API's "incorrect header" error.
fn check_headers(
    inner: &Inner,
    headers: &HeaderMap,
    control: bool,
) -> Result<(), (StatusCode, &'static str, String)> {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let bad = |msg: String| Err((StatusCode::BAD_REQUEST, "1216", msg));
    for name in [
        "authorization",
        "x-country",
        "x-message-id",
        "x-client-id",
        "x-api-key",
        "x-service-phase",
    ] {
        if get(name).is_none_or(str::is_empty) {
            return bad(format!("missing header {name}"));
        }
    }
    let message_id = get("x-message-id").unwrap_or_default();
    if message_id.len() != 22 || !is_url_safe_base64(message_id) {
        return bad(format!(
            "x-message-id must be 22 URL-safe base64 characters, got {} characters",
            message_id.len()
        ));
    }
    if !is_uuid(get("x-client-id").unwrap_or_default()) {
        return bad("x-client-id must be a UUID".into());
    }
    let country = get("x-country").unwrap_or_default();
    if country.len() != 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
        return bad("x-country must be two uppercase letters".into());
    }
    if get("x-api-key") != Some(API_KEY) {
        return bad("x-api-key is not the ThinQ Connect API key".into());
    }
    if get("x-service-phase") != Some("OP") {
        return bad("x-service-phase must be OP".into());
    }
    if control && get("x-conditional-control") != Some("true") {
        return bad("control requests need x-conditional-control: true".into());
    }
    let token = get("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .unwrap_or_default();
    let accepted = match &inner.token {
        Some(t) => token == t,
        None => !token.is_empty(),
    };
    if !accepted {
        return Err((
            StatusCode::UNAUTHORIZED,
            "1103",
            "invalid access token".into(),
        ));
    }
    Ok(())
}

/// Records the request and returns the reply to send instead of handling it, if any.
fn gate(
    inner: &mut Inner,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Option<Value>,
    control: bool,
) -> Option<Response> {
    inner.requests.push(RequestRecord {
        method: method.to_string(),
        path: uri.path().trim_start_matches("/thinq").to_string(),
        headers: headers
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect(),
        body,
    });
    if let Err((status, code, message)) = check_headers(inner, headers, control) {
        return Some(error(status, code, message));
    }
    if inner.fail_remaining > 0 {
        inner.fail_remaining -= 1;
        let status =
            StatusCode::from_u16(inner.fail_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return Some(error(status, "2000", "mock internal error"));
    }
    None
}

async fn devices(
    State(h): State<Handle>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut inner = h.lock();
    if let Some(reply) = gate(&mut inner, &method, &uri, &headers, None, false) {
        return reply;
    }
    let list: Vec<Value> = inner
        .devices
        .iter()
        .map(|d| {
            json!({
                "deviceId": d.id,
                "deviceInfo": {
                    "deviceType": d.device_type,
                    "modelName": "MOCK-MODEL",
                    "alias": d.alias,
                    "reportable": true,
                },
            })
        })
        .collect();
    ok(Value::Array(list))
}

fn state_body(d: &Device) -> Value {
    match d.device_type.as_str() {
        "DEVICE_DRYER" | "DEVICE_WASHER" => json!({
            "runState": {"currentState": d.state},
            "remoteControlEnable": {"remoteControlEnabled": d.remote},
        }),
        _ => json!({}),
    }
}

async fn state(
    State(h): State<Handle>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut inner = h.lock();
    if let Some(reply) = gate(&mut inner, &method, &uri, &headers, None, false) {
        return reply;
    }
    let Some(device) = inner.devices.iter().find(|d| d.id == id) else {
        return error(StatusCode::NOT_FOUND, "1205", "device does not exist");
    };
    let body = state_body(device);
    ok(if inner.list_shape {
        json!([body])
    } else {
        body
    })
}

async fn profile(
    State(h): State<Handle>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut inner = h.lock();
    if let Some(reply) = gate(&mut inner, &method, &uri, &headers, None, false) {
        return reply;
    }
    if !inner.devices.iter().any(|d| d.id == id) {
        return error(StatusCode::NOT_FOUND, "1205", "device does not exist");
    }
    ok(json!({"property": {}}))
}

async fn control(
    State(h): State<Handle>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut inner = h.lock();
    if let Some(reply) = gate(
        &mut inner,
        &method,
        &uri,
        &headers,
        Some(body.clone()),
        true,
    ) {
        return reply;
    }
    let run_delay = inner.run_delay;
    let Some(device) = inner.devices.iter_mut().find(|d| d.id == id) else {
        return error(StatusCode::NOT_FOUND, "1205", "device does not exist");
    };
    let key = match device.device_type.as_str() {
        "DEVICE_DRYER" => "dryerOperationMode",
        "DEVICE_WASHER" => "washerOperationMode",
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                "1220",
                "device type has no remote controls in this mock",
            );
        }
    };
    let Some(mode) = body["operation"][key].as_str() else {
        return error(
            StatusCode::BAD_REQUEST,
            "1101",
            format!("missing parameter operation.{key}"),
        );
    };
    if !["START", "STOP", "POWER_OFF"].contains(&mode) {
        return error(
            StatusCode::BAD_REQUEST,
            "1102",
            format!("unacceptable parameter {key}={mode}"),
        );
    }
    if !device.remote {
        return error(
            StatusCode::BAD_REQUEST,
            "2301",
            "command not supported while remote control is off",
        );
    }
    device.epoch += 1;
    let epoch = device.epoch;
    match mode {
        "START" => {
            let h2 = h.clone();
            let id2 = id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(run_delay).await;
                let mut inner = h2.lock();
                if let Some(d) = inner.devices.iter_mut().find(|d| d.id == id2)
                    && d.epoch == epoch
                {
                    d.state = "RUNNING".into();
                }
            });
        }
        "STOP" => device.state = "END".into(),
        _ => device.state = "POWER_OFF".into(),
    }
    ok(json!({}))
}
