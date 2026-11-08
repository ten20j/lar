//! Card U3: the web UI through the real router, with `FakeHub` and a real `Auth`.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, PluginFileView, PluginForm, PluginInfo, SaveOutcome, router};
use lar_core::MemoryKv;
use lar_plugin_api::{
    Attributes, AutomationInfo, EntityId, Health, RunOutcome, RunRecord, RunSummary, State,
    StepResult, StepTrace,
};
use serde_json::{Map, Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";

fn ts(s: &str) -> jiff::Timestamp {
    s.parse().unwrap()
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn location(&self) -> String {
        self.headers["location"].to_str().unwrap().to_string()
    }
}

struct App {
    hub: Arc<FakeHub>,
    router: Router,
    cookie: String,
    csrf: String,
}

async fn raw(router: &Router, method: &str, path: &str, auth: (&str, &str), body: &str) -> Resp {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "lar.local:8123");
    if !auth.0.is_empty() {
        b = b.header(auth.0, auth.1);
    }
    if method == "POST" {
        b = b.header("content-type", "application/x-www-form-urlencoded");
    }
    let mut req = b.body(Body::from(body.to_string())).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    Resp {
        status,
        headers,
        // minijinja escapes `/` as `&#x2f;`, which browsers read as `/`.
        body: String::from_utf8_lossy(&bytes).replace("&#x2f;", "/"),
    }
}

fn csrf_of(body: &str) -> String {
    let marker = "name=\"csrf\" value=\"";
    let start = body.find(marker).expect("a csrf field") + marker.len();
    body[start..].split('"').next().unwrap().to_string()
}

