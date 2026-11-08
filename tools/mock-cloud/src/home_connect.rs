//! The Home Connect mock: OAuth device flow, appliances and the event stream.
//!
//! It mimics the parts of <https://api-docs.home-connect.com/> that Lar uses (authorization,
//! events, settings, programs, commands). One dishwasher is simulated; hooks on [`Handle`] steer
//! it (delays, failures, dropped streams, expired tokens) and [`Handle::requests`] logs what the
//! client sent, minus credentials.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const MEDIA_TYPE: &str = "application/vnd.bsh.sdk.v1+json";
const DEVICE_URN: &str = "urn:ietf:params:oauth:grant-type:device_code";
const OP_PREFIX: &str = "BSH.Common.EnumType.OperationState.";
const DOOR_PREFIX: &str = "BSH.Common.EnumType.DoorState.";
const POWER_KEY: &str = "BSH.Common.Setting.PowerState";
const POWER_PREFIX: &str = "BSH.Common.EnumType.PowerState.";
const PROGRAMS: [&str; 5] = [
    "Dishcare.Dishwasher.Program.Auto1",
    "Dishcare.Dishwasher.Program.Auto2",
    "Dishcare.Dishwasher.Program.Eco50",
    "Dishcare.Dishwasher.Program.Quick45",
    "Dishcare.Dishwasher.Program.NightWash",
];

/// One request the mock received. Credentials are never recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct LoggedRequest {
    /// `GET`, `PUT` or `POST`.
    pub method: String,
    /// The path below `/home_connect`.
    pub path: String,
    /// The JSON body of a PUT, or the form fields of an OAuth POST (secrets removed).
    pub body: Value,
}

struct Appliance {
    ha_id: String,
    name: String,
    connected: bool,
    power: bool,
    door: String,
    remote_start: bool,
    operation: String,
    active_program: Option<String>,
}

struct Failure {
    remaining: u32,
    status: u16,
    retry_after: Option<u64>,
}

