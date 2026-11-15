//! The `/ui/presence` page through the real router (F0 checked the route; card UI added the content).
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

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

fn state(id: &str, value: &str, attributes: Value) -> Arc<State> {
    let t: jiff::Timestamp = "2026-11-11T22:00:00Z".parse().unwrap();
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

fn people(hub: &FakeHub) {
    hub.set_states(vec![
        state(
            "device_tracker.stacy",
            "not_home",
            json!({"friendly_name": "Stacy", "away_since": "2026-11-01T00:00:00Z"}),
        ),
        state(
            "device_tracker.jim",
            "home",
            json!({"friendly_name": "Jim", "deco": "Living room", "connection": "5 GHz"}),
        ),
        state("binary_sensor.adult_home", "on", json!({})),
    ]);
}

async fn get(hub: Arc<FakeHub>, path: &str) -> (StatusCode, String) {
    let app = router(ApiState {
        hub,
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let mut req = Request::builder()
        .uri(path)
        .header("host", "lar.local:8123")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn clients_reply() -> Value {
    json!({
        "updated": "2026-11-11T23:40:00Z",
        "units": [
            {"mac": "aa:aa:aa:aa:aa:01", "name": "Living room", "ip": "192.168.68.1", "main": true, "model": "X55", "firmware": "1"},
            {"mac": "aa:aa:aa:aa:aa:02", "name": "Study", "ip": "192.168.68.2", "main": false, "model": "X20", "firmware": "1"}
        ],
        "clients": [
            {"mac": "bb:bb:bb:bb:bb:01", "name": "Jim's iPhone", "ip": "192.168.68.20", "unit": "Living room",
             "connection": "5 GHz", "interface": "main", "online": true, "person": "Jim"},
            {"mac": "bb:bb:bb:bb:bb:02", "name": "<script>alert(1)</script>", "ip": "192.168.68.21", "unit": "Living room",
             "connection": "2.4 GHz", "interface": "main", "online": false, "person": null},
            {"mac": "bb:bb:bb:bb:bb:03", "name": "Printer", "ip": "192.168.68.22", "unit": "Study",
             "connection": "wired", "interface": "main", "online": true, "person": null}
        ]
    })
}

fn pos(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle:?} missing in {body}"))
}

#[tokio::test]
async fn the_presence_page_answers_200_with_the_api_token() {
    let (status, body) = get(Arc::new(FakeHub::new()), "/ui/presence").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Who's home") || body.contains("Who&#x27;s home"));
}

#[tokio::test]
async fn people_are_sorted_by_name_with_their_state_and_a_link() {
    let hub = Arc::new(FakeHub::new());
    people(&hub);
    hub.script_call("deco", "clients", Ok(clients_reply()));
    let (_, body) = get(hub.clone(), "/ui/presence").await;
    let jim = pos(&body, ">Jim</a>");
    assert!(jim < pos(&body, ">Stacy</a>"));
    assert!(
        body.contains("/ui/entities/device_tracker.jim") || body.contains("device_tracker.jim")
    );
    assert!(body.contains("Home on Living room · 5 GHz"));
    assert!(body.contains("Away since "));
    assert!(body.contains("Adult home: yes"));
    let calls = hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("deco", "clients")
    );
    assert!(calls[0].target.is_empty());
}

#[tokio::test]
async fn units_and_clients_come_in_order_with_the_person_column() {
    let hub = Arc::new(FakeHub::new());
    people(&hub);
    hub.script_call("deco", "clients", Ok(clients_reply()));
    let (_, body) = get(hub, "/ui/presence").await;
    assert!(
        body.contains("Devices on the network (2)"),
        "only online devices are counted"
    );
    let living = pos(&body, "Living room <span");
    let iphone = pos(&body, "Jim&#x27;s iPhone");
    let study = pos(&body, "Study <span");
    let printer = pos(&body, "Printer");
    assert!(living < iphone && iphone < study && study < printer);
    assert!(body.contains("X55") && body.contains("192.168.68.1"));
    assert!(body.contains("bb:bb:bb:bb:bb:03"));
    // The tracked client shows its person; the offline one is greyed.
    assert!(body.contains("<td>Jim</td></tr>"));
    assert!(body.contains(r#"<tr class="muted"><td>&lt;script&gt;"#));
}

#[tokio::test]
async fn a_device_name_is_escaped() {
    let hub = Arc::new(FakeHub::new());
    people(&hub);
    hub.script_call("deco", "clients", Ok(clients_reply()));
    let (_, body) = get(hub, "/ui/presence").await;
    assert!(!body.contains("<script>alert"));
    assert!(body.contains("&lt;script&gt;"));
}

#[tokio::test]
async fn a_failed_call_shows_a_notice_and_still_the_people() {
    let hub = Arc::new(FakeHub::new());
    people(&hub);
    hub.script_call(
        "deco",
        "clients",
        Err(HubError::NotFound("no such action: deco.clients".into())),
    );
    let (status, body) = get(hub, "/ui/presence").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("no such action: deco.clients"));
    assert!(body.contains(">Jim</a>") && body.contains(">Stacy</a>"));
    assert!(!body.contains("Devices on the network"));
}

#[tokio::test]
async fn with_no_trackers_the_page_says_how_to_add_people() {
    let (_, body) = get(Arc::new(FakeHub::new()), "/ui/presence").await;
    assert!(body.contains("No one is tracked yet. Add people to plugins/deco.yaml."));
}

#[tokio::test]
async fn the_home_page_lists_people_only_with_trackers() {
    let (_, bare) = get(Arc::new(FakeHub::new()), "/ui/").await;
    assert!(!bare.contains("/ui/presence"));

    let hub = Arc::new(FakeHub::new());
    people(&hub);
    let (_, body) = get(hub.clone(), "/ui/").await;
    assert!(body.contains(r#"<a href="/ui/presence">"#));
    assert!(
        body.contains(r#"<span class="name">Jim</span> <span class="ok">Home"#),
        "{body}"
    );

    hub.set_states(vec![state("device_tracker.jim", "not_home", json!({}))]);
    let (_, body) = get(hub.clone(), "/ui/").await;
    assert!(body.contains(">Away"), "{body}");

    hub.set_states(vec![state("device_tracker.jim", "unavailable", json!({}))]);
    let (_, body) = get(hub, "/ui/").await;
    assert!(
        body.contains(r#"<span class="bad">Unavailable</span>"#),
        "{body}"
    );
}
