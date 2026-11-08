//! Card U: the entity page through the real router, with `FakeHub` and a real `Auth`.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, PluginInfo, router};
use lar_core::MemoryKv;
use lar_plugin_api::{EntityId, State};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";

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
        body: String::from_utf8_lossy(&bytes)
            .replace("&#x2f;", "/")
            .replace("&quot;", "\""),
    }
}

fn state(id: &str, value: &str, attributes: Value) -> Arc<State> {
    let t: jiff::Timestamp = "2026-11-08T08:00:00Z".parse().unwrap();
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

fn heater() -> Arc<State> {
    state(
        "climate.study",
        "heat",
        json!({
            "hvac_modes": ["off", "heat", "fan_only"],
            "min_temp": 50, "max_temp": 90, "target_temp_step": 5, "temperature": 68,
        }),
    )
}

fn owner(domain: &str, entities: &[&str], actions: &[&str]) -> PluginInfo {
    PluginInfo {
        domain: domain.into(),
        configured: true,
        health: None,
        entities: entities.iter().map(|s| (*s).to_string()).collect(),
        actions: actions.iter().map(|s| (*s).to_string()).collect(),
    }
}

async fn app() -> App {
    let hub = Arc::new(FakeHub::new());
    hub.set_state(heater());
    hub.set_state(state("switch.lamp", "off", json!({})));
    hub.set_state(state("sensor.temp", "21", json!({"unit": "C"})));
    hub.set_plugins(vec![
        owner(
            "dyson",
            &["climate.study"],
            &[
                "climate.set_hvac_mode",
                "climate.set_temperature",
                "climate.turn_off",
                "fan.set_percentage",
            ],
        ),
        owner(
            "hue",
            &["switch.lamp"],
            &["switch.turn_on", "switch.turn_off"],
        ),
        owner("env", &["sensor.temp"], &["sensor.refresh_x"]),
    ]);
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
    let login = axum::http::Request::builder()
        .method("POST")
        .uri("/login")
        .header("host", "lar.local:8123")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("password={PASSWORD}&next=%2Fui%2F")))
        .unwrap();
    let mut login = login;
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
    let page = raw(
        &router,
        "GET",
        "/ui/entities/switch.lamp",
        &[("cookie", &cookie)],
        "",
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let marker = "name=\"csrf\" value=\"";
    let start = page.body.find(marker).expect("a csrf field") + marker.len();
    let csrf = page.body[start..].split('"').next().unwrap().to_string();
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

    async fn post(&self, id: &str, body: &str) -> Resp {
        let body = format!("csrf={}&{body}", self.csrf);
        self.post_raw(id, &body).await
    }

    async fn post_raw(&self, id: &str, body: &str) -> Resp {
        raw(
            &self.router,
            "POST",
            &format!("/ui/entities/{id}/call"),
            &[("cookie", &self.cookie)],
            body,
        )
        .await
    }
}