struct Inner {
    appliances: Vec<Appliance>,
    access_tokens: HashSet<String>,
    refresh_tokens: HashSet<String>,
    device_codes: HashMap<String, u32>,
    device_pending: u32,
    device_denied: bool,
    next_id: u64,
    failure: Option<Failure>,
    streams: Vec<mpsc::UnboundedSender<String>>,
    silent: bool,
    keepalive: Duration,
    power_delay: Duration,
    run_delay: Duration,
    power_on_times_out: bool,
    log: Vec<LoggedRequest>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            appliances: vec![Appliance {
                ha_id: "BOSCH-SHX78CC5UC-68A40E000001".into(),
                name: "Dishwasher".into(),
                connected: true,
                power: false,
                door: "Closed".into(),
                remote_start: true,
                operation: "Ready".into(),
                active_program: None,
            }],
            access_tokens: HashSet::new(),
            refresh_tokens: HashSet::new(),
            device_codes: HashMap::new(),
            device_pending: 1,
            device_denied: false,
            next_id: 1,
            failure: None,
            streams: Vec::new(),
            silent: false,
            keepalive: Duration::from_secs(55),
            power_delay: Duration::from_millis(500),
            run_delay: Duration::from_millis(500),
            power_on_times_out: false,
            log: Vec::new(),
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn item(key: &str, value: Value) -> Value {
    json!({"key": key, "value": value, "timestamp": now_secs(), "level": "info", "handling": "none"})
}

impl Inner {
    fn fresh(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    /// Sends one SSE frame to every live stream (unless the mock is silent).
    fn emit(&mut self, event: &str, ha_id: &str, items: &[Value]) {
        if self.silent {
            return;
        }
        let data = json!({"haId": ha_id, "items": items});
        let frame = format!("event: {event}\ndata: {data}\nid: {ha_id}\n\n");
        self.streams.retain(|tx| tx.send(frame.clone()).is_ok());
    }

    fn set_power(&mut self, on: bool) {
        let Some(a) = self.appliances.first_mut() else {
            return;
        };
        a.power = on;
        a.operation = if on { "Ready" } else { "Inactive" }.into();
        if !on {
            a.active_program = None;
        }
        let (id, op) = (a.ha_id.clone(), a.operation.clone());
        let value = format!("{POWER_PREFIX}{}", if on { "On" } else { "Off" });
        self.emit("NOTIFY", &id, &[item(POWER_KEY, json!(value))]);
        self.emit(
            "STATUS",
            &id,
            &[item(
                "BSH.Common.Status.OperationState",
                json!(op_value(&op)),
            )],
        );
    }

    fn set_operation(&mut self, state: &str) {
        let Some(a) = self.appliances.first_mut() else {
            return;
        };
        a.operation = state.trim_start_matches(OP_PREFIX).to_string();
        if matches!(a.operation.as_str(), "Finished" | "Ready" | "Inactive") {
            a.active_program = None;
        }
        let (id, op) = (a.ha_id.clone(), a.operation.clone());
        self.emit(
            "STATUS",
            &id,
            &[item(
                "BSH.Common.Status.OperationState",
                json!(op_value(&op)),
            )],
        );
    }

    fn set_door(&mut self, door: &str) {
        let Some(a) = self.appliances.first_mut() else {
            return;
        };
        a.door = door.trim_start_matches(DOOR_PREFIX).to_string();
        let (id, door) = (a.ha_id.clone(), a.door.clone());
        self.emit(
            "STATUS",
            &id,
            &[item(
                "BSH.Common.Status.DoorState",
                json!(format!("{DOOR_PREFIX}{door}")),
            )],
        );
    }

    fn set_connected(&mut self, connected: bool) {
        let Some(a) = self.appliances.first_mut() else {
            return;
        };
        a.connected = connected;
        let id = a.ha_id.clone();
        self.emit(
            if connected {
                "CONNECTED"
            } else {
                "DISCONNECTED"
            },
            &id,
            &[],
        );
    }

    fn start_run(&mut self, program: &str) {
        let Some(a) = self.appliances.first_mut() else {
            return;
        };
        // The program may have been cancelled (or the power cut) during the delay.
        if a.active_program.as_deref() != Some(program) || !a.power {
            return;
        }
        let id = a.ha_id.clone();
        self.emit(
            "NOTIFY",
            &id,
            &[item("BSH.Common.Root.ActiveProgram", json!(program))],
        );
        self.set_operation("Run");
    }
}

fn op_value(short: &str) -> String {
    format!("{OP_PREFIX}{short}")
}

/// Test hooks for the Home Connect mock. All hooks act on the single simulated dishwasher.
#[derive(Clone, Default)]
pub struct Handle(Arc<Mutex<Inner>>);

impl Handle {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking test must not hide what was recorded.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read<T>(&self, f: impl FnOnce(&Appliance) -> T) -> Option<T> {
        self.lock().appliances.first().map(f)
    }

    /// The simulated appliance's haId.
    pub fn ha_id(&self) -> String {
        self.read(|a| a.ha_id.clone()).unwrap_or_default()
    }

    /// Sets the gap between event-stream keep-alives (default 55 s). Applies to streams opened later.
    pub fn set_keepalive(&self, every: Duration) {
        self.lock().keepalive = every.max(Duration::from_millis(1));
    }

    /// Sets how long a power-on and a program start take to show in the state (default 500 ms each).
    pub fn set_delays(&self, power_delay: Duration, run_delay: Duration) {
        let mut g = self.lock();
        g.power_delay = power_delay;
        g.run_delay = run_delay;
    }

    /// While true, a power-on request waits `power_delay`, turns the appliance on and then answers
    /// 504, as Home Connect did on Oct 5-7.
    pub fn power_on_times_out(&self, on: bool) {
        self.lock().power_on_times_out = on;
    }

    /// Ends every open event stream cleanly.
    pub fn drop_streams(&self) {
        self.lock().streams.clear();
    }

    /// Streams stay open but nothing, keep-alives included, is sent.
    pub fn go_silent(&self) {
        self.set_silent(true);
    }

    /// Turns silence on or off.
    pub fn set_silent(&self, silent: bool) {
        self.lock().silent = silent;
    }

    /// Forgets every access token, so the next API request is a 401 until a refresh.
    pub fn expire_tokens(&self) {
        self.lock().access_tokens.clear();
    }

