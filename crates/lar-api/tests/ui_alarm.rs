//! The `/ui/alarm` page through the real router, with `FakeHub` and a real `Auth` (Phase 7, card UI).
//!
//! The alarm plugin does not exist in these tests: the hub holds a panel state with the section 5.5
//! attributes, and the page's actions are recorded by the fake hub.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, router};
use lar_core::MemoryKv;
use lar_plugin_api::{EntityId, State};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";
const PANEL: &str = "alarm_control_panel.security";
const SWITCH: &str = "switch.security_auto_arm";

struct Resp {
    status: StatusCode,
    location: String,
    body: String,
}

struct App {
    hub: Arc<FakeHub>,
    router: Router,
    cookie: String,
    csrf: String,
}

async fn raw(
    router: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Resp {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "lar.local:8123");
    for (k, v) in headers {
        b = b.header(*k, *v);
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
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    Resp {
        status,
        location,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn state(id: &str, value: &str, attributes: Value) -> Arc<State> {
    let t: jiff::Timestamp = "2026-11-12T06:02:00Z".parse().unwrap();
    let Value::Object(attributes) = attributes else {
        panic!("an object");
    };
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes,
        last_changed: t,
        last_updated: t,
    })
}

/// A panel with the section 5.5 attributes; `extra` overrides or adds attributes.
fn panel(value: &str, extra: Value) -> Arc<State> {
    let mut attrs = json!({
        "friendly_name": "Security",
        "mode": "away",
        "modes": ["home", "away"],
        "until": null,
        "changed_by": "web UI",
        "triggered_by": null,
        "triggered_by_name": null,
        "open_sensors": [],
        "bypassed": [],
        "unavailable_sensors": [],
        "last_arm_failure": null,
        "open_sensor_policy": "bypass",
        "auto_arm_switch": SWITCH,
    });
    if let (Some(base), Value::Object(more)) = (attrs.as_object_mut(), extra) {
        base.extend(more);
    }
    state(PANEL, value, attrs)
}

fn switch(value: &str) -> Arc<State> {
    state(SWITCH, value, json!({"friendly_name": "Security auto-arm"}))
}

async fn app() -> App {
    let hub = Arc::new(FakeHub::new());
    let router = router(ApiState {
        hub: hub.clone(),
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let bearer = format!("Bearer {TOKEN}");
    let r = raw(
        &router,
        "POST",
        "/api/lar/password",
        &[("authorization", &bearer)],
        &format!(r#"{{"password":"{PASSWORD}"}}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let mut login = Request::builder()
        .method("POST")
        .uri("/login")
        .header("host", "lar.local:8123")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("password={PASSWORD}&next=%2Fui%2F")))
        .unwrap();
    login.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = router.clone().oneshot(login).await.unwrap();
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let page = raw(&router, "GET", "/ui/", &[("cookie", &cookie)], "").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let marker = "name=\"csrf\" value=\"";
    // The status page has no form with a csrf field, so read it from the alarm page.
    hub.set_states(vec![panel("disarmed", json!({})), switch("on")]);
    let page = raw(&router, "GET", "/ui/alarm", &[("cookie", &cookie)], "").await;
    let start = page.body.find(marker).expect("a csrf field") + marker.len();
    // A disarmed panel shows no Disarm form, but the arm form carries the csrf.
    let csrf = page.body[start..].split('"').next().unwrap().to_string();
    hub.set_states(Vec::new());
    App {
        hub,
        router,
        cookie,
        csrf,
    }
}

impl App {
    async fn get(&self, path: &str) -> Resp {
        raw(&self.router, "GET", path, &[("cookie", &self.cookie)], "").await
    }

    async fn post(&self, path: &str, body: &str) -> Resp {
        let body = format!("csrf={}&{body}", self.csrf);
        self.post_raw(path, &body).await
    }

    async fn post_raw(&self, path: &str, body: &str) -> Resp {
        raw(
            &self.router,
            "POST",
            path,
            &[("cookie", &self.cookie)],
            body,
        )
        .await
    }
}

fn pos(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle:?} missing in {body}"))
}

/// What the page shows for 2026-11-12T06:02:31Z. The page uses the hub machine's time zone.
fn until_text() -> String {
    let t: jiff::Timestamp = "2026-11-12T06:02:31Z".parse().unwrap();
    t.to_zoned(jiff::tz::TimeZone::system())
        .strftime("until %-I:%M:%S %p")
        .to_string()
}

fn armed_away() -> Arc<State> {
    panel(
        "armed_away",
        json!({
            "until": "2026-11-12T06:02:31Z",
            "bypassed": ["Front door"],
            "unavailable_sensors": ["Garage side door"],
        }),
    )
}

#[tokio::test]
async fn an_armed_panel_shows_its_state_doors_and_buttons_in_order() {
    let app = app().await;
    app.hub.set_states(vec![armed_away(), switch("on")]);
    let r = app.get("/ui/alarm").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Armed away"), "{}", r.body);
    assert!(r.body.contains(&until_text()), "{}", r.body);
    assert!(r.body.contains("Front door") && r.body.contains("Garage side door"));
    let disarm = pos(&r.body, ">Disarm<");
    assert!(disarm < pos(&r.body, ">Arm home<"));
    assert!(pos(&r.body, ">Arm home<") < pos(&r.body, ">Arm away<"));
    assert!(r.body.contains("Auto-arm at night: On"));
    assert!(r.body.contains(">Turn off<"));
    assert!(!r.body.contains(r#"name="force""#));
    assert!(r.body.contains("<title>Alarm – Lar</title>"));

    app.hub.set_states(vec![
        panel("armed_away", json!({"open_sensor_policy": "refuse"})),
        switch("off"),
    ]);
    let r = app.get("/ui/alarm").await;
    assert!(r.body.contains(r#"name="force""#));
    assert!(r.body.contains("Arm even if a door is open"));
    assert!(r.body.contains("Auto-arm at night: Off"));
    assert!(r.body.contains(">Turn on<"));
}

#[tokio::test]
async fn a_disarmed_panel_has_no_disarm_button() {
    let app = app().await;
    app.hub
        .set_states(vec![panel("disarmed", json!({})), switch("on")]);
    let r = app.get("/ui/alarm").await;
    assert!(r.body.contains("Disarmed"));
    assert!(!r.body.contains(">Disarm<"));
    assert!(r.body.contains(">Arm home<"));
}

#[tokio::test]
async fn without_a_panel_the_page_says_so() {
    let app = app().await;
    let r = app.get("/ui/alarm").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("No alarm configured"));
    assert!(!r.body.contains(">Disarm<"));
}

#[tokio::test]
async fn arming_calls_the_panel_action_and_checks_the_csrf() {
    let app = app().await;
    app.hub
        .set_states(vec![panel("disarmed", json!({})), switch("on")]);
    let r = app.post("/ui/alarm/arm", "mode=away&force=on").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location, "/ui/alarm");
    let calls = app.hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].domain, "alarm_control_panel");
    assert_eq!(calls[0].name, "alarm_arm_away");
    assert_eq!(calls[0].target, vec![EntityId::new(PANEL).unwrap()]);
    assert_eq!(
        calls[0].data,
        json!({"force": true, "changed_by": "web UI"})
    );

    // Without the force box the call says false.
    app.post("/ui/alarm/arm", "mode=home").await;
    assert_eq!(
        app.hub.calls()[1].data,
        json!({"force": false, "changed_by": "web UI"})
    );

    // No csrf field, or a wrong one: 403 and no call.
    let r = app.post_raw("/ui/alarm/arm", "mode=away").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app.post_raw("/ui/alarm/arm", "csrf=wrong&mode=away").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(app.hub.calls().len(), 2);
}

#[tokio::test]
async fn disarming_calls_alarm_disarm() {
    let app = app().await;
    app.hub.set_states(vec![armed_away(), switch("on")]);
    let r = app.post("/ui/alarm/disarm", "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let calls = app.hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "alarm_disarm");
    assert_eq!(calls[0].target, vec![EntityId::new(PANEL).unwrap()]);
    assert_eq!(calls[0].data, json!({"changed_by": "web UI"}));
    let r = app.post_raw("/ui/alarm/disarm", "").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(app.hub.calls().len(), 1);
}

#[tokio::test]
async fn the_auto_arm_switch_turns_on_and_off_and_rejects_other_values() {
    let app = app().await;
    app.hub
        .set_states(vec![panel("disarmed", json!({})), switch("on")]);
    let r = app.post("/ui/alarm/auto_arm", "on=0").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = app.post("/ui/alarm/auto_arm", "on=1").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let calls = app.hub.calls();
    assert_eq!(calls.len(), 2);
    for (call, name) in calls.iter().zip(["turn_off", "turn_on"]) {
        assert_eq!(call.domain, "switch");
        assert_eq!(call.name, name);
        assert_eq!(call.target, vec![EntityId::new(SWITCH).unwrap()]);
        assert_eq!(call.data, json!({}));
    }
    let r = app.post("/ui/alarm/auto_arm", "on=2").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.hub.calls().len(), 2);
}

#[tokio::test]
async fn a_refusal_from_the_hub_is_shown_with_a_422() {
    let app = app().await;
    app.hub
        .set_states(vec![panel("disarmed", json!({})), switch("on")]);
    app.hub.script_call(
        "alarm_control_panel",
        "alarm_arm_away",
        Err(HubError::BadRequest("Front door is open".into())),
    );
    let r = app.post("/ui/alarm/arm", "mode=away").await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("Front door is open"), "{}", r.body);
    assert!(r.body.contains(">Arm away<"), "the page is still usable");
}

#[tokio::test]
async fn the_page_reloads_itself_only_while_something_is_counting_down() {
    let app = app().await;
    let refresh = r#"<meta http-equiv="refresh""#;
    for (s, want) in [
        ("arming", true),
        ("pending", true),
        ("triggered", true),
        ("disarmed", false),
        ("armed_away", false),
    ] {
        app.hub.set_states(vec![panel(s, json!({})), switch("on")]);
        let r = app.get("/ui/alarm").await;
        assert_eq!(r.body.contains(refresh), want, "{s}");
    }
}

#[tokio::test]
async fn the_status_page_has_an_alarm_line_and_the_nav_a_link_only_with_a_panel() {
    let app = app().await;
    let r = app.get("/ui/").await;
    assert!(r.body.contains(r#"id="home-alarm""#));
    assert!(!r.body.contains("Open alarm"));
    assert!(!r.body.contains(r#"<a href="/ui/alarm">Alarm</a>"#));
    assert!(!r.body.contains(r#"href="/ui/alarm""#));

    app.hub.set_states(vec![armed_away(), switch("on")]);
    let r = app.get("/ui/").await;
    assert!(r.body.contains("Armed away since "), "{}", r.body);
    assert!(r.body.contains("Open alarm"));
    // The nav link is on other pages too.
    let r = app.get("/ui/presence").await;
    assert!(r.body.contains(r#"<a href="/ui/alarm">Alarm</a>"#));
}