#[tokio::test]
async fn status_page_links_each_entity() {
    let app = app().await;
    let r = app.get("/ui/").await;
    assert!(
        r.body.contains(r#"href="/ui/entities/climate.study""#),
        "{}",
        r.body
    );
    assert!(r.body.contains(r#"href="/ui/entities/sensor.temp""#));
}

#[tokio::test]
async fn climate_page_shows_state_attributes_owner_and_controls() {
    let app = app().await;
    let r = app.get("/ui/entities/climate.study").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("hvac_modes"));
    assert!(
        r.body.contains(r#"["off","heat","fan_only"]"#),
        "{}",
        r.body
    );
    assert!(r.body.contains(r#"href="/ui/plugins/dyson""#));
    for mode in ["off", "heat", "fan_only"] {
        assert!(
            r.body.contains(&format!(r#"<option value="{mode}""#)),
            "{mode}"
        );
    }
    assert!(r.body.contains(r#"<option value="heat" selected>"#));
    assert!(r.body.contains(r#"min="50""#), "{}", r.body);
    assert!(r.body.contains(r#"max="90""#));
    assert!(r.body.contains(r#"step="5""#));
    assert!(r.body.contains(r#"value="68""#));
    assert!(r.body.contains("Last updated"));
}

#[tokio::test]
async fn set_hvac_mode_calls_once_and_redirects() {
    let app = app().await;
    let r = app
        .post("climate.study", "action=climate.set_hvac_mode&v=off")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        r.location,
        "/ui/entities/climate.study?done=climate.set_hvac_mode"
    );
    let calls = app.hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].domain, "climate");
    assert_eq!(calls[0].name, "set_hvac_mode");
    assert_eq!(
        calls[0].target,
        vec![EntityId::new("climate.study").unwrap()]
    );
    assert_eq!(calls[0].data, json!({"hvac_mode": "off"}));

    let done = app.get(&r.location).await;
    assert!(done.body.contains("Done: climate.set_hvac_mode"));
}

#[tokio::test]
async fn set_temperature_sends_a_number_and_checks_range() {
    let app = app().await;
    let r = app
        .post("climate.study", "action=climate.set_temperature&v=70")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(app.hub.calls()[0].data, json!({"temperature": 70}));
    assert!(app.hub.calls()[0].data["temperature"].is_number());

    let r = app
        .post("climate.study", "action=climate.set_temperature&v=200")
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("out of range"));
    let r = app
        .post("climate.study", "action=climate.set_temperature&v=abc")
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.hub.calls().len(), 1);
}

#[tokio::test]
async fn select_value_outside_options_is_rejected() {
    let app = app().await;
    let r = app
        .post("climate.study", "action=climate.set_hvac_mode&v=cool")
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(app.hub.calls().is_empty());
}

#[tokio::test]
async fn unregistered_action_is_rejected() {
    let app = app().await;
    let r = app
        .post("climate.study", "action=climate.set_humidity&v=40")
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(app.hub.calls().is_empty());
}

#[tokio::test]
async fn fallback_textarea_passes_objects_only() {
    let app = app().await;
    let r = app.get("/ui/entities/sensor.temp").await;
    // `sensor.refresh_x` is a sensor-domain action, so the fallback is drawn for it.
    assert!(r.body.contains("data (a JSON object)"));
    let ok = app
        .post(
            "sensor.temp",
            "action=sensor.refresh_x&data=%7B%22a%22%3A+1%7D",
        )
        .await;
    assert_eq!(ok.status, StatusCode::SEE_OTHER);
    assert_eq!(app.hub.calls()[0].data, json!({"a": 1}));
    let empty = app
        .post("sensor.temp", "action=sensor.refresh_x&data=")
        .await;
    assert_eq!(empty.status, StatusCode::SEE_OTHER);
    assert_eq!(app.hub.calls()[1].data, json!({}));
    for bad in ["%5B1%5D", "%7Bbroken"] {
        let r = app
            .post(
                "sensor.temp",
                &format!("action=sensor.refresh_x&data={bad}"),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(app.hub.calls().len(), 2);
}

#[tokio::test]
async fn csrf_is_required() {
    let app = app().await;
    let body = "action=climate.turn_off";
    let missing = app.post_raw("climate.study", body).await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    let wrong = app
        .post_raw("climate.study", &format!("csrf=nope&{body}"))
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert!(app.hub.calls().is_empty());
    let right = app.post("climate.study", body).await;
    assert_eq!(right.status, StatusCode::SEE_OTHER);
    assert_eq!(app.hub.calls()[0].data, json!({}));
}

#[tokio::test]
async fn hub_failure_is_shown_on_the_page() {
    let app = app().await;
    app.hub.script_call(
        "climate",
        "set_hvac_mode",
        Err(HubError::Failed("heater unreachable".into())),
    );
    let r = app
        .post("climate.study", "action=climate.set_hvac_mode&v=off")
        .await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(r.body.contains("heater unreachable"));
    assert!(r.body.contains("climate.study"));
}

#[tokio::test]
async fn unknown_entity_is_404() {
    let app = app().await;
    assert_eq!(
        app.get("/ui/entities/sensor.nope").await.status,
        StatusCode::NOT_FOUND
    );
    let r = app.post("sensor.nope", "action=sensor.x").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn switch_has_buttons_and_sensor_has_none() {
    let app = app().await;
    let r = app.get("/ui/entities/switch.lamp").await;
    assert!(r.body.contains("Turn on"));
    assert!(r.body.contains("Turn off"));
    assert!(!r.body.contains("<select"));
    let r = app.post("switch.lamp", "action=switch.turn_on").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    let none = PluginInfo {
        actions: vec![],
        ..owner("env", &["sensor.temp"], &[])
    };
    app.hub.set_plugins(vec![none]);
    let r = app.get("/ui/entities/sensor.temp").await;
    assert!(r.body.contains("No controls."));
    assert!(
        !r.body
            .contains("<form method=\"post\" action=\"/ui/entities")
    );
}