    /// Answers the next `n` API requests with `status` and an error body.
    pub fn fail_next(&self, n: u32, status: u16) {
        self.lock().failure = Some(Failure {
            remaining: n,
            status,
            retry_after: None,
        });
    }

    /// Like [`Handle::fail_next`], with a `Retry-After` header of `seconds`.
    pub fn fail_next_retry_after(&self, n: u32, status: u16, seconds: u64) {
        self.lock().failure = Some(Failure {
            remaining: n,
            status,
            retry_after: Some(seconds),
        });
    }

    /// Sets the operation state (`Run`, `Pause`, `Finished`, ... or a full enum value) and emits a STATUS event.
    pub fn set_operation_state(&self, state: &str) {
        self.lock().set_operation(state);
    }

    /// Sets the door (`Open`, `Closed` or `Locked`) and emits a STATUS event.
    pub fn set_door(&self, door: &str) {
        self.lock().set_door(door);
    }

    /// Sets the power state immediately and emits NOTIFY and STATUS events.
    pub fn set_power(&self, on: bool) {
        self.lock().set_power(on);
    }

    /// Turns remote start permission on or off (`RemoteControlStartAllowed`).
    pub fn set_remote_start_allowed(&self, allowed: bool) {
        if let Some(a) = self.lock().appliances.first_mut() {
            a.remote_start = allowed;
        }
    }

    /// Marks the appliance as unreachable and emits DISCONNECTED.
    pub fn disconnect(&self) {
        self.lock().set_connected(false);
    }

    /// Marks the appliance as reachable again and emits CONNECTED.
    pub fn connect(&self) {
        self.lock().set_connected(true);
    }

    /// How many authorization polls answer `authorization_pending` before approval (default 1).
    pub fn set_device_pending(&self, polls: u32) {
        self.lock().device_pending = polls;
    }

    /// Makes device-flow polls fail with `access_denied`.
    pub fn deny_device_flow(&self) {
        self.lock().device_denied = true;
    }

    /// Whether the appliance is on.
    pub fn power(&self) -> bool {
        self.read(|a| a.power).unwrap_or(false)
    }

    /// The operation state in short form (`Ready`, `Run`, ...).
    pub fn operation_state(&self) -> String {
        self.read(|a| a.operation.clone()).unwrap_or_default()
    }

    /// The door in short form (`Open`, `Closed`, `Locked`).
    pub fn door(&self) -> String {
        self.read(|a| a.door.clone()).unwrap_or_default()
    }

    /// The active program's key, if any.
    pub fn active_program(&self) -> Option<String> {
        self.read(|a| a.active_program.clone()).flatten()
    }

    /// How many event streams are open right now.
    pub fn open_streams(&self) -> usize {
        let mut g = self.lock();
        g.streams.retain(|tx| !tx.is_closed());
        g.streams.len()
    }

    /// Every request received so far, oldest first.
    pub fn requests(&self) -> Vec<LoggedRequest> {
        self.lock().log.clone()
    }

    fn spawn_after(&self, delay: Duration, f: impl FnOnce(&mut Inner) + Send + 'static) {
        let h = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            f(&mut h.lock());
        });
    }
}

fn reply(status: StatusCode, body: Option<Value>) -> Response {
    let mut resp = match body {
        Some(b) => (status, b.to_string()).into_response(),
        None => status.into_response(),
    };
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(MEDIA_TYPE));
    resp
}

fn error(status: u16, key: &str, description: &str) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    reply(
        code,
        Some(json!({"error": {"key": key, "description": description}})),
    )
}

fn oauth_error(code: &str, description: &str) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        Some(json!({"error": code, "error_description": description})),
    )
}

fn data(v: Value) -> Response {
    reply(StatusCode::OK, Some(json!({"data": v})))
}

