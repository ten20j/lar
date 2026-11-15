//! The web UI (D6): plain HTML forms, no JavaScript. Every POST checks its `csrf` field and
//! answers with a 303 redirect, except the ones that must show a result or an error on the spot.

mod alarm;
pub mod assets;
mod controls;
mod entity;
mod form;
mod history;
mod home;
mod presence;
mod svg;
mod system;

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::Extension;
use axum::Form;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use lar_plugin_api::{ActionCall, AutomationInfo, Health, RunOutcome, RunRecord, StepResult};
use minijinja::Environment;
use serde_json::{Map, Value, json};

use crate::ApiState;
use crate::auth::{Session, check_csrf};
use crate::hub::{HubError, PluginFileView, PluginInfo, SaveOutcome};

const TEMPLATES: &[(&str, &str)] = &[
    ("base.html", include_str!("../../templates/base.html")),
    ("home.html", include_str!("../../templates/home.html")),
    ("system.html", include_str!("../../templates/system.html")),
    ("toggle.html", include_str!("../../templates/toggle.html")),
    (
        "automation.html",
        include_str!("../../templates/automation.html"),
    ),
    (
        "run_detail.html",
        include_str!("../../templates/run_detail.html"),
    ),
    (
        "run_confirm.html",
        include_str!("../../templates/run_confirm.html"),
    ),
    (
        "run_live.html",
        include_str!("../../templates/run_live.html"),
    ),
    (
        "run_result.html",
        include_str!("../../templates/run_result.html"),
    ),
    ("plugin.html", include_str!("../../templates/plugin.html")),
    ("connect.html", include_str!("../../templates/connect.html")),
    ("error.html", include_str!("../../templates/error.html")),
    ("field.html", include_str!("../../templates/field.html")),
    ("entity.html", include_str!("../../templates/entity.html")),
    (
        "presence.html",
        include_str!("../../templates/presence.html"),
    ),
    ("alarm.html", include_str!("../../templates/alarm.html")),
];

/// serde_json to minijinja values (minijinja's own `serde` feature is not enabled).
fn to_mj(v: &Value) -> minijinja::Value {
    match v {
        Value::Null => minijinja::Value::from(()),
        Value::Bool(b) => minijinja::Value::from(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                minijinja::Value::from(i)
            } else if let Some(u) = n.as_u64() {
                minijinja::Value::from(u)
            } else {
                minijinja::Value::from(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => minijinja::Value::from(s.as_str()),
        Value::Array(items) => minijinja::Value::from(items.iter().map(to_mj).collect::<Vec<_>>()),
        Value::Object(map) => {
            minijinja::Value::from_pairs(map.iter().map(|(k, v)| (k.clone(), to_mj(v))))
        }
    }
}

fn env() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut env = Environment::new();
        env.add_filter("urlencode", |s: String| percent_encode(&s));
        for (name, source) in TEMPLATES {
            // `.html` names turn auto-escaping on. A bad template is a bug found by the tests.
            if let Err(e) = env.add_template(name, source) {
                tracing::error!(template = name, error = %e, "cannot compile a template");
            }
        }
        env
    })
}

/// Renders `name` with `ctx` (a JSON object) and the session's csrf value.
fn page(
    state: &ApiState,
    name: &str,
    status: StatusCode,
    session: &Session,
    mut ctx: Value,
) -> Response {
    if let Some(map) = ctx.as_object_mut() {
        map.insert("csrf".into(), json!(session.csrf));
        map.insert(
            "alarm_nav".into(),
            json!(alarm::panel(&state.hub.states().all()).is_some()),
        );
        map.insert(
            "presence_nav".into(),
            json!(
                state
                    .hub
                    .plugins()
                    .iter()
                    .any(|p| p.domain == "deco" && p.configured)
            ),
        );
        map.insert("nav".into(), json!(nav_key(name)));
    }
    let rendered = env().get_template(name).and_then(|t| t.render(to_mj(&ctx)));
    match rendered {
        Ok(body) => (status, Html(body)).into_response(),
        Err(e) => {
            tracing::error!(error = %e, template = name, "cannot render a page");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not render the page.",
            )
                .into_response()
        }
    }
}

