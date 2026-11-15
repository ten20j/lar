//! The home page (`/ui/`) through the real router, with `FakeHub` and a real `Auth`.
#![cfg(all(feature = "ui", feature = "testing"))]
// The helpers below are shared with the cards that extend this file (HM).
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

fn plugin(domain: &str, configured: bool, health: Option<Health>, actions: &[&str]) -> PluginInfo {
    PluginInfo {
        domain: domain.into(),
        configured,
        health,
        entities: vec![format!("sensor.{domain}_x")],
        actions: actions.iter().map(|a| (*a).to_string()).collect(),
    }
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
    // The page script is a file, never inline.
    assert!(!b.contains("<script>"));
}
