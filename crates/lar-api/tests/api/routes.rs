//! Every API route through the real router, with `FakeHub` and a real `Auth`.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, PluginInfo, router};
use lar_core::MemoryKv;
use lar_plugin_api::{
    Attributes, AutomationInfo, EntityId, Health, RunOutcome, RunRecord, RunSummary, State,
};
use serde_json::{Value, json};
use tower::ServiceExt;

fn ts(s: &str) -> jiff::Timestamp {
    s.parse().unwrap()
}

fn state(id: &str, value: &str) -> Arc<State> {
    let t = ts("2026-01-02T03:04:05Z");
    let mut attributes = Attributes::new();
    attributes.insert("unit".into(), "C".into());
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes,
        last_changed: t,
        last_updated: t,
    })
}

fn record(automation: &str, outcome: RunOutcome) -> RunRecord {
    RunRecord {
        id: format!("{automation}@1"),
        automation: automation.into(),
        alias: Some("Alias".into()),
        trigger: "manual".into(),
        scheduled: None,
        started: ts("2026-01-02T03:04:05Z"),
        finished: ts("2026-01-02T03:04:06Z"),
        outcome,
        steps: Vec::new(),
    }
}

fn fake() -> Arc<FakeHub> {
    let hub = Arc::new(FakeHub::new());
    hub.set_state(state("sensor.a", "1"));
    hub.set_state(state("sensor.b", "2"));
    hub
}

fn app(hub: &Arc<FakeHub>) -> axum::Router {
    router(ApiState {
        hub: hub.clone(),
        auth: Auth::new(Arc::new(MemoryKv::default()), "test-token".into()),
    })
}

async fn send(
    hub: &Arc<FakeHub>,
    method: &str,
    path: &str,
    body: Option<&str>,
    authed: bool,
) -> (StatusCode, String) {
    let mut req = Request::builder().method(method).uri(path);
    if authed {
        req = req.header("authorization", "Bearer test-token");
    }
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let req = req
        .body(Body::from(body.unwrap_or("").to_string()))
        .unwrap();
    let resp = app(hub).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn get(path: &str) -> (StatusCode, String) {
    send(&fake(), "GET", path, None, true).await
}

async fn json_of(
    hub: &Arc<FakeHub>,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let (s, b) = send(hub, method, path, body, true).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::String(b)))
}

#[tokio::test]
async fn api_root() {
    // The only route that needs no auth.
    let (s, b) = send(&fake(), "GET", "/api/", None, false).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, r#"{"message":"API running."}"#);
}

#[tokio::test]
async fn one_state_exact_json() {
    let (s, b) = get("/api/states/sensor.a").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b,
        r#"{"entity_id":"sensor.a","state":"1","attributes":{"unit":"C"},"last_changed":"2026-01-02T03:04:05Z","last_updated":"2026-01-02T03:04:05Z"}"#
    );
}

#[tokio::test]
async fn all_states_in_order() {
    let (s, b) = get("/api/states").await;
    assert_eq!(s, StatusCode::OK);
    let v: Value = serde_json::from_str(&b).unwrap();
    let ids: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["entity_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["sensor.a", "sensor.b"]);
    for key in ["state", "attributes", "last_changed", "last_updated"] {
        assert!(v[0].get(key).is_some(), "missing {key}");
    }
}

#[tokio::test]
async fn missing_entity_is_404() {
    let (s, b) = get("/api/states/sensor.nope").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(b, r#"{"message":"Entity not found."}"#);
}

#[tokio::test]
async fn unknown_route_is_404() {
    for path in ["/api/nope", "/api/states/a/b"] {
        let (s, b) = get(path).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(b, r#"{"message":"Not found."}"#, "{path}");
    }
}

#[tokio::test]
async fn every_route_but_the_root_needs_auth() {
    let hub = fake();
    let routes = [
        ("GET", "/api/states"),
        ("GET", "/api/states/sensor.a"),
        ("POST", "/api/services/notify/pushover"),
        ("GET", "/api/lar/plugins"),
        ("GET", "/api/lar/automations"),
        ("GET", "/api/lar/automations/x/runs"),
        ("POST", "/api/lar/automations/x/run"),
    ];
    for (method, path) in routes {
        let (s, _) = send(&hub, method, path, Some("{}"), false).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method} {path}");
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", "Bearer wrong")
            .body(Body::empty())
            .unwrap();
        let resp = app(&hub).oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path} bad token"
        );
    }
    assert!(hub.calls().is_empty() && hub.run_requests().is_empty());
}