/// Which nav link is the current page (D123): `home`, `alarm`, `presence`, `system`, or empty.
fn nav_key(template: &str) -> &'static str {
    match template {
        "home.html" => "home",
        "alarm.html" => "alarm",
        "presence.html" => "presence",
        "system.html" => "system",
        _ => "",
    }
}

fn error_page(state: &ApiState, session: &Session, status: StatusCode, text: &str) -> Response {
    page(
        state,
        "error.html",
        status,
        session,
        json!({ "message": text }),
    )
}

fn hub_error_status(e: &HubError) -> StatusCode {
    match e {
        HubError::NotFound(_) => StatusCode::NOT_FOUND,
        HubError::Conflict(_) => StatusCode::CONFLICT,
        HubError::BadRequest(_) => StatusCode::BAD_REQUEST,
        HubError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn hub_error_page(state: &ApiState, session: &Session, e: &HubError) -> Response {
    error_page(state, session, hub_error_status(e), &e.to_string())
}

/// The `/ui/...` routes that need a login, merged behind auth by [`crate::router`]. The asset
/// routes (style, script, icon, manifest) are in [`assets::routes`] and need none.
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/ui", get(|| async { Redirect::to("/ui/") }))
        .route("/ui/", get(home::render))
        .route("/ui/system", get(system::render))
        .route("/ui/automations/{id}", get(automation))
        .route("/ui/automations/{id}/run", get(run_confirm).post(run_now))
        .route("/ui/automations/{id}/live", get(run_live))
        .route("/ui/plugins/{domain}", get(plugin).post(plugin_save))
        .route("/ui/plugins/{domain}/text", post(plugin_save_text))
        .route(
            "/ui/plugins/{domain}/connect",
            get(connect_status).post(connect),
        )
        .route("/ui/plugins/{domain}/test", post(send_test))
        .route("/ui/presence", get(presence::page))
        .route("/ui/alarm", get(alarm::page))
        .route("/ui/alarm/arm", post(alarm::arm))
        .route("/ui/alarm/disarm", post(alarm::disarm))
        .route("/ui/alarm/auto_arm", post(alarm::auto_arm))
        .route("/ui/entities/{entity_id}", get(entity::entity))
        .route("/ui/entities/{entity_id}/call", post(entity::entity_call))
}

// ---- formatting helpers ----

/// The two words for a binary sensor's `on` and `off`, chosen by its `device_class`
/// (`Open` and `Closed` for a door). `None` means show the state as it is.
type Words = Option<(&'static str, &'static str)>;

fn words_for(attrs: &lar_plugin_api::Attributes) -> Words {
    match attrs.get("device_class").and_then(Value::as_str) {
        Some("door") => Some(("Open", "Closed")),
        _ => None,
    }
}

/// The person-friendly form of a state. Any state other than `on` and `off` stays as it is.
fn word_for(words: Words, state: &str) -> String {
    match (words, state) {
        (Some((on, _)), "on") => on.into(),
        (Some((_, off)), "off") => off.into(),
        _ => state.into(),
    }
}

fn state_label(s: &lar_plugin_api::State) -> String {
    word_for(words_for(&s.attributes), &s.state)
}

fn local(ts: jiff::Timestamp) -> String {
    ts.to_zoned(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d %H:%M:%S %Z")
        .to_string()
}

fn utc(ts: jiff::Timestamp) -> String {
    ts.to_string()
}

fn outcome_parts(o: &RunOutcome) -> (&'static str, &str) {
    match o {
        RunOutcome::Ok => ("ok", ""),
        RunOutcome::Stopped(r) => ("stopped", r),
        RunOutcome::Failed(r) => ("failed", r),
        RunOutcome::Missed(r) => ("missed", r),
        RunOutcome::Cancelled(r) => ("cancelled", r),
        RunOutcome::ConditionsFalse => ("conditions false", ""),
    }
}

fn health_json(h: &Option<Health>) -> Value {
    let (label, reason, class) = match h {
        None => ("not running", "", "muted"),
        Some(Health::Ok) => ("ok", "", "ok"),
        Some(Health::Degraded(r)) => ("degraded", r.as_str(), "warn"),
        Some(Health::Down(r)) => ("down", r.as_str(), "bad"),
    };
    json!({ "label": label, "reason": reason, "class": class })
}

fn run_json(r: &RunRecord) -> Value {
    let (label, reason) = outcome_parts(&r.outcome);
    let steps: Vec<Value> = r
        .steps
        .iter()
        .map(|s| {
            let (result, error, class) = match &s.result {
                StepResult::Ok => ("ok", "", ""),
                StepResult::Skipped => ("skipped", "", "muted"),
                StepResult::ErrorContinued(e) => ("error, continued", e.as_str(), "warn"),
                StepResult::Failed(e) => ("failed", e.as_str(), "bad"),
            };
            json!({
                "path": s.path,
                "kind": s.kind,
                "summary": s.summary,
                "duration_ms": s.duration_ms,
                "result": result,
                "error": error,
                "class": class,
            })
        })
        .collect();
    let class = if r.outcome.is_failure() { "bad" } else { "" };
    json!({
        "id": r.id,
        "alias": r.alias,
        "automation": r.automation,
        "trigger": r.trigger,
        "started": local(r.started),
        "started_utc": utc(r.started),
        "duration_ms": (r.finished.as_millisecond() - r.started.as_millisecond()).max(0),
        "outcome": label,
        "reason": reason,
        "class": class,
        "steps": steps,
    })
}

fn automation_json(a: &AutomationInfo) -> Value {
    let last = a.last_run.as_ref().map(|l| {
        let (label, reason) = outcome_parts(&l.outcome);
        json!({
            "outcome": label,
            "reason": reason,
            "class": if l.outcome.is_failure() { "bad" } else { "" },
            "at": local(l.finished),
            "at_utc": utc(l.finished),
        })
    });
    json!({
        "id": a.id,
        "alias": a.alias,
        "title": a.alias.as_deref().unwrap_or(&a.id),
        "mode": a.mode,
        "running": a.running,
        "next_fire": a.next_fire.map(local),
        "next_fire_utc": a.next_fire.map(utc),
        "last": last,
    })
}

fn plugin_json(p: &PluginInfo) -> Value {
    json!({
        "domain": p.domain,
        "configured": p.configured,
        "health": health_json(&p.health),
        "entities": p.entities,
        "actions": p.actions,
        "has_login": p.actions.iter().any(|a| *a == format!("{}.login", p.domain)),
        "has_notify": p.actions.iter().any(|a| a.starts_with("notify.")),
    })
}

fn find_automation(state: &ApiState, id: &str) -> Option<AutomationInfo> {
    state.hub.automations().into_iter().find(|a| a.id == id)
}

fn find_plugin(state: &ApiState, domain: &str) -> Option<PluginInfo> {
    state.hub.plugins().into_iter().find(|p| p.domain == domain)
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn csrf_ok(session: &Session, form: &HashMap<String, String>) -> bool {
    check_csrf(session, form.get("csrf").map_or("", String::as_str)).is_ok()
}

fn forbidden() -> Response {
    (StatusCode::FORBIDDEN, "Forbidden").into_response()
}

// ---- automations ----

async fn automation(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    let Some(info) = find_automation(&state, &id) else {
        return error_page(
            &state,
            &session,
            StatusCode::NOT_FOUND,
            "No such automation.",
        );
    };
    let runs: Vec<Value> = state
        .hub
        .runs(&id)
        .await
        .iter()
        .take(20)
        .map(run_json)
        .collect();
    page(
        &state,
        "automation.html",
        StatusCode::OK,
        &session,
        json!({ "a": automation_json(&info), "runs": runs }),
    )
}

async fn run_confirm(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    let Some(info) = find_automation(&state, &id) else {
        return error_page(
            &state,
            &session,
            StatusCode::NOT_FOUND,
            "No such automation.",
        );
    };
    page(
        &state,
        "run_confirm.html",
        StatusCode::OK,
        &session,
        json!({ "a": automation_json(&info) }),
    )
}

async fn run_now(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    // Run in the background so the page can follow it. A run that ends within a moment (or is
    // refused) is shown straight away, as before; a longer one moves to the live page.
    let hub = state.hub.clone();
    let run_id = id.clone();
    let mut task = tokio::spawn(async move { hub.run_automation(&run_id).await });
    match tokio::time::timeout(std::time::Duration::from_millis(500), &mut task).await {
        Ok(Ok(Ok(record))) => page(
            &state,
            "run_result.html",
            StatusCode::OK,
            &session,
            json!({ "r": run_json(&record), "id": id }),
        ),
        Ok(Ok(Err(e))) => hub_error_page(&state, &session, &e),
        Ok(Err(_)) => error_page(
            &state,
            &session,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The run crashed.",
        ),
        Err(_) => Redirect::to(&format!("/ui/automations/{}/live", urlencode(&id))).into_response(),
    }
}

/// The run in progress, refreshed every second; once it ends, its record.
async fn run_live(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    if let Some(live) = state.hub.live_run(&id) {
        return page(
            &state,
            "run_live.html",
            StatusCode::OK,
            &session,
            json!({ "id": id, "live": live_json(&live) }),
        );
    }
    match state.hub.runs(&id).await.first() {
        Some(record) => page(
            &state,
            "run_result.html",
            StatusCode::OK,
            &session,
            json!({ "r": run_json(record), "id": id }),
        ),
        None => error_page(&state, &session, StatusCode::NOT_FOUND, "No run to show."),
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A run in progress as template data: every step so far, then the ones executing now.
fn live_json(l: &crate::hub::LiveRun) -> Value {
    let now = jiff::Timestamp::now();
    let mut steps: Vec<Value> = l
        .steps
        .iter()
        .map(|s| {
            let (result, error, class) = match &s.result {
                StepResult::Ok => ("done", "", "ok"),
                StepResult::Skipped => ("skipped", "", "muted"),
                StepResult::ErrorContinued(e) => ("error, continued", e.as_str(), "warn"),
                StepResult::Failed(e) => ("failed", e.as_str(), "bad"),
            };
            json!({
                "path": s.path, "kind": s.kind, "summary": s.summary,
                "duration": format!("{} ms", s.duration_ms),
                "result": result, "error": error, "class": class,
            })
        })
        .collect();
    for (path, kind, started) in &l.running {
        let ms = (now.as_millisecond() - started.as_millisecond()).max(0);
        steps.push(json!({
            "path": path, "kind": kind, "summary": "",
            "duration": format!("{ms} ms so far"),
            "result": "running", "error": "", "class": "running",
        }));
    }
    let elapsed = (now.as_millisecond() - l.started.as_millisecond()).max(0) / 1000;
    json!({
        "alias": l.alias, "automation": l.automation, "trigger": l.trigger,
        "started": local(l.started), "elapsed_s": elapsed, "steps": steps,
    })
}

// ---- plugins ----

/// What a plugin page shows besides the plugin itself.
#[derive(Default)]
struct Extras {
    errors: Vec<String>,
    warning: Option<String>,
    notice: Option<String>,
    /// A failed form post, so the typed values stay.
    submitted: Option<HashMap<String, String>>,
    /// A failed text post, so the typed text stays.
    text: Option<String>,
}

fn plugin_page(
    state: &ApiState,
    session: &Session,
    domain: &str,
    status: StatusCode,
    extras: Extras,
) -> Response {
    let Some(info) = find_plugin(state, domain) else {
        return error_page(state, session, StatusCode::NOT_FOUND, "No such plugin.");
    };
    let mut fields_view = Vec::new();
    let mut editor: Option<String> = None;
    let mut has_form = false;
    if let Some(pf) = state.hub.plugin_form(domain) {
        let fields = form::fields(&pf.schema);
        match (&pf.file, fields) {
            (PluginFileView::HandWritten { text }, _) => {
                editor = Some(text.clone());
            }
            (file, Some(fields)) => {
                let (current, secrets) = match file {
                    PluginFileView::UiOwned {
                        values,
                        secrets_set,
                    } => (values.clone(), secrets_set.clone()),
                    _ => (Map::new(), Vec::new()),
                };
                fields_view = form::view(&fields, &current, extras.submitted.as_ref(), &secrets);
                has_form = true;
            }
            (file, None) => {
                // Not drawable: raw text only. A UI-owned file shows its plain values as JSON,
                // which is valid YAML.
                editor = Some(match file {
                    PluginFileView::UiOwned { values, .. } => {
                        serde_json::to_string_pretty(values).unwrap_or_default()
                    }
                    _ => String::new(),
                });
            }
        }
    }
    let editor = extras.text.or(editor);
    let normal: Vec<&Value> = fields_view
        .iter()
        .filter(|f| f["advanced"] != true)
        .collect();
    let advanced: Vec<&Value> = fields_view
        .iter()
        .filter(|f| f["advanced"] == true)
        .collect();
    page(
        state,
        "plugin.html",
        status,
        session,
        json!({
            "p": plugin_json(&info),
            "has_form": has_form,
            "fields": normal,
            "advanced": advanced,
            "editor": editor,
            "errors": extras.errors,
            "warning": extras.warning,
            "notice": extras.notice,
        }),
    )
}

async fn plugin(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let notice = if query.contains_key("saved") {
        Some("Saved. The plugin was restarted with the new settings.".to_owned())
    } else if query.contains_key("tested") {
        Some("Test message sent.".to_owned())
    } else {
        None
    };
    plugin_page(
        &state,
        &session,
        &domain,
        StatusCode::OK,
        Extras {
            notice,
            ..Extras::default()
        },
    )
}

/// What to do after a save: a redirect when it went fine, else the page with the warning.
fn after_save(state: &ApiState, session: &Session, domain: &str, outcome: SaveOutcome) -> Response {
    match outcome {
        SaveOutcome::Applied => {
            Redirect::to(&format!("/ui/plugins/{}?saved=1", percent_encode(domain))).into_response()
        }
        SaveOutcome::AppliedButSetupFailed(msg) => plugin_page(
            state,
            session,
            domain,
            StatusCode::OK,
            Extras {
                warning: Some(format!("Saved, but the plugin could not start: {msg}")),
                ..Extras::default()
            },
        ),
    }
}

async fn plugin_save(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Form(submitted): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &submitted) {
        return forbidden();
    }
    let Some(pf) = state.hub.plugin_form(&domain) else {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such plugin.");
    };
    let Some(fields) = form::fields(&pf.schema) else {
        return error_page(
            &state,
            &session,
            StatusCode::BAD_REQUEST,
            "This plugin's settings can only be edited as text.",
        );
    };
    let secrets = match &pf.file {
        PluginFileView::UiOwned { secrets_set, .. } => secrets_set.clone(),
        _ => Vec::new(),
    };
    let values = match form::parse(&fields, &submitted, &secrets) {
        Ok(v) => v,
        Err(errors) => return form_failed(&state, &session, &domain, errors, submitted),
    };
    match state.hub.save_plugin_form(&domain, values).await {
        Ok(outcome) => after_save(&state, &session, &domain, outcome),
        Err(errors) => form_failed(&state, &session, &domain, errors, submitted),
    }
}

fn form_failed(
    state: &ApiState,
    session: &Session,
    domain: &str,
    errors: Vec<String>,
    mut submitted: HashMap<String, String>,
) -> Response {
    // Secrets are never echoed back, not even what was just typed.
    if let Some(pf) = state.hub.plugin_form(domain)
        && let Some(fields) = form::fields(&pf.schema)
    {
        for name in form::secret_names(&fields) {
            submitted.remove(&format!("{}{name}", form::PREFIX));
        }
    }
    plugin_page(
        state,
        session,
        domain,
        StatusCode::UNPROCESSABLE_ENTITY,
        Extras {
            errors,
            submitted: Some(submitted),
            ..Extras::default()
        },
    )
}

async fn plugin_save_text(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Form(submitted): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &submitted) {
        return forbidden();
    }
    if find_plugin(&state, &domain).is_none() {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such plugin.");
    }
    let text = submitted.get("text").cloned().unwrap_or_default();
    match state.hub.save_plugin_text(&domain, &text).await {
        Ok(outcome) => after_save(&state, &session, &domain, outcome),
        Err(errors) => plugin_page(
            &state,
            &session,
            &domain,
            StatusCode::UNPROCESSABLE_ENTITY,
            Extras {
                errors,
                text: Some(text),
                ..Extras::default()
            },
        ),
    }
}

async fn send_test(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(info) = find_plugin(&state, &domain) else {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such plugin.");
    };
    let Some(action) = info.actions.iter().find(|a| a.starts_with("notify.")) else {
        return error_page(
            &state,
            &session,
            StatusCode::BAD_REQUEST,
            "This plugin sends no notifications.",
        );
    };
    let (adomain, name) = action.split_once('.').unwrap_or(("notify", action));
    let call = ActionCall {
        domain: adomain.to_owned(),
        name: name.to_owned(),
        target: Vec::new(),
        data: json!({ "title": "Lar", "message": "Test message from Lar" }),
    };
    match state.hub.call(call).await {
        Ok(_) => Redirect::to(&format!("/ui/plugins/{}?tested=1", percent_encode(&domain)))
            .into_response(),
        Err(e) => plugin_page(
            &state,
            &session,
            &domain,
            StatusCode::BAD_GATEWAY,
            Extras {
                errors: vec![format!("The test message failed: {e}")],
                ..Extras::default()
            },
        ),
    }
}

// ---- connect (the plugin's own sign-in flow) ----

async fn connect(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(info) = find_plugin(&state, &domain) else {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such plugin.");
    };
    if !info.actions.iter().any(|a| *a == format!("{domain}.login")) {
        return error_page(
            &state,
            &session,
            StatusCode::BAD_REQUEST,
            "This plugin has no sign-in step.",
        );
    }
    let call = ActionCall {
        domain: domain.clone(),
        name: "login".into(),
        target: Vec::new(),
        data: json!({}),
    };
    let reply = match state.hub.call(call).await {
        Ok(v) => v,
        Err(e) => {
            return plugin_page(
                &state,
                &session,
                &domain,
                StatusCode::BAD_GATEWAY,
                Extras {
                    errors: vec![format!("Could not start sign-in: {e}")],
                    ..Extras::default()
                },
            );
        }
    };
    let url = reply.get("url").and_then(Value::as_str).unwrap_or_default();
    let code = reply
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let expires_in = reply
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(300);
    let until = jiff::Timestamp::now().as_second() + expires_in.max(0);
    // The status page refreshes itself with GET, so what it shows travels in the query.
    Redirect::to(&format!(
        "/ui/plugins/{}/connect?url={}&code={}&until={until}",
        percent_encode(&domain),
        percent_encode(url),
        percent_encode(code),
    ))
    .into_response()
}

async fn connect_status(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(domain): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(info) = find_plugin(&state, &domain) else {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such plugin.");
    };
    // The query is user-controlled, so only http(s) links are ever made clickable.
    let url = query
        .get("url")
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .cloned();
    let code = query.get("code").cloned().unwrap_or_default();
    let until = query
        .get("until")
        .and_then(|u| u.parse::<i64>().ok())
        .unwrap_or(0);
    let remaining = (until - jiff::Timestamp::now().as_second()).max(0);
    let connected = info.health == Some(Health::Ok);
    let refresh = !connected && remaining > 0;
    let self_url = format!(
        "/ui/plugins/{}/connect?url={}&code={}&until={until}",
        percent_encode(&domain),
        percent_encode(query.get("url").map_or("", String::as_str)),
        percent_encode(&code),
    );
    page(
        &state,
        "connect.html",
        StatusCode::OK,
        &session,
        json!({
            "p": plugin_json(&info),
            "url": url,
            "code": code,
            "remaining": remaining,
            "minutes": remaining / 60,
            "seconds": remaining % 60,
            "connected": connected,
            "refresh": refresh,
            "self_url": self_url,
        }),
    )
}

/// The plugin whose `entities` list contains the id.
pub(crate) fn entity_owner(state: &ApiState, entity_id: &str) -> Option<PluginInfo> {
    state
        .hub
        .plugins()
        .into_iter()
        .find(|p| p.entities.iter().any(|e| e == entity_id))
}

/// What to call an entity: its `friendly_name` attribute when it is a non-empty string, else its id.
#[allow(dead_code)] // HM, SY and QC use it.
pub(crate) fn display_name(s: &lar_plugin_api::State) -> String {
    match s.attributes.get("friendly_name").and_then(Value::as_str) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => s.entity_id.as_str().to_owned(),
    }
}

/// The entity as the list row template value (used by HM for problems and SY for the list):
/// `{id, name, state, label, changed, changed_utc, unavailable, toggle}`. `toggle` is
/// `{action, label, on}` or null (D117).
#[allow(dead_code)] // HM and SY use it.
pub(crate) fn entity_row(state: &ApiState, s: &lar_plugin_api::State) -> Value {
    let actions = entity_owner(state, s.entity_id.as_str())
        .map(|p| p.actions)
        .unwrap_or_default();
    let toggle = controls::quick_toggle(s, &actions)
        .map(|t| json!({ "action": t.action, "label": t.label, "on": t.on }));
    json!({
        "id": s.entity_id.as_str(),
        "name": display_name(s),
        "state": s.state,
        "label": state_label(s),
        "changed": local(s.last_changed),
        "changed_utc": utc(s.last_changed),
        "unavailable": s.state == "unavailable" || s.state == "unknown",
        "toggle": toggle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lar_plugin_api::{Attributes, EntityId, State as EntityState};

    fn entity(id: &str, state: &str, name: Option<Value>) -> EntityState {
        let mut attributes = Attributes::new();
        if let Some(n) = name {
            attributes.insert("friendly_name".into(), n);
        }
        let t: jiff::Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
        EntityState {
            entity_id: EntityId::new(id).unwrap(),
            state: state.into(),
            attributes,
            last_changed: t,
            last_updated: t,
        }
    }

    #[test]
    fn display_name_uses_a_string_friendly_name() {
        let s = entity("switch.heater", "on", Some(json!("Living room heater")));
        assert_eq!(display_name(&s), "Living room heater");
    }

    #[cfg(feature = "testing")]
    #[test]
    fn entity_row_has_every_field_of_the_contract() {
        use std::sync::Arc;

        let hub = Arc::new(crate::testing::FakeHub::new());
        let api = ApiState {
            hub,
            auth: crate::auth::Auth::new(Arc::new(lar_core::MemoryKv::default()), "t".into()),
        };
        let row = entity_row(
            &api,
            &entity("switch.heater", "on", Some(json!("Heater <b>"))),
        );
        assert_eq!(row["id"], "switch.heater");
        assert_eq!(row["name"], "Heater <b>");
        assert_eq!(row["state"], "on");
        assert_eq!(row["label"], "on");
        assert_eq!(row["changed_utc"], "2026-01-02T03:04:05Z");
        assert!(row["changed"].as_str().is_some_and(|c| !c.is_empty()));
        assert_eq!(row["unavailable"], false);
        assert!(row["toggle"].is_null());
        let gone = entity_row(&api, &entity("switch.heater", "unavailable", None));
        assert_eq!(gone["unavailable"], true);
        assert_eq!(gone["name"], "switch.heater");
    }

    #[test]
    fn display_name_falls_back_to_the_id() {
        for name in [None, Some(json!("")), Some(json!(7)), Some(json!(null))] {
            let s = entity("switch.heater", "on", name);
            assert_eq!(display_name(&s), "switch.heater");
        }
    }
}
