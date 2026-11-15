//! The System page (`/ui/system`) through the real router, with `FakeHub` and a real `Auth`.
#![cfg(all(feature = "ui", feature = "testing"))]
// The helpers below are shared with the cards that extend this file (SY).
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, PluginInfo, router};
use lar_core::MemoryKv;
use lar_plugin_api::{Attributes, AutomationInfo, EntityId, Health, RunOutcome, RunSummary, State};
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
    hub.set_automations(vec![automation("midnight")]);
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

fn plugin(domain: &str, entities: &[&str]) -> PluginInfo {
    PluginInfo {
        domain: domain.into(),
        configured: true,
        health: Some(Health::Ok),
        entities: entities.iter().map(|e| (*e).to_string()).collect(),
        actions: vec![],
    }
}

fn automation(id: &str) -> AutomationInfo {
    AutomationInfo {
        id: id.into(),
        alias: None,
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

fn entity(id: &str, state: &str, name: Option<&str>) -> Arc<State> {
    let mut attributes = Attributes::new();
    if let Some(n) = name {
        attributes.insert("friendly_name".into(), serde_json::json!(n));
    }
    let t = ts("2026-01-02T03:04:05Z");
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: state.into(),
        attributes,
        last_changed: t,
        last_updated: t,
    })
}

/// Two plugins (`zeta` listed first), and one entity nobody owns.
async fn populated() -> App {
    let app = app().await;
    app.hub.set_plugins(vec![
        plugin("zeta", &["light.lamp", "light.beta"]),
        plugin("alpha", &["sensor.kitchen"]),
    ]);
    app.hub.set_states(vec![
        entity("sensor.kitchen", "21.5", Some("Kitchen temperature")),
        entity("light.lamp", "on", None),
        entity("light.beta", "off", Some("beta light")),
        entity("sensor.orphan", "3", Some("Orphan")),
    ]);
    app
}

fn pos(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle} not found in {body}"))
}