/// A logged-in app: password set through the token route, then a real login.
async fn app() -> App {
    let hub = Arc::new(FakeHub::new());
    // Gives the confirmation page something to read the session's csrf from.
    hub.set_automations(vec![automation("midnight", Some("Midnight tasks"))]);
    let router = router(ApiState {
        hub: hub.clone(),
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let bearer = format!("Bearer {TOKEN}");
    let r = raw(
        &router,
        "POST",
        "/api/lar/password",
        ("authorization", &bearer),
        &format!(r#"{{"password":"{PASSWORD}"}}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = raw(
        &router,
        "POST",
        "/login",
        ("", ""),
        &format!("password={PASSWORD}&next=%2Fui%2F"),
    )
    .await;
    let cookie = r.headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let page = raw(
        &router,
        "GET",
        "/ui/automations/midnight/run",
        ("cookie", &cookie),
        "",
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let csrf = csrf_of(&page.body);
    App {
        hub,
        router,
        cookie,
        csrf,
    }
}

impl App {
    async fn get(&self, path: &str) -> Resp {
        raw(&self.router, "GET", path, ("cookie", &self.cookie), "").await
    }

    /// A POST with this session's csrf value added.
    async fn post(&self, path: &str, body: &str) -> Resp {
        let body = format!("csrf={}&{body}", self.csrf);
        raw(&self.router, "POST", path, ("cookie", &self.cookie), &body).await
    }
}

fn automation(id: &str, alias: Option<&str>) -> AutomationInfo {
    AutomationInfo {
        id: id.into(),
        alias: alias.map(Into::into),
        mode: "single".into(),
        next_fire: Some(ts("2026-11-09T08:00:00Z")),
        running: 0,
        last_run: Some(RunSummary {
            started: ts("2026-11-08T08:00:00Z"),
            finished: ts("2026-11-08T08:00:05Z"),
            outcome: RunOutcome::Failed("dishwasher offline".into()),
        }),
    }
}

fn record(outcome: RunOutcome) -> RunRecord {
    let t = ts("2026-11-08T08:00:00Z");
    RunRecord {
        id: "midnight@1".into(),
        automation: "midnight".into(),
        alias: Some("Midnight tasks".into()),
        trigger: "manual".into(),
        scheduled: None,
        started: t,
        finished: ts("2026-11-08T08:00:05Z"),
        outcome,
        steps: vec![
            StepTrace {
                path: "actions/0".into(),
                kind: "call".into(),
                summary: "switch.turn_on".into(),
                started: t,
                duration_ms: 12,
                result: StepResult::Ok,
            },
            StepTrace {
                path: "actions/1".into(),
                kind: "call".into(),
                summary: "select.select_option".into(),
                started: t,
                duration_ms: 34,
                result: StepResult::Failed("appliance did not respond".into()),
            },
        ],
    }
}

fn plugin(domain: &str, configured: bool, health: Option<Health>, actions: &[&str]) -> PluginInfo {
    PluginInfo {
        domain: domain.into(),
        configured,
        health,
        entities: vec![format!("sensor.{domain}_x")],
        actions: actions.iter().map(|a| (*a).to_string()).collect(),
    }
}

/// A schema with one of each row of the plan's table.
fn big_schema() -> Value {
    json!({
        "type": "object",
        "required": ["token", "user", "name"],
        "properties": {
            "token": {"type": "string", "writeOnly": true, "description": "The API token."},
            "user": {"type": "string", "writeOnly": true},
            "name": {"type": "string", "description": "A required name."},
            "device": {"type": ["string", "null"]},
            "poll_interval_secs": {"type": "integer", "format": "uint64", "minimum": 0, "default": 600},
            "ratio": {"type": "number"},
            "verbose": {"type": "boolean", "default": false},
            "region": {"type": "string", "enum": ["aic", "eic", "kic"], "default": "aic"},
            "tags": {"type": "array", "items": {"type": "string"}},
            "sound": {"anyOf": [{"$ref": "#/$defs/Sound"}, {"type": "null"}]},
            "api_base": {"type": "string", "default": "https://api.example.com", "x-lar-advanced": true}
        },
        "$defs": {"Sound": {"type": "string", "enum": ["pushover", "bike"]}}
    })
}

fn set_form(hub: &FakeHub, schema: Value, file: PluginFileView) {
    hub.set_plugins(vec![plugin("pushover", true, Some(Health::Ok), &[])]);
    hub.set_plugin_form(PluginForm {
        domain: "pushover".into(),
        schema,
        file,
    });
}

fn ui_owned(values: Value, secrets: &[&str]) -> PluginFileView {
    let Value::Object(values) = values else {
        panic!("an object");
    };
    PluginFileView::UiOwned {
        values,
        secrets_set: secrets.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn saved(hub: &FakeHub) -> Map<String, Value> {
    let saves = hub.form_saves();
    assert_eq!(saves.len(), 1, "{saves:?}");
    assert_eq!(saves[0].0, "pushover");
    saves[0].1.clone()
}

// ---- pages ----

#[tokio::test]
async fn unauthenticated_ui_redirects_to_login() {
    let app = app().await;
    let r = raw(&app.router, "GET", "/ui/", ("", ""), "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r.location().starts_with("/login"));
}

#[tokio::test]
async fn status_page_renders_everything() {
    let app = app().await;
    app.hub.set_plugins(vec![
        plugin("home_connect", true, Some(Health::Ok), &[]),
        plugin(
            "lg_thinq",
            true,
            Some(Health::Down("token expired".into())),
            &[],
        ),
        plugin("pushover", false, None, &[]),
    ]);
    app.hub.set_automations(vec![
        automation("midnight", Some("Midnight <b>tasks</b>")),
        automation("bare", None),
    ]);
    let t = ts("2026-01-02T03:04:05Z");
    app.hub.set_state(Arc::new(State {
        entity_id: EntityId::new("sensor.kitchen").unwrap(),
        state: "21.5".into(),
        attributes: Attributes::new(),
        last_changed: t,
        last_updated: t,
    }));
    let r = app.get("/ui/").await;
    assert_eq!(r.status, StatusCode::OK);
    let b = &r.body;
    assert!(b.contains("home_connect") && b.contains("token expired"));
    assert!(
        b.contains(r#"href="/ui/plugins/pushover">Set up</a>"#),
        "{b}"
    );
    assert_eq!(
        b.matches(">Set up</a>").count(),
        1,
        "only unconfigured plugins"
    );
    // Alias escaped; an automation without alias shows its id.
    assert!(b.contains("Midnight &lt;b&gt;tasks&lt;/b&gt;"), "{b}");
    assert!(!b.contains("<b>tasks</b>"));
    assert!(b.contains(r#"href="/ui/automations/bare">bare</a>"#));
    assert!(
        b.contains(r#"datetime="2026-11-09T08:00:00Z""#),
        "next fire"
    );
    assert!(b.contains("failed: dishwasher offline"));
    assert!(b.contains(r#"href="/ui/automations/midnight/run">Run now</a>"#));
    assert!(b.contains("sensor.kitchen") && b.contains("21.5"));
    assert!(
        b.contains(r#"datetime="2026-01-02T03:04:05Z""#),
        "last_changed"
    );
    // No JavaScript.
    assert!(!b.contains("<script"));
}

#[tokio::test]
async fn automation_page_lists_runs_with_traces() {
    let app = app().await;
    let runs: Vec<RunRecord> = (0..25)
        .map(|_| record(RunOutcome::Failed("boom".into())))
        .collect();
    app.hub.set_runs("midnight", runs);
    let r = app.get("/ui/automations/midnight").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body.matches("<details>").count(), 20, "the last 20 runs");
    assert!(r.body.contains("actions/1"));
    assert!(r.body.contains("select.select_option"));
    assert!(r.body.contains("appliance did not respond"));
    assert!(
        r.body.contains(r#"class="step bad""#),
        "failures are highlighted"
    );
    assert!(r.body.contains("12 ms"));
    assert_eq!(
        app.get("/ui/automations/nope").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn plugin_page_shows_health_entities_and_actions() {
    let app = app().await;
    app.hub.set_plugins(vec![plugin(
        "pushover",
        true,
        Some(Health::Degraded("slow".into())),
        &["notify.pushover"],
    )]);
    let r = app.get("/ui/plugins/pushover").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("degraded: slow"));
    assert!(r.body.contains("sensor.pushover_x"));
    assert!(r.body.contains("notify.pushover"));
    assert_eq!(
        app.get("/ui/plugins/nope").await.status,
        StatusCode::NOT_FOUND
    );
}

// ---- run now ----

#[tokio::test]
async fn run_now_needs_confirmation_then_shows_the_record() {
    let app = app().await;
    app.hub.script_run_automation(
        "midnight",
        Ok(record(RunOutcome::Failed("step failed".into()))),
    );
    // The link only opens the confirmation; nothing ran.
    let r = app.get("/ui/automations/midnight/run").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("This starts real appliances."));
    assert!(r.body.contains("<em>Midnight tasks</em>"));
    assert!(app.hub.run_requests().is_empty());

    let r = app.post("/ui/automations/midnight/run", "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.hub.run_requests(), ["midnight"]);
    assert!(r.body.contains("step failed"));
    assert!(r.body.contains("appliance did not respond"));
}

#[tokio::test]
async fn run_now_errors_map_to_statuses() {
    let app = app().await;
    app.hub.script_run_automation(
        "midnight",
        Err(HubError::Conflict("Already running.".into())),
    );
    let r = app.post("/ui/automations/midnight/run", "").await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body.contains("Already running."));
    let r = app.post("/ui/automations/ghost/run", "").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn posts_need_the_session_csrf_but_not_the_token() {
    let app = app().await;
    app.hub
        .script_run_automation("midnight", Ok(record(RunOutcome::Ok)));
    for body in ["", "csrf=wrong"] {
        let r = raw(
            &app.router,
            "POST",
            "/ui/automations/midnight/run",
            ("cookie", &app.cookie),
            body,
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
    }
    assert!(app.hub.run_requests().is_empty());
    let bearer = format!("Bearer {TOKEN}");
    let r = raw(
        &app.router,
        "POST",
        "/ui/automations/midnight/run",
        ("authorization", &bearer),
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.hub.run_requests(), ["midnight"]);
}

// ---- settings forms ----

#[tokio::test]
async fn form_renders_each_schema_row() {
    let app = app().await;
    set_form(
        &app.hub,
        big_schema(),
        ui_owned(
            json!({"name": "Home", "device": "phone", "poll_interval_secs": 30,
                   "verbose": true, "region": "eic", "tags": ["a", "b"]}),
            &["token"],
        ),
    );
    let r = app.get("/ui/plugins/pushover").await;
    assert_eq!(r.status, StatusCode::OK);
    let b = &r.body;
    // writeOnly: password input, never filled; a set secret says so.
    assert!(
        b.contains(r#"type="password" name="f_token" value="""#),
        "{b}"
    );
    assert!(b.contains(r#"placeholder="set; leave empty to keep""#));
    assert!(b.contains(r#"type="password" name="f_user""#));
    // Text with its current value and help text; required marked.
    assert!(b.contains(r#"type="text" name="f_name" value="Home""#));
    assert!(b.contains("The API token."));
    // Optional string.
    assert!(b.contains(r#"name="f_device" value="phone""#));
    // Integers step by 1, with a minimum and the default as placeholder.
    assert!(b.contains(r#"type="number" step="1" name="f_poll_interval_secs" value="30" placeholder="600" min="0""#), "{b}");
    assert!(b.contains(r#"type="number" step="any" name="f_ratio""#));
    // Checkbox with a hidden false before it.
    assert!(b.contains(r#"<input type="hidden" name="f_verbose" value="false"><input id="f_verbose" type="checkbox" name="f_verbose" value="true" checked>"#), "{b}");
    // Selects: the current value selected; the optional one has a blank choice.
    assert!(b.contains(r#"<option value="eic" selected>"#));
    assert!(
        b.contains(
            r#"<select id="f_sound" name="f_sound">
<option value="" selected>"#
        ),
        "{b}"
    );
    assert!(b.contains(r#"<option value="bike">"#));
    // A list is comma-separated text.
    assert!(b.contains(r#"name="f_tags" value="a, b""#));
    // The advanced field is inside <details>Advanced.
    let details = b
        .find("<details><summary>Advanced</summary>")
        .expect("advanced block");
    let api_base = b.find("f_api_base").unwrap();
    assert!(api_base > details && api_base < b[details..].find("</details>").unwrap() + details);
    assert!(
        b.find("f_name").unwrap() < details,
        "ordinary fields come before"
    );
    // The form carries the session's csrf.
    assert_eq!(csrf_of(b), app.csrf);
}

#[tokio::test]
async fn form_post_converts_values_by_type() {
    let app = app().await;
    set_form(&app.hub, big_schema(), PluginFileView::Missing);
    let body = "f_token=tok&f_user=usr&f_name=+Home+&f_device=&f_poll_interval_secs=30\
                &f_ratio=1.5&f_verbose=false&f_verbose=true&f_region=eic\
                &f_tags=a%2C+b+%2C%2Cc&f_sound=&f_api_base=http%3A%2F%2Fx";
    let r = app.post("/ui/plugins/pushover", body).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/ui/plugins/pushover?saved=1");
    let values = saved(&app.hub);
    assert_eq!(
        Value::Object(values),
        json!({
            "token": "tok", "user": "usr", "name": "Home",
            "poll_interval_secs": 30, "ratio": 1.5, "verbose": true,
            "region": "eic", "tags": ["a", "b", "c"], "api_base": "http://x"
        }),
        "a blank optional value is left out"
    );
}

#[tokio::test]
async fn unchecked_box_saves_false() {
    let app = app().await;
    set_form(
        &app.hub,
        big_schema(),
        ui_owned(json!({"verbose": true}), &["token", "user"]),
    );
    let r = app
        .post("/ui/plugins/pushover", "f_name=n&f_verbose=false")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(saved(&app.hub)["verbose"], json!(false));
}

#[tokio::test]
async fn empty_secret_means_keep() {
    let app = app().await;
    set_form(
        &app.hub,
        big_schema(),
        ui_owned(json!({"name": "n"}), &["token", "user"]),
    );
    let r = app
        .post("/ui/plugins/pushover", "f_token=&f_user=&f_name=n")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let values = saved(&app.hub);
    assert!(
        !values.contains_key("token") && !values.contains_key("user"),
        "{values:?}"
    );

    // A required secret that was never set is an error, and nothing is saved.
    let app = app2_never_set().await;
    let r = app
        .post("/ui/plugins/pushover", "f_token=&f_user=u&f_name=n")
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("token: a value is required."));
    assert!(app.hub.form_saves().is_empty());
}

async fn app2_never_set() -> App {
    let app = app().await;
    set_form(&app.hub, big_schema(), PluginFileView::Missing);
    app
}

#[tokio::test]
async fn bad_values_are_reported_and_typed_text_kept_but_never_secrets() {
    let app = app2_never_set().await;
    let r = app
        .post(
            "/ui/plugins/pushover",
            "f_token=hunter2&f_user=u&f_name=Kept+name&f_poll_interval_secs=abc&f_ratio=x&f_region=zzz",
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let b = &r.body;
    assert!(b.contains("poll_interval_secs: must be a whole number."));
    assert!(b.contains("ratio: must be a number."));
    assert!(b.contains("region: choose one of the listed values."));
    assert!(
        b.contains(r#"name="f_name" value="Kept name""#),
        "typed values stay"
    );
    assert!(b.contains(r#"name="f_poll_interval_secs" value="abc""#));
    assert!(!b.contains("hunter2"), "a typed secret is never echoed");
    assert!(app.hub.form_saves().is_empty());

    let r = app
        .post(
            "/ui/plugins/pushover",
            "f_token=t&f_user=u&f_name=n&f_poll_interval_secs=-1",
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        r.body.contains("poll_interval_secs: must be at least 0."),
        "{}",
        r.body
    );
}

#[tokio::test]
async fn hub_errors_show_next_to_the_form_and_secrets_stay_out() {
    let app = app2_never_set().await;
    app.hub
        .script_save_plugin_form("pushover", Err(vec!["The token was rejected.".into()]));
    let r = app
        .post("/ui/plugins/pushover", "f_token=hunter2&f_user=u&f_name=n")
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("The token was rejected."));
    assert!(r.body.contains(r#"name="f_name" value="n""#));
    assert!(!r.body.contains("hunter2"));
}

#[tokio::test]
async fn setup_failure_is_a_warning() {
    let app = app2_never_set().await;
    app.hub.script_save_plugin_form(
        "pushover",
        Ok(SaveOutcome::AppliedButSetupFailed(
            "no route to host".into(),
        )),
    );
    let r = app
        .post("/ui/plugins/pushover", "f_token=t&f_user=u&f_name=n")
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body
            .contains("Saved, but the plugin could not start: no route to host")
    );
    assert_eq!(app.hub.form_saves().len(), 1);
}

#[tokio::test]
async fn secrets_are_never_in_any_page() {
    // The hub never hands a secret over, and the UI never invents one.
    let app = app().await;
    set_form(
        &app.hub,
        big_schema(),
        ui_owned(json!({"name": "n"}), &["token", "user"]),
    );
    app.hub.set_runs("midnight", vec![record(RunOutcome::Ok)]);
    for path in [
        "/ui/",
        "/ui/plugins/pushover",
        "/ui/automations/midnight",
        "/ui/automations/midnight/run",
    ] {
        let r = app.get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert!(
            !r.body.contains("hunter2") && !r.body.contains("sekrit"),
            "{path}"
        );
    }
    let r = app.get("/ui/plugins/pushover").await;
    assert!(r.body.contains(r#"name="f_token" value="""#));
}

#[tokio::test]
async fn required_fields_are_enforced_by_the_form_and_the_server() {
    let app = app().await;
    set_form(&app.hub, big_schema(), PluginFileView::Missing);
    let page = app.get("/ui/plugins/pushover").await;
    assert!(
        page.body
            .contains(r#"name="f_name" value="" placeholder="" required"#),
        "{}",
        page.body
    );
    let r = app
        .post("/ui/plugins/pushover", "f_token=t&f_user=u&f_name=+")
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("name: a value is required."));
}

#[tokio::test]
async fn real_plugin_schema_shapes_work() {
    // The shape schemars 1 gives Pushover's config.
    let schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Config", "type": "object",
        "properties": {
            "token": {"type": "string", "writeOnly": true},
            "user": {"type": "string", "writeOnly": true},
            "device": {"type": ["string", "null"]},
            "sound": {"type": ["string", "null"]},
            "api_base": {"type": "string", "default": "https://api.pushover.net", "x-lar-advanced": true}
        },
        "required": ["token", "user"], "additionalProperties": false
    });
    let app = app().await;
    set_form(&app.hub, schema, PluginFileView::Missing);
    let r = app
        .post(
            "/ui/plugins/pushover",
            "f_token=t&f_user=u&f_device=&f_sound=bike",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        Value::Object(saved(&app.hub)),
        json!({"token": "t", "user": "u", "sound": "bike"})
    );
}

#[tokio::test]
async fn undrawable_schema_offers_only_the_text_editor() {
    let app = app().await;
    let schema = json!({
        "type": "object",
        "properties": {"rooms": {"type": "object"}, "name": {"type": "string"}}
    });
    set_form(&app.hub, schema, ui_owned(json!({"name": "n"}), &[]));
    let r = app.get("/ui/plugins/pushover").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<textarea"));
    assert!(!r.body.contains(r#"name="f_"#), "no generated inputs");
    // The form post is refused; the text post works.
    let r = app.post("/ui/plugins/pushover", "f_name=x").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = app
        .post("/ui/plugins/pushover/text", "text=name%3A+x")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        app.hub.text_saves(),
        [("pushover".to_string(), "name: x".to_string())]
    );
}

#[tokio::test]
async fn hand_written_files_are_edited_as_text() {
    let app = app().await;
    set_form(
        &app.hub,
        big_schema(),
        PluginFileView::HandWritten {
            text: "token: !secret pushover_token\nname: <Home>\n".into(),
        },
    );
    let r = app.get("/ui/plugins/pushover").await;
    assert!(r.body.contains("<textarea"));
    assert!(r.body.contains("token: !secret pushover_token"));
    assert!(r.body.contains("name: &lt;Home&gt;"), "escaped");
    assert!(!r.body.contains(r#"name="f_"#));

    app.hub
        .script_save_plugin_text("pushover", Err(vec!["line 2: bad indent".into()]));
    let r = app
        .post("/ui/plugins/pushover/text", "text=oops%3A+%5B")
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("line 2: bad indent"));
    assert!(r.body.contains("oops: ["), "typed text stays");

    app.hub
        .script_save_plugin_text("pushover", Ok(SaveOutcome::Applied));
    let r = app.post("/ui/plugins/pushover/text", "text=fine").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/plugins/pushover?saved=1");
}

// ---- connect and test message ----

fn connect_hub(app: &App, health: Option<Health>) {
    app.hub.set_plugins(vec![plugin(
        "home_connect",
        true,
        health,
        &["home_connect.login", "home_connect.refresh"],
    )]);
    app.hub.script_call(
        "home_connect",
        "login",
        Ok(json!({"url": "https://example.com/verify?x=1&y=2", "code": "ABCD-1234", "expires_in": 300})),
    );
}

#[tokio::test]
async fn connect_shows_the_link_and_code_and_refreshes_until_ok() {
    let app = app().await;
    connect_hub(&app, Some(Health::Down("not signed in".into())));
    let page = app.get("/ui/plugins/home_connect").await;
    assert!(page.body.contains("/ui/plugins/home_connect/connect"));
    assert!(page.body.contains(">Connect</button>"));

    let r = app.post("/ui/plugins/home_connect/connect", "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let calls = app.hub.calls();
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("home_connect", "login")
    );

    let r = app.get(&r.location()).await;
    assert_eq!(r.status, StatusCode::OK);
    let b = &r.body;
    assert!(b.contains("ABCD-1234"), "{b}");
    assert!(
        b.contains(r#"href="https://example.com/verify?x=1&amp;y=2" target="_blank""#),
        "{b}"
    );
    assert!(
        b.contains(r#"http-equiv="refresh" content="5; url=/ui/plugins/home_connect/connect?"#),
        "{b}"
    );
    assert!(b.contains("not signed in"));
    assert!(b.contains("min") && b.contains("remaining"));

    // Once health is Ok it stops refreshing and says so.
    let location = {
        let r = app.post("/ui/plugins/home_connect/connect", "").await;
        r.location()
    };
    connect_hub(&app, Some(Health::Ok));
    let r = app.get(&location).await;
    assert!(r.body.contains("Connected."));
    assert!(!r.body.contains("http-equiv"));
}

#[tokio::test]
async fn connect_page_does_not_link_unsafe_urls_and_handles_expiry() {
    let app = app().await;
    connect_hub(&app, None);
    let r = app
        .get("/ui/plugins/home_connect/connect?url=javascript%3Aalert(1)&code=%3Cb%3E&until=0")
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("javascript:"), "{}", r.body);
    assert!(r.body.contains("&lt;b&gt;"));
    assert!(r.body.contains("The code has expired."));
    assert!(!r.body.contains("http-equiv"));
}

#[tokio::test]
async fn connect_is_refused_without_a_login_action_and_errors_show() {
    let app = app().await;
    app.hub
        .set_plugins(vec![plugin("lg_thinq", true, None, &["lg_thinq.refresh"])]);
    let r = app.post("/ui/plugins/lg_thinq/connect", "").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let page = app.get("/ui/plugins/lg_thinq").await;
    assert!(!page.body.contains(">Connect</button>"));

    connect_hub(&app, None);
    app.hub.script_call(
        "home_connect",
        "login",
        Err(HubError::Failed("cloud is down".into())),
    );
    let r = app.post("/ui/plugins/home_connect/connect", "").await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY);
    assert!(r.body.contains("cloud is down"));
}

#[tokio::test]
async fn test_message_calls_the_notify_action() {
    let app = app().await;
    app.hub.set_plugins(vec![plugin(
        "pushover",
        true,
        Some(Health::Ok),
        &["notify.pushover"],
    )]);
    let page = app.get("/ui/plugins/pushover").await;
    assert!(page.body.contains("Send test message"));

    let r = app.post("/ui/plugins/pushover/test", "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let calls = app.hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("notify", "pushover")
    );
    assert_eq!(
        calls[0].data,
        json!({"title": "Lar", "message": "Test message from Lar"})
    );
    let done = app.get(&r.location()).await;
    assert!(done.body.contains("Test message sent."));

    // A plugin without notify.* has no button and refuses the post.
    app.hub
        .set_plugins(vec![plugin("lg_thinq", true, None, &["lg_thinq.refresh"])]);
    let page = app.get("/ui/plugins/lg_thinq").await;
    assert!(!page.body.contains("Send test message"));
    let r = app.post("/ui/plugins/lg_thinq/test", "").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn failed_test_message_shows_the_error() {
    let app = app().await;
    app.hub
        .set_plugins(vec![plugin("pushover", true, None, &["notify.pushover"])]);
    app.hub.script_call(
        "notify",
        "pushover",
        Err(HubError::Failed("bad token".into())),
    );
    let r = app.post("/ui/plugins/pushover/test", "").await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY);
    assert!(r.body.contains("The test message failed: bad token"));
}

#[tokio::test]
async fn stylesheet_and_redirect_work() {
    let app = app().await;
    let r = app.get("/ui/style.css").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/css")
    );
    let r = app.get("/ui").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/");
}
