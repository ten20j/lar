//! The home page (`/ui/`) through the real router, with `FakeHub` and a real `Auth`.
#![cfg(all(feature = "ui", feature = "testing"))]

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
use lar_plugin_api::{AutomationInfo, EntityId, Health, RunOutcome, RunSummary, State};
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

fn state(id: &str, value: &str, attrs: serde_json::Value) -> Arc<State> {
    let t = ts("2026-11-14T22:00:00Z");
    let serde_json::Value::Object(attributes) = attrs else {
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

fn alarm_panel(value: &str, attrs: serde_json::Value) -> Arc<State> {
    state("alarm_control_panel.security", value, attrs)
}

fn failed_at(id: &str, alias: &str, finished: jiff::Timestamp) -> AutomationInfo {
    AutomationInfo {
        id: id.into(),
        alias: Some(alias.into()),
        mode: "single".into(),
        next_fire: None,
        running: 0,
        last_run: Some(RunSummary {
            started: finished,
            finished,
            outcome: RunOutcome::Failed("valve stuck".into()),
        }),
    }
}

fn hours_ago(h: i64) -> jiff::Timestamp {
    jiff::Timestamp::now() - jiff::SignedDuration::from_hours(h)
}

/// The text of one live region, from its `id` to the next `<section`.
fn region<'a>(body: &'a str, id: &str) -> &'a str {
    let at = body
        .find(&format!(r#"id="{id}""#))
        .unwrap_or_else(|| panic!("region {id}: {body}"));
    let rest = &body[at..];
    let end = rest[1..].find("<section").map_or(rest.len(), |n| n + 1);
    &rest[..end]
}

#[tokio::test]
async fn a_quiet_house_says_everything_is_working() {
    let app = app().await;
    app.hub
        .set_plugins(vec![plugin("home_connect", true, Some(Health::Ok), &[])]);
    // `app()` leaves one automation whose only failure is from 2026-11-08: too old to count.
    let r = app.get("/ui/").await;
    assert_eq!(r.status, StatusCode::OK);
    let problems = region(&r.body, "home-problems");
    assert!(problems.contains("Everything is working."), "{problems}");
    assert!(!problems.contains("Problem:"));
    // Not configured: no alarm and no people, so their sections are empty.
    assert!(!r.body.contains("Disarm") && !r.body.contains("Open alarm"));
    assert!(!r.body.contains("Who&#x27;s home") && !r.body.contains("Who's home"));
    // The page keeps the way to the System page.
    assert!(r.body.contains(r#"href="/ui/system""#));
    // The long tables moved away.
    assert!(!r.body.contains("<table>"));
}

#[tokio::test]
async fn problems_come_in_the_planned_order() {
    let app = app().await;
    app.hub.set_plugins(vec![
        plugin("pushover", true, Some(Health::Ok), &[]),
        plugin(
            "lg_thinq",
            true,
            Some(Health::Down("token expired".into())),
            &[],
        ),
        plugin("deco", true, Some(Health::Degraded("slow".into())), &[]),
        plugin("idle", false, None, &[]),
    ]);
    app.hub
        .set_automations(vec![failed_at("valves", "Water valves", hours_ago(2))]);
    app.hub.set_states(vec![alarm_panel(
        "disarmed",
        serde_json::json!({"unavailable_sensors": ["binary_sensor.back_door"]}),
    )]);
    let history = Arc::new(lar_history::testing::FakeHistory::new());
    history.set_status(lar_history::HistoryStatus {
        path: "/x".into(),
        bytes: 1,
        wal_bytes: 0,
        series: 1,
        growth_per_day: None,
        gaps: vec![],
        write_errors: 3,
        last_write: None,
    });
    app.hub.set_history(history);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-problems");
    assert!(!p.contains("Everything is working."), "{p}");
    let find = |needle: &str| p.find(needle).unwrap_or_else(|| panic!("{needle}: {p}"));
    let order = [
        find("Plugin lg_thinq is down: token expired"),
        find("Plugin deco is degraded: slow"),
        find("Automation Water valves failed: valve stuck"),
        find("Alarm sensors not reporting: binary_sensor.back_door"),
        find("History has 3 write errors"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{p}");
    assert_eq!(p.matches("Problem:").count(), 5, "{p}");
    assert!(p.contains(r#"href="/ui/plugins/lg_thinq""#));
    assert!(p.contains(r#"href="/ui/automations/valves""#));
    assert!(p.contains(r#"href="/ui/alarm""#));
    assert!(p.contains(r#"href="/ui/system""#));
}

#[tokio::test]
async fn quiet_alarm_sensors_are_listed_once_not_twice() {
    let app = app().await;
    app.hub.set_plugins(vec![plugin(
        "alarm",
        true,
        Some(Health::Degraded(
            "doors not reporting: binary_sensor.back_door".into(),
        )),
        &[],
    )]);
    app.hub.set_states(vec![alarm_panel(
        "disarmed",
        serde_json::json!({"unavailable_sensors": ["binary_sensor.back_door"]}),
    )]);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-problems");
    assert_eq!(p.matches("Problem:").count(), 1, "{p}");
    assert!(p.contains("Alarm sensors not reporting: binary_sensor.back_door"));

    // A degraded alarm with every sensor reporting still shows its own health line.
    app.hub
        .set_states(vec![alarm_panel("disarmed", serde_json::json!({}))]);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-problems");
    assert!(p.contains("Plugin alarm is degraded"), "{p}");
}

#[tokio::test]
async fn a_failed_run_is_a_problem_for_24_hours_only() {
    let app = app().await;
    app.hub
        .set_automations(vec![failed_at("old", "Old failure", hours_ago(25))]);
    let r = app.get("/ui/").await;
    assert!(region(&r.body, "home-problems").contains("Everything is working."));
    app.hub
        .set_automations(vec![failed_at("new", "New failure", hours_ago(23))]);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-problems");
    assert!(
        p.contains("Automation New failure failed: valve stuck"),
        "{p}"
    );
}

#[tokio::test]
async fn the_alarm_section_shows_the_state_and_disarm_only_when_armed() {
    let app = app().await;
    app.hub.set_states(vec![
        alarm_panel(
            "armed_away",
            serde_json::json!({"mode": "away", "auto_arm_switch": "switch.auto_arm"}),
        ),
        state("switch.auto_arm", "on", serde_json::json!({})),
    ]);
    let r = app.get("/ui/").await;
    let a = region(&r.body, "home-alarm");
    assert!(a.contains("Armed away since"), "{a}");
    assert!(a.contains("Auto-arm at night: On"), "{a}");
    assert!(a.contains(r#"href="/ui/alarm""#) && a.contains("Open alarm"));
    assert!(a.contains(r#"action="/ui/alarm/disarm""#), "{a}");
    assert!(a.contains(&format!(r#"name="csrf" value="{}""#, app.csrf)));
    assert!(a.contains(r#"role="status""#));

    app.hub.set_states(vec![
        alarm_panel(
            "disarmed",
            serde_json::json!({"auto_arm_switch": "switch.auto_arm"}),
        ),
        state("switch.auto_arm", "off", serde_json::json!({})),
    ]);
    let r = app.get("/ui/").await;
    let a = region(&r.body, "home-alarm");
    assert!(a.contains("Disarmed since"), "{a}");
    assert!(a.contains("Auto-arm at night: Off"), "{a}");
    assert!(!a.contains("Disarm</button>"), "{a}");
    assert!(!a.contains("/ui/alarm/disarm"), "{a}");
}

#[tokio::test]
async fn the_disarm_button_works_from_the_home_page() {
    let app = app().await;
    app.hub
        .set_states(vec![alarm_panel("armed_home", serde_json::json!({}))]);
    let r = app.post("/ui/alarm/disarm", "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(app.hub.calls()[0].name, "alarm_disarm");
}

#[tokio::test]
async fn the_people_section_lists_each_person() {
    let app = app().await;
    app.hub.set_states(vec![
        state(
            "device_tracker.jim",
            "home",
            serde_json::json!({"friendly_name": "Jim", "deco": "Hall"}),
        ),
        state(
            "device_tracker.stacy",
            "not_home",
            serde_json::json!({"friendly_name": "Stacy"}),
        ),
    ]);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-people");
    assert!(p.contains(r#"href="/ui/presence""#), "{p}");
    assert!(p.contains("Jim") && p.contains("Home on Hall"), "{p}");
    assert!(p.contains("Stacy") && p.contains("Away"), "{p}");
    // Without trackers the section is empty.
    app.hub.set_states(vec![]);
    let r = app.get("/ui/").await;
    let p = region(&r.body, "home-people");
    assert!(!p.contains("<li>") && !p.contains("href"), "{p}");
}

#[tokio::test]
async fn coming_up_lists_the_next_three_soonest_first() {
    let app = app().await;
    let at = |id: &str, t: &str| {
        let mut a = automation(id, Some(&format!("Auto {id}")));
        a.next_fire = Some(ts(t));
        a.last_run = None;
        a
    };
    let mut none = automation("never", Some("Auto never"));
    none.next_fire = None;
    app.hub.set_automations(vec![
        at("d", "2026-11-12T00:00:00Z"),
        at("b", "2026-11-10T00:00:00Z"),
        none,
        at("a", "2026-11-09T00:00:00Z"),
        at("c", "2026-11-11T00:00:00Z"),
    ]);
    let r = app.get("/ui/").await;
    let n = region(&r.body, "home-next");
    assert_eq!(n.matches("<li>").count(), 3, "{n}");
    let (a, b, c) = (
        n.find("Auto a").unwrap(),
        n.find("Auto b").unwrap(),
        n.find("Auto c").unwrap(),
    );
    assert!(a < b && b < c, "{n}");
    assert!(!n.contains("Auto d") && !n.contains("Auto never"));
    assert!(n.contains(r#"datetime="2026-11-09T00:00:00Z""#));
    app.hub.set_automations(vec![]);
    let r = app.get("/ui/").await;
    assert!(region(&r.body, "home-next").contains("Nothing is scheduled."));
}

#[tokio::test]
async fn every_live_region_has_an_id_and_the_page_refreshes_in_place() {
    let app = app().await;
    let r = app.get("/ui/").await;
    let b = &r.body;
    assert!(
        b.contains(r#"<main class="home" data-live-every="10">"#),
        "{b}"
    );
    assert_eq!(b.matches("data-live ").count(), 4, "{b}");
    for tag in b.split('<').filter(|t| t.contains("data-live ")) {
        assert!(tag.contains(" id=\""), "a live region without an id: {tag}");
    }
    for id in ["home-problems", "home-alarm", "home-people", "home-next"] {
        assert_eq!(b.matches(&format!(r#"id="{id}""#)).count(), 1, "{id}");
    }
    // The page script is a file, never inline, and there is no meta refresh.
    assert!(!b.contains("<script>") && !b.contains("http-equiv"));
}

#[tokio::test]
async fn names_from_devices_are_escaped() {
    let app = app().await;
    app.hub.set_plugins(vec![plugin(
        "evil<script>",
        true,
        Some(Health::Down("<script>alert(1)</script>".into())),
        &[],
    )]);
    app.hub
        .set_automations(vec![failed_at("x", "<script>alias</script>", hours_ago(1))]);
    app.hub.set_states(vec![
        alarm_panel(
            "disarmed",
            serde_json::json!({"unavailable_sensors": ["<script>door</script>"]}),
        ),
        state(
            "device_tracker.x",
            "home",
            serde_json::json!({"friendly_name": "<script>name</script>"}),
        ),
    ]);
    let r = app.get("/ui/").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<script>"), "{}", r.body);
    assert!(r.body.contains("&lt;script&gt;name"));
    assert!(r.body.contains("&lt;script&gt;alias"));
    assert!(r.body.contains("&lt;script&gt;door"));
}

#[tokio::test]
async fn the_home_page_needs_a_login() {
    let app = app().await;
    let r = raw(&app.router, "GET", "/ui/", ("", ""), "").await;
    assert_ne!(r.status, StatusCode::OK);
}