#[tokio::test]
async fn the_page_keeps_every_old_section() {
    let app = app().await;
    app.hub.set_plugins(vec![
        plugin("home_connect", &[]),
        PluginInfo {
            configured: false,
            health: None,
            ..plugin("pushover", &[])
        },
    ]);
    app.hub
        .set_automations(vec![automation("midnight"), automation("bare")]);
    let r = app.get("/ui/system").await;
    assert_eq!(r.status, StatusCode::OK);
    let b = &r.body;
    assert!(b.contains("home_connect"));
    assert!(b.contains(r#"href="/ui/plugins/pushover">Set up</a>"#));
    assert!(b.contains(r#"href="/ui/automations/bare">bare</a>"#));
    assert!(b.contains("failed: dishwasher offline"));
    assert!(b.contains(r#"href="/ui/automations/midnight/run">Run now</a>"#));
    assert!(b.contains("No entities."));
    assert!(b.contains(r#"<main data-live-every="10">"#));
    // The plugins, automations and entities are live regions with ids; the filter form is not.
    for id in ["system-plugins", "system-automations", "system-entities"] {
        assert!(b.contains(&format!(r#"id="{id}" data-live"#)), "{id}");
    }
    let form = pos(b, r#"<form method="get""#);
    let end = pos(&b[form..], "</form>") + form;
    assert!(!b[form..end].contains("data-live"));
    // Section order: plugins, automations, entities.
    assert!(pos(b, "<h2>Plugins") < pos(b, "<h2>Automations"));
    assert!(pos(b, "<h2>Automations") < pos(b, "<h2>Entities"));
}

#[tokio::test]
async fn entities_are_grouped_by_plugin_in_plugin_order_with_other_last() {
    let app = populated().await;
    let b = app.get("/ui/system").await.body;
    let zeta = pos(&b, "<summary>zeta (2)</summary>");
    let alpha = pos(&b, "<summary>alpha (1)</summary>");
    let other = pos(&b, "<summary>Other (1)</summary>");
    assert!(zeta < alpha && alpha < other, "{b}");
    assert_eq!(b.matches("<details open").count(), 3);
    // Sorted case-insensitively by name within a group: "beta light" before "light.lamp".
    assert!(pos(&b, ">beta light</a>") < pos(&b, ">light.lamp</a>"));
    // An entity without a friendly name shows its id, with no second line.
    assert!(b.contains(r#"href="/ui/entities/light.lamp">light.lamp</a>"#));
    assert_eq!(b.matches(">light.lamp</small>").count(), 0);
    // An entity with a name shows the id in small muted text.
    assert!(b.contains(r#"<small class="muted entity-id">sensor.kitchen</small>"#));
    assert!(b.contains(r#"datetime="2026-01-02T03:04:05Z""#));
}

#[tokio::test]
async fn a_group_with_no_entities_is_hidden() {
    let app = app().await;
    app.hub.set_plugins(vec![plugin("empty", &["sensor.gone"])]);
    app.hub.set_states(vec![entity("sensor.x", "1", None)]);
    let b = app.get("/ui/system").await.body;
    assert!(!b.contains("empty ("), "{b}");
    assert!(b.contains("<summary>Other (1)</summary>"));
}

#[tokio::test]
async fn the_filter_matches_name_or_id_in_any_case() {
    let app = populated().await;
    // By name, mixed case.
    let b = app.get("/ui/system?q=KITCHEN").await.body;
    assert!(b.contains("Kitchen temperature"));
    assert!(!b.contains("light.lamp") && !b.contains("Orphan"));
    assert!(b.contains("<summary>alpha (1)</summary>"));
    assert!(!b.contains("<summary>zeta"), "empty groups are hidden");
    // By id only: the friendly name does not contain it.
    let b = app.get("/ui/system?q=sensor.orph").await.body;
    assert!(b.contains("Orphan") && !b.contains("Kitchen temperature"));
    // The count counts matches only.
    let b = app.get("/ui/system?q=light").await.body;
    assert!(b.contains("<summary>zeta (2)</summary>"), "{b}");
    // The value stays in the box.
    assert!(b.contains(r#"name="q" value="light""#));
}

#[tokio::test]
async fn the_filter_with_no_match_or_an_empty_value() {
    let app = populated().await;
    let b = app.get("/ui/system?q=nothing-like-this").await.body;
    assert!(b.contains("No entities match."));
    assert!(!b.contains("<details"));
    let b = app.get("/ui/system?q=").await.body;
    assert!(!b.contains("No entities match."));
    assert_eq!(b.matches("<details open").count(), 3);
    assert!(b.contains(r#"name="q" value="""#));
}

#[tokio::test]
async fn the_filter_value_is_escaped() {
    let app = populated().await;
    let b = app
        .get("/ui/system?q=%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E")
        .await
        .body;
    assert!(!b.contains("<script>alert"), "{b}");
    assert!(b.contains("&lt;script&gt;"));
}

#[tokio::test]
async fn a_device_name_is_escaped() {
    let app = app().await;
    app.hub
        .set_states(vec![entity("sensor.x", "1", Some("<script>x</script>"))]);
    let b = app.get("/ui/system").await.body;
    assert!(!b.contains("<script>x"));
    assert!(b.contains("&lt;script&gt;x"));
}

#[tokio::test]
async fn unavailable_rows_are_dimmed_and_say_so() {
    let app = app().await;
    app.hub.set_states(vec![
        entity("sensor.dead", "unavailable", Some("Dead sensor")),
        entity("sensor.alive", "5", Some("Live sensor")),
    ]);
    let b = app.get("/ui/system").await.body;
    assert_eq!(
        b.matches(r#"<tr id="row-sensor.dead" class="muted">"#)
            .count(),
        1,
        "{b}"
    );
    assert!(b.contains("(unavailable)"));
    assert!(pos(&b, r#"<tr id="row-sensor.dead" class="muted">"#) < pos(&b, "Dead sensor"));
    assert!(pos(&b, "Dead sensor") < pos(&b, "Live sensor"));
    assert_eq!(b.matches("(unavailable)").count(), 1);
}