/// Logs the request, applies `fail_next`, and checks the bearer token.
fn gate(
    h: &Handle,
    method: &str,
    path: &str,
    headers: &HeaderMap,
    body: Value,
) -> Option<Response> {
    let mut g = h.lock();
    g.log.push(LoggedRequest {
        method: method.into(),
        path: path.into(),
        body,
    });
    if let Some(f) = g.failure.as_mut() {
        f.remaining = f.remaining.saturating_sub(1);
        let (status, retry) = (f.status, f.retry_after);
        if f.remaining == 0 {
            g.failure = None;
        }
        let mut resp = error(
            status,
            "mock.InjectedFailure",
            "failure injected by the test",
        );
        if let Some(secs) = retry
            && let Ok(v) = HeaderValue::from_str(&secs.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Some(resp);
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if token.is_some_and(|t| g.access_tokens.contains(t)) {
        None
    } else {
        Some(error(
            401,
            "invalid_token",
            "The access token is invalid or expired",
        ))
    }
}

fn parse_body(body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// Looks up the appliance and runs `f` on it, with the right errors for unknown or unreachable ones.
fn with_appliance(h: &Handle, ha_id: &str, f: impl FnOnce(&mut Inner) -> Response) -> Response {
    let mut g = h.lock();
    match g.appliances.iter().find(|a| a.ha_id == ha_id) {
        None => error(404, "SDK.Error.UnknownHomeAppliance", "No such appliance"),
        Some(a) if !a.connected => error(
            409,
            "SDK.Error.HomeAppliance.Connection.Initialization.Failed",
            "The appliance is offline",
        ),
        Some(_) => f(&mut g),
    }
}

async fn appliances(State(h): State<Handle>, headers: HeaderMap) -> Response {
    if let Some(r) = gate(&h, "GET", "/api/homeappliances", &headers, Value::Null) {
        return r;
    }
    let list: Vec<Value> = h
        .lock()
        .appliances
        .iter()
        .map(|a| {
            json!({"haId": a.ha_id, "name": a.name, "type": "Dishwasher", "brand": "Bosch",
                   "vib": "HCS02DWH1", "enumber": "SHX78CC5UC/68", "connected": a.connected})
        })
        .collect();
    data(json!({"homeappliances": list}))
}

async fn status(State(h): State<Handle>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let path = format!("/api/homeappliances/{id}/status");
    if let Some(r) = gate(&h, "GET", &path, &headers, Value::Null) {
        return r;
    }
    with_appliance(&h, &id, |g| {
        let a = &g.appliances[0];
        data(json!({"status": [
            {"key": "BSH.Common.Status.DoorState", "value": format!("{DOOR_PREFIX}{}", a.door)},
            {"key": "BSH.Common.Status.OperationState", "value": op_value(&a.operation)},
            {"key": "BSH.Common.Status.RemoteControlStartAllowed", "value": a.remote_start},
            {"key": "BSH.Common.Status.RemoteControlActive", "value": true},
        ]}))
    })
}

async fn get_setting(
    State(h): State<Handle>,
    Path((id, key)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/api/homeappliances/{id}/settings/{key}");
    if let Some(r) = gate(&h, "GET", &path, &headers, Value::Null) {
        return r;
    }
    with_appliance(&h, &id, |g| {
        if key != POWER_KEY {
            return error(404, "SDK.Error.UnsupportedSetting", "Unknown setting");
        }
        let on = g.appliances[0].power;
        data(
            json!({"key": POWER_KEY, "value": format!("{POWER_PREFIX}{}", if on { "On" } else { "Off" }),
                    "type": "BSH.Common.EnumType.PowerState"}),
        )
    })
}

async fn put_setting(
    State(h): State<Handle>,
    Path((id, key)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = format!("/api/homeappliances/{id}/settings/{key}");
    let json_body = parse_body(&body);
    if let Some(r) = gate(&h, "PUT", &path, &headers, json_body.clone()) {
        return r;
    }
    if key != POWER_KEY {
        return error(404, "SDK.Error.UnsupportedSetting", "Unknown setting");
    }
    let value = json_body["data"]["value"].as_str().unwrap_or_default();
    let on = value == format!("{POWER_PREFIX}On");
    if !on && value != format!("{POWER_PREFIX}Off") {
        return error(
            400,
            "SDK.Error.InvalidSettingValue",
            "Unsupported power value",
        );
    }
    let checked = with_appliance(&h, &id, |_| StatusCode::NO_CONTENT.into_response());
    if checked.status() != StatusCode::NO_CONTENT {
        return checked;
    }
    let (delay, times_out) = {
        let g = h.lock();
        (g.power_delay, g.power_on_times_out)
    };
    if !on {
        h.lock().set_power(false);
    } else if times_out {
        tokio::time::sleep(delay).await;
        h.lock().set_power(true);
        return error(
            504,
            "SDK.Error.GatewayTimeout",
            "The appliance did not answer in time",
        );
    } else {
        h.spawn_after(delay, |g| g.set_power(true));
    }
    reply(StatusCode::NO_CONTENT, None)
}

async fn get_active(
    State(h): State<Handle>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/api/homeappliances/{id}/programs/active");
    if let Some(r) = gate(&h, "GET", &path, &headers, Value::Null) {
        return r;
    }
    with_appliance(&h, &id, |g| match &g.appliances[0].active_program {
        Some(key) => data(json!({"key": key, "options": []})),
        None => error(404, "SDK.Error.NoProgramActive", "No program is active"),
    })
}

async fn put_active(
    State(h): State<Handle>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = format!("/api/homeappliances/{id}/programs/active");
    let json_body = parse_body(&body);
    if let Some(r) = gate(&h, "PUT", &path, &headers, json_body.clone()) {
        return r;
    }
    let Some(program) = json_body["data"]["key"].as_str().map(str::to_string) else {
        return error(400, "SDK.Error.InvalidBody", "data.key is required");
    };
    let run_delay = h.lock().run_delay;
    let started = with_appliance(&h, &id, |g| {
        let a = &mut g.appliances[0];
        if a.door != "Closed" {
            return error(409, "SDK.Error.WrongDoorState", "The door must be closed");
        }
        if !a.power || !a.remote_start || a.active_program.is_some() {
            return error(
                409,
                "SDK.Error.WrongOperationState",
                "The appliance cannot start a program now",
            );
        }
        a.active_program = Some(program.clone());
        StatusCode::NO_CONTENT.into_response()
    });
    if started.status() == StatusCode::NO_CONTENT {
        h.spawn_after(run_delay, move |g| g.start_run(&program));
        return reply(StatusCode::NO_CONTENT, None);
    }
    started
}

async fn available(
    State(h): State<Handle>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/api/homeappliances/{id}/programs/available");
    if let Some(r) = gate(&h, "GET", &path, &headers, Value::Null) {
        return r;
    }
    with_appliance(&h, &id, |_| {
        let programs: Vec<Value> = PROGRAMS.iter().map(|k| json!({"key": k})).collect();
        data(json!({"programs": programs}))
    })
}

async fn command(
    State(h): State<Handle>,
    Path((id, key)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = format!("/api/homeappliances/{id}/commands/{key}");
    if let Some(r) = gate(&h, "PUT", &path, &headers, parse_body(&body)) {
        return r;
    }
    if key != "BSH.Common.Command.ResumeProgram" {
        return error(404, "SDK.Error.UnsupportedCommand", "Unknown command");
    }
    with_appliance(&h, &id, |g| {
        if g.appliances[0].operation != "Pause" {
            return error(409, "SDK.Error.WrongOperationState", "Nothing is paused");
        }
        g.set_operation("Run");
        StatusCode::NO_CONTENT.into_response()
    })
}

async fn events(State(h): State<Handle>, headers: HeaderMap) -> Response {
    if let Some(r) = gate(
        &h,
        "GET",
        "/api/homeappliances/events",
        &headers,
        Value::Null,
    ) {
        return r;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let (keepalive, ha_id) = {
        let mut g = h.lock();
        g.streams.push(tx);
        (g.keepalive, g.appliances.first().map(|a| a.ha_id.clone()))
    };
    let ha_id = ha_id.unwrap_or_default();
    let start = tokio::time::Instant::now() + keepalive;
    let state = (rx, tokio::time::interval_at(start, keepalive), h);
    let stream = futures_util::stream::unfold(state, move |(mut rx, mut tick, h)| {
        let ha_id = ha_id.clone();
        async move {
            loop {
                tokio::select! {
                    // None: drop_streams() or shutdown closed the channel, which ends the body.
                    frame = rx.recv() => {
                        return frame.map(|f| (Ok::<_, Infallible>(f), (rx, tick, h)));
                    }
                    _ = tick.tick() => {
                        if !h.lock().silent {
                            let f = format!("event: KEEP-ALIVE\ndata:\nid: {ha_id}\n\n");
                            return Some((Ok(f), (rx, tick, h)));
                        }
                    }
                }
            }
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    resp
}

fn log_form(h: &Handle, path: &str, form: &HashMap<String, String>) {
    let mut fields = serde_json::Map::new();
    for (k, v) in form {
        // Secrets and codes stay out of the log.
        if !matches!(
            k.as_str(),
            "client_secret" | "device_code" | "refresh_token"
        ) {
            fields.insert(k.clone(), json!(v));
        }
    }
    h.lock().log.push(LoggedRequest {
        method: "POST".into(),
        path: path.into(),
        body: Value::Object(fields),
    });
}

async fn device_authorization(
    State(h): State<Handle>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    log_form(&h, "/security/oauth/device_authorization", &form);
    if form.get("client_id").is_none_or(String::is_empty) {
        return oauth_error("invalid_request", "client_id is required");
    }
    let mut g = h.lock();
    let code = g.fresh("mock-device");
    let pending = g.device_pending;
    g.device_codes.insert(code.clone(), pending);
    reply(
        StatusCode::OK,
        Some(json!({
            "device_code": code, "user_code": "MOCK-1234",
            "verification_uri": "https://verify.home-connect.com",
            "verification_uri_complete": format!("https://verify.home-connect.com?user_code={code}"),
            "expires_in": 300, "interval": 5,
        })),
    )
}

async fn token(State(h): State<Handle>, Form(form): Form<HashMap<String, String>>) -> Response {
    log_form(&h, "/security/oauth/token", &form);
    let field = |k: &str| form.get(k).map(String::as_str).unwrap_or_default();
    let mut g = h.lock();
    match field("grant_type") {
        "device_code" | DEVICE_URN => {
            let code = field("device_code");
            if g.device_denied {
                return oauth_error("access_denied", "The user denied the request");
            }
            match g.device_codes.get_mut(code) {
                None => return oauth_error("expired_token", "Unknown or expired device code"),
                Some(n) if *n > 0 => {
                    *n -= 1;
                    return oauth_error("authorization_pending", "Waiting for the user");
                }
                Some(_) => {}
            }
            g.device_codes.remove(code);
            let refresh = g.fresh("mock-refresh");
            g.refresh_tokens.insert(refresh.clone());
            issue(&mut g, Some(refresh))
        }
        "refresh_token" => {
            let rt = field("refresh_token").to_string();
            if !g.refresh_tokens.contains(&rt) {
                return oauth_error("invalid_grant", "Unknown refresh token");
            }
            issue(&mut g, None)
        }
        _ => oauth_error("unsupported_grant_type", "Unknown grant_type"),
    }
}

fn issue(g: &mut Inner, refresh: Option<String>) -> Response {
    let access = g.fresh("mock-access");
    g.access_tokens.insert(access.clone());
    let mut body = json!({"access_token": access, "expires_in": 86400, "token_type": "Bearer",
                          "scope": "IdentifyAppliance Monitor Control Settings"});
    if let (Some(rt), Some(obj)) = (refresh, body.as_object_mut()) {
        obj.insert("refresh_token".into(), json!(rt));
    }
    reply(StatusCode::OK, Some(body))
}

/// The mock's routes, served under `/home_connect`.
pub fn router(h: Handle) -> Router {
    Router::new()
        .route(
            "/security/oauth/device_authorization",
            post(device_authorization),
        )
        .route("/security/oauth/token", post(token))
        .route("/api/homeappliances", get(appliances))
        .route("/api/homeappliances/events", get(events))
        .route("/api/homeappliances/{id}/status", get(status))
        .route(
            "/api/homeappliances/{id}/settings/{key}",
            get(get_setting).put(put_setting),
        )
        .route(
            "/api/homeappliances/{id}/programs/active",
            get(get_active).put(put_active),
        )
        .route(
            "/api/homeappliances/{id}/programs/available",
            get(available),
        )
        .route("/api/homeappliances/{id}/commands/{key}", put(command))
        .with_state(h)
}
