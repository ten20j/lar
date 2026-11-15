//! Card LV: the script `/ui/app.js` and the pages it updates in place (D115, D118, D119, D120).
//! No Rust test runs the script; these tests check its size and the markup it depends on.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, PluginInfo, router};
use lar_core::MemoryKv;
use lar_plugin_api::{EntityId, Health, State};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";
const APP_JS: &str = include_str!("../templates/app.js");
/// The live run page needs a run in progress, which the fake hub cannot hold, so its template
/// source is checked directly.
const RUN_LIVE: &str = include_str!("../templates/run_live.html");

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

async fn raw(router: &Router, method: &str, path: &str, cookie: &str, body: &str) -> Resp {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "lar.local:8123");
    if !cookie.is_empty() {
        b = b.header("cookie", cookie);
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

fn panel(value: &str) -> Arc<State> {
    state(
        "alarm_control_panel.security",
        value,
        json!({
            "friendly_name": "Security", "mode": "away", "modes": ["home", "away"],
            "until": null, "changed_by": "web UI", "triggered_by": null,
            "triggered_by_name": null, "open_sensors": [], "bypassed": [],
            "unavailable_sensors": [], "last_arm_failure": null,
            "open_sensor_policy": "bypass", "auto_arm_switch": "switch.security_auto_arm",
        }),
    )
}

fn switch() -> Arc<State> {
    state(
        "switch.security_auto_arm",
        "on",
        json!({"friendly_name": "Security auto-arm"}),
    )
}

async fn app() -> App {
    let hub = Arc::new(FakeHub::new());
    let router = router(ApiState {
        hub: hub.clone(),
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let bearer = format!("Bearer {TOKEN}");
    let mut set = Request::builder()
        .method("POST")
        .uri("/api/lar/password")
        .header("host", "lar.local:8123")
        .header("authorization", bearer)
        .body(Body::from(format!(r#"{{"password":"{PASSWORD}"}}"#)))
        .unwrap();
    set.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    assert_eq!(
        router.clone().oneshot(set).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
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
    // A disarmed panel shows the arm form, which carries the csrf field.
    hub.set_states(vec![panel("disarmed"), switch()]);
    let page = raw(&router, "GET", "/ui/alarm", &cookie, "").await;
    let marker = "name=\"csrf\" value=\"";
    let start = page.body.find(marker).expect("a csrf field") + marker.len();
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
        raw(&self.router, "GET", path, &self.cookie, "").await
    }
}

/// The text of every `data-live` element's opening tag.
fn live_tags(body: &str) -> Vec<&str> {
    body.match_indices("data-live")
        .filter(|(i, _)| !body[*i..].starts_with("data-live-every"))
        .map(|(i, _)| {
            let start = body[..i].rfind('<').unwrap();
            let end = i + body[i..].find('>').unwrap();
            &body[start..end]
        })
        .collect()
}

/// Every `<meta http-equiv="refresh"` in the page sits between `<noscript>` and `</noscript>`.
fn refresh_only_in_noscript(body: &str) -> bool {
    let needle = r#"<meta http-equiv="refresh""#;
    body.match_indices(needle).all(|(i, _)| {
        let open = body[..i].rfind("<noscript>");
        let close = body[..i].rfind("</noscript>");
        matches!((open, close), (Some(o), None) if o < i)
            || matches!((open, close), (Some(o), Some(c)) if o > c)
    })
}

#[test]
fn the_script_is_small_and_never_assigns_inner_html() {
    assert!(
        APP_JS.len() < 4096,
        "app.js is {} bytes, the limit is 4096",
        APP_JS.len()
    );
    // D118: the one place that puts fetched markup in the page uses `importNode` and
    // `replaceWith` on nodes of a parsed same-origin page, so no `innerHTML =` exists at all.
    assert!(!APP_JS.contains("innerHTML ="), "no innerHTML assignment");
    assert!(!APP_JS.contains("innerHTML="));
    // outerHTML is only read (to tell whether a region changed), never assigned.
    assert!(!APP_JS.contains("outerHTML ="));
    assert!(!APP_JS.contains("outerHTML="));
    assert!(!APP_JS.contains("insertAdjacentHTML"));
    assert!(APP_JS.contains(r#""use strict""#));
    assert!(APP_JS.contains("X-Lar-Live"));
}

#[tokio::test]
async fn the_script_is_served_and_every_page_loads_it() {
    let app = app().await;
    let signed_out = raw(&app.router, "GET", "/ui/app.js", "", "").await;
    assert_eq!(signed_out.status, StatusCode::OK);
    assert_eq!(signed_out.body, APP_JS);
    let page = app.get("/ui/alarm").await;
    assert!(
        page.body
            .contains(r#"<script src="/ui/app.js" defer></script>"#)
    );
}

#[tokio::test]
async fn the_alarm_page_reloads_only_inside_noscript_and_live_regions_have_ids() {
    let app = app().await;
    for (s, refresh) in [
        ("arming", true),
        ("pending", true),
        ("triggered", true),
        ("disarmed", false),
        ("armed_away", false),
    ] {
        app.hub.set_states(vec![panel(s), switch()]);
        let r = app.get("/ui/alarm").await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(
            r.body.contains(r#"<meta http-equiv="refresh""#),
            refresh,
            "{s}"
        );
        assert!(refresh_only_in_noscript(&r.body), "{s}: {}", r.body);
        assert!(
            r.body
                .contains(r#"<main class="alarm" data-live-every="5">"#)
        );
        let tags = live_tags(&r.body);
        assert_eq!(tags.len(), 1, "{s}");
        assert!(tags[0].contains(r#"id="alarm-state""#), "{}", tags[0]);
        assert!(
            tags[0].contains(&format!(r#"data-state="{s}""#)),
            "{}",
            tags[0]
        );
    }
}

#[tokio::test]
async fn no_button_that_acts_is_inside_a_live_region() {
    let app = app().await;
    app.hub.set_states(vec![panel("armed_away"), switch()]);
    let r = app.get("/ui/alarm").await;
    let start = r.body.find(r#"id="alarm-state""#).expect("the live region");
    let end = start + r.body[start..].find("</div>").unwrap();
    let inside = &r.body[start..end];
    assert!(
        !inside.contains("<form") && !inside.contains("<button"),
        "{inside}"
    );
    // The Disarm and arm forms are still on the page, before and after the region.
    let disarm = r.body.find(">Disarm<").expect("a Disarm button");
    assert!(disarm < start);
    assert!(r.body.find(">Arm home<").unwrap() > end);
    assert!(r.body.find(">Turn off<").unwrap() > end);
}

#[tokio::test]
async fn a_page_without_a_panel_does_not_poll() {
    let app = app().await;
    let r = app.get("/ui/alarm").await;
    assert!(r.body.contains("No alarm configured"));
    assert!(!r.body.contains("data-live"));
}

#[tokio::test]
async fn the_connect_page_has_its_refresh_in_noscript_and_a_live_region() {
    let app = app().await;
    let info = |health| PluginInfo {
        domain: "home_connect".into(),
        configured: true,
        health: Some(health),
        entities: vec![],
        actions: vec!["home_connect.login".into()],
    };
    app.hub
        .set_plugins(vec![info(Health::Down("not signed in".into()))]);
    app.hub.script_call(
        "home_connect",
        "login",
        Ok(json!({"url": "https://example.com/v", "code": "ABCD-1234", "expires_in": 300})),
    );
    let r = raw(
        &app.router,
        "POST",
        "/ui/plugins/home_connect/connect",
        &app.cookie,
        &format!("csrf={}", app.csrf),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = app.get(&r.location).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"<meta http-equiv="refresh" content="5; url="#)
    );
    assert!(refresh_only_in_noscript(&page.body), "{}", page.body);
    assert!(page.body.contains(r#"<main data-live-every="5">"#));
    let tags = live_tags(&page.body);
    assert_eq!(tags.len(), 1);
    assert!(tags[0].contains(r#"id="connect-state""#));

    // Once connected, the page no longer asks to be updated.
    app.hub.set_plugins(vec![info(Health::Ok)]);
    let page = app.get(&r.location).await;
    assert!(page.body.contains("Connected."));
    assert!(!page.body.contains("http-equiv"));
    assert!(!page.body.contains("data-live-every"));
}

#[test]
fn the_live_run_page_updates_every_second_with_its_refresh_in_noscript() {
    assert!(refresh_only_in_noscript(RUN_LIVE));
    assert!(RUN_LIVE.contains(r#"<noscript><meta http-equiv="refresh" content="1"></noscript>"#));
    assert!(RUN_LIVE.contains(r#"<main data-live-every="1">"#));
    let tags = live_tags(RUN_LIVE);
    assert_eq!(tags.len(), 1);
    assert!(tags[0].contains(r#"id="run-live""#));
    assert!(
        !RUN_LIVE.contains("<form"),
        "nothing to submit on this page"
    );
}