#[tokio::test]
async fn service_call_returns_empty_list_and_splits_entity_id() {
    let hub = fake();
    let (s, v) = json_of(
        &hub,
        "POST",
        "/api/services/switch/turn_on",
        Some(r#"{"entity_id":"switch.a","brightness":5}"#),
    )
    .await;
    assert_eq!((s, v), (StatusCode::OK, json!([])));
    let calls = hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("switch", "turn_on")
    );
    assert_eq!(calls[0].target, [EntityId::new("switch.a").unwrap()]);
    // `entity_id` is removed from the data; the other keys stay.
    assert_eq!(calls[0].data, json!({ "brightness": 5 }));
}

#[tokio::test]
async fn service_call_entity_id_list_and_none() {
    let hub = fake();
    json_of(
        &hub,
        "POST",
        "/api/services/switch/turn_off",
        Some(r#"{"entity_id":["switch.a","switch.b"]}"#),
    )
    .await;
    json_of(
        &hub,
        "POST",
        "/api/services/notify/pushover",
        Some(r#"{"message":"hi"}"#),
    )
    .await;
    // An empty body is an empty object, as in HA.
    json_of(&hub, "POST", "/api/services/home_connect/refresh", None).await;
    let calls = hub.calls();
    assert_eq!(
        calls[0].target,
        [
            EntityId::new("switch.a").unwrap(),
            EntityId::new("switch.b").unwrap()
        ]
    );
    assert_eq!(calls[0].data, json!({}));
    assert!(calls[1].target.is_empty());
    assert_eq!(calls[1].data, json!({ "message": "hi" }));
    assert_eq!(calls[2].data, json!({}));
}

#[tokio::test]
async fn service_call_bad_bodies_are_400() {
    let hub = fake();
    for body in [
        "not json",
        "[1]",
        r#"{"entity_id":5}"#,
        r#"{"entity_id":["a.b",3]}"#,
        r#"{"entity_id":"Not Valid"}"#,
    ] {
        let (s, v) = json_of(&hub, "POST", "/api/services/a/b", Some(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert!(v["message"].is_string(), "{body}");
    }
    assert!(hub.calls().is_empty());
}

#[tokio::test]
async fn return_response_wraps_the_value() {
    let hub = fake();
    hub.script_call("pushover", "login", Ok(json!({ "code": "ABCD" })));
    let (s, v) = json_of(
        &hub,
        "POST",
        "/api/services/pushover/login?return_response",
        Some("{}"),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({ "changed_states": [], "service_response": { "code": "ABCD" } })
    );
    // Without the flag the value is dropped.
    let (_, v) = json_of(&hub, "POST", "/api/services/pushover/login", Some("{}")).await;
    assert_eq!(v, json!([]));
}

#[tokio::test]
async fn hub_errors_map_to_statuses_with_message_bodies() {
    let hub = fake();
    let cases = [
        (HubError::NotFound("gone".into()), StatusCode::NOT_FOUND),
        (HubError::Conflict("busy".into()), StatusCode::CONFLICT),
        (
            HubError::BadRequest("unknown action x.y".into()),
            StatusCode::BAD_REQUEST,
        ),
        (
            HubError::Failed("boom".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    for (i, (err, want)) in cases.into_iter().enumerate() {
        let text = err.to_string();
        hub.script_call("x", "y", Err(err));
        hub.script_run_automation(
            "a",
            Err(match want {
                StatusCode::NOT_FOUND => HubError::NotFound(text.clone()),
                StatusCode::CONFLICT => HubError::Conflict(text.clone()),
                StatusCode::BAD_REQUEST => HubError::BadRequest(text.clone()),
                _ => HubError::Failed(text.clone()),
            }),
        );
        let (s, b) = send(&hub, "POST", "/api/services/x/y", Some("{}"), true).await;
        assert_eq!(s, want, "call {i}");
        assert_eq!(b, json!({ "message": text }).to_string());
        let (s, b) = send(&hub, "POST", "/api/lar/automations/a/run", None, true).await;
        assert_eq!(s, want, "run {i}");
        assert_eq!(b, json!({ "message": text }).to_string());
    }
}

#[tokio::test]
async fn plugins_json_shape() {
    let hub = fake();
    hub.set_plugins(vec![
        PluginInfo {
            domain: "pushover".into(),
            configured: true,
            health: Some(Health::Degraded("slow".into())),
            entities: vec!["sensor.pushover_last".into()],
            actions: vec!["notify.pushover".into()],
        },
        PluginInfo {
            domain: "lg".into(),
            configured: false,
            health: None,
            entities: vec![],
            actions: vec![],
        },
    ]);
    let (s, v) = json_of(&hub, "GET", "/api/lar/plugins", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!([
            {"domain": "pushover", "configured": true,
             "health": {"status": "degraded", "reason": "slow"},
             "entities": ["sensor.pushover_last"], "actions": ["notify.pushover"]},
            {"domain": "lg", "configured": false, "health": null, "entities": [], "actions": []},
        ])
    );
}

#[tokio::test]
async fn automations_json_shape() {
    let hub = fake();
    hub.set_automations(vec![AutomationInfo {
        id: "dishwasher".into(),
        alias: Some("Dishwasher".into()),
        mode: "single".into(),
        next_fire: Some(ts("2026-01-03T00:00:00Z")),
        running: 1,
        last_run: Some(RunSummary {
            started: ts("2026-01-02T00:00:00Z"),
            finished: ts("2026-01-02T00:00:01Z"),
            outcome: RunOutcome::Failed("nope".into()),
        }),
    }]);
    let (s, v) = json_of(&hub, "GET", "/api/lar/automations", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!([{
            "id": "dishwasher", "alias": "Dishwasher", "mode": "single",
            "next_fire": "2026-01-03T00:00:00Z", "running": 1,
            "last_run": {"started": "2026-01-02T00:00:00Z", "finished": "2026-01-02T00:00:01Z",
                         "outcome": {"kind": "failed", "reason": "nope"}},
        }])
    );
}

#[tokio::test]
async fn runs_are_listed_in_the_hubs_order() {
    let hub = fake();
    let newer = record("a", RunOutcome::Ok);
    let mut older = record("a", RunOutcome::ConditionsFalse);
    older.id = "a@0".into();
    hub.set_runs("a", vec![newer, older]);
    let (s, v) = json_of(&hub, "GET", "/api/lar/automations/a/runs", None).await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["a@1", "a@0"]);
    assert_eq!(v[0]["outcome"], json!({ "kind": "ok" }));
    // An automation with no runs gets an empty list.
    let (s, v) = json_of(&hub, "GET", "/api/lar/automations/none/runs", None).await;
    assert_eq!((s, v), (StatusCode::OK, json!([])));
}

#[tokio::test]
async fn run_returns_the_finished_record() {
    let hub = fake();
    hub.script_run_automation("a", Ok(record("a", RunOutcome::Stopped("done".into()))));
    let (s, v) = json_of(&hub, "POST", "/api/lar/automations/a/run", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["id"], "a@1");
    assert_eq!(v["trigger"], "manual");
    assert_eq!(v["outcome"], json!({ "kind": "stopped", "reason": "done" }));
    assert_eq!(hub.run_requests(), ["a"]);
    // Unscripted ids are unknown.
    let (s, v) = json_of(&hub, "POST", "/api/lar/automations/zzz/run", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(v["message"].is_string());
}

#[tokio::test]
async fn fake_hub_records_saves_and_answers_scripts() {
    use lar_api::{Hub, SaveOutcome};
    let hub = FakeHub::new();
    let mut values = serde_json::Map::new();
    values.insert("k".into(), json!(1));
    assert_eq!(
        hub.save_plugin_form("p", values.clone()).await,
        Ok(SaveOutcome::Applied)
    );
    hub.script_save_plugin_text("p", Err(vec!["bad".into()]));
    assert_eq!(
        hub.save_plugin_text("p", "text").await,
        Err(vec!["bad".to_string()])
    );
    assert_eq!(hub.form_saves(), [("p".to_string(), values)]);
    assert_eq!(hub.text_saves(), [("p".to_string(), "text".to_string())]);
    assert!(hub.plugin_form("p").is_none());
}
