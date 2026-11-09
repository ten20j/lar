//! Card AP: the history routes through the real router, with `FakeHub` and `FakeHistory`.
#![cfg(feature = "testing")]

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use jiff::Timestamp;
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router};
use lar_core::MemoryKv;
use lar_history::testing::{FakeHistory, FakeQuery};
use lar_history::{
    HistoryError, HistoryStatus, Period, PeriodQuery, PeriodState, Stat, StatsQuery,
};
use serde_json::{Value, json};
use tower::ServiceExt;

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn setup() -> (Arc<FakeHub>, Arc<FakeHistory>) {
    let hub = Arc::new(FakeHub::new());
    let history = Arc::new(FakeHistory::new());
    hub.set_history(history.clone());
    (hub, history)
}

async fn send(hub: &Arc<FakeHub>, path: &str, authed: bool) -> (StatusCode, Value) {
    let app = router(ApiState {
        hub: hub.clone(),
        auth: Auth::new(Arc::new(MemoryKv::default()), "test-token".into()),
    });
    let mut req = Request::builder().method("GET").uri(path);
    if authed {
        req = req.header("authorization", "Bearer test-token");
    }
    let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

fn period_state(id: &str, state: &str, at: &str, unit: Option<&str>) -> PeriodState {
    let mut attributes = serde_json::Map::new();
    if let Some(u) = unit {
        attributes.insert("unit_of_measurement".into(), u.into());
    }
    PeriodState {
        entity_id: id.into(),
        state: state.into(),
        attributes,
        last_changed: ts(at),
    }
}

fn scripted_period(history: &FakeHistory) {
    history.set_period(vec![
        vec![
            period_state("sensor.a", "67.7", "2026-11-08T00:00:00Z", Some("°F")),
            period_state("sensor.a", "68", "2026-11-08T01:00:00Z", Some("°F")),
            period_state(
                "sensor.a",
                "unavailable",
                "2026-11-08T02:00:00Z",
                Some("°F"),
            ),
        ],
        vec![period_state("switch.b", "on", "2026-11-08T00:00:00Z", None)],
    ]);
}

const PERIOD: &str = "/api/history/period/2026-11-08T00:00:00Z?filter_entity_id=sensor.a,switch.b&end_time=2026-11-08T12:00:00Z";

#[tokio::test]
async fn all_routes_404_without_history() {
    let hub = Arc::new(FakeHub::new());
    for path in [
        PERIOD,
        "/api/history/period?filter_entity_id=sensor.a",
        "/api/lar/statistics?statistic_id=sensor.a",
        "/api/lar/history/status",
    ] {
        let (s, v) = send(&hub, path, true).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(v, json!({"message": "History is turned off."}));
    }
}

#[tokio::test]
async fn period_full_objects_and_query() {
    let (hub, history) = setup();
    scripted_period(&history);
    let (s, v) = send(&hub, PERIOD, true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        history.queries(),
        vec![FakeQuery::Period(PeriodQuery {
            entity_ids: vec!["sensor.a".into(), "switch.b".into()],
            start: ts("2026-11-08T00:00:00Z"),
            end: ts("2026-11-08T12:00:00Z"),
        })]
    );
    let lists = v.as_array().unwrap();
    assert_eq!(lists.len(), 2);
    assert_eq!(lists[0].as_array().unwrap().len(), 3);
    assert_eq!(
        lists[0][0],
        json!({
            "entity_id": "sensor.a",
            "state": "67.7",
            "attributes": {"unit_of_measurement": "°F"},
            "last_changed": "2026-11-08T00:00:00Z",
            "last_updated": "2026-11-08T00:00:00Z",
        })
    );
    assert_eq!(lists[1][0]["entity_id"], "switch.b");
    assert_eq!(lists[1][0]["attributes"], json!({}));
}

#[tokio::test]
async fn minimal_response_trims_later_items() {
    let (hub, history) = setup();
    scripted_period(&history);
    let (_, v) = send(&hub, &format!("{PERIOD}&minimal_response"), true).await;
    let first = v[0][0].as_object().unwrap();
    assert_eq!(first.len(), 5);
    assert_eq!(
        v[0][1],
        json!({"state": "68", "last_changed": "2026-11-08T01:00:00Z"})
    );
    assert_eq!(
        v[0][2],
        json!({"state": "unavailable", "last_changed": "2026-11-08T02:00:00Z"})
    );
    // The first item of the second list is complete too.
    assert!(v[1][0].get("entity_id").is_some());
}

#[tokio::test]
async fn no_attributes_empties_attributes() {
    let (hub, history) = setup();
    scripted_period(&history);
    let (_, v) = send(&hub, &format!("{PERIOD}&no_attributes"), true).await;
    assert_eq!(v[0][0]["attributes"], json!({}));
    assert_eq!(v[0][1]["attributes"], json!({}));
    assert_eq!(v[0][1]["entity_id"], "sensor.a");
}

#[tokio::test]
async fn period_defaults_and_required_filter() {
    let (hub, history) = setup();
    let before = Timestamp::now();
    let (s, _) = send(&hub, "/api/history/period?filter_entity_id=sensor.a", true).await;
    assert_eq!(s, StatusCode::OK);
    let after = Timestamp::now();
    let FakeQuery::Period(q) = history.queries().remove(0) else {
        panic!("not a period query");
    };
    let day = jiff::SignedDuration::from_hours(24);
    assert!(q.start >= before.checked_sub(day).unwrap());
    assert!(q.start <= after.checked_sub(day).unwrap());
    assert_eq!(q.end, q.start.checked_add(day).unwrap());

    let (s, v) = send(&hub, "/api/history/period", true).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("filter_entity_id"));
}

#[tokio::test]
async fn time_parsing() {
    let (hub, history) = setup();
    let (s, _) = send(
        &hub,
        "/api/history/period/2026-11-08T00:00:00%2B00:00?filter_entity_id=sensor.a",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let FakeQuery::Period(q) = history.queries().remove(0) else {
        panic!("not a period query");
    };
    assert_eq!(q.start, ts("2026-11-08T00:00:00Z"));

    let (s, v) = send(
        &hub,
        "/api/history/period/2026-11-08T00:00:00?filter_entity_id=sensor.a",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        v,
        json!({"message": "use an RFC 3339 time such as 2026-11-08T00:00:00Z"})
    );

    let (s, _) = send(
        &hub,
        "/api/history/period/2026-11-08T00:00:00Z?filter_entity_id=sensor.a&end_time=2026-11-07T00:00:00Z",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        history.queries().len(),
        1,
        "bad requests never reach the store"
    );
}

#[tokio::test]
async fn statistics_hour_and_shape() {
    let (hub, history) = setup();
    history.set_statistics(vec![(
        "sensor.a".into(),
        vec![Stat {
            start: ts("2026-11-08T00:00:00Z"),
            mean: 67.5,
            min: 66.0,
            max: 69.0,
            secs: 3600.0,
        }],
    )]);
    let (s, v) = send(
        &hub,
        "/api/lar/statistics?statistic_id=sensor.a&period=hour&start_time=2026-11-08T00:00:00Z&end_time=2026-11-09T00:00:00Z",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        history.queries(),
        vec![FakeQuery::Statistics(StatsQuery {
            entity_ids: vec!["sensor.a".into()],
            period: Period::Hour,
            start: ts("2026-11-08T00:00:00Z"),
            end: ts("2026-11-09T00:00:00Z"),
        })]
    );
    let row = &v["sensor.a"][0];
    assert_eq!(row["start"], 1794096000000_i64);
    assert!(row["start"].is_i64());
    assert_eq!(row["end"], 1794099600000_i64);
    assert_eq!(row["mean"], 67.5);
    assert_eq!(row["min"], 66.0);
    assert_eq!(row["max"], 69.0);
}

#[tokio::test]
async fn statistics_five_minutes_and_defaults() {
    let (hub, history) = setup();
    history.set_statistics(vec![(
        "sensor.a".into(),
        vec![Stat {
            start: ts("2026-11-08T00:00:00Z"),
            mean: 1.0,
            min: 1.0,
            max: 1.0,
            secs: 300.0,
        }],
    )]);
    let (s, v) = send(
        &hub,
        "/api/lar/statistics?statistic_id=sensor.a&period=5minute",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["sensor.a"][0]["end"], 1794096300000_i64);
    let FakeQuery::Statistics(q) = history.queries().remove(0) else {
        panic!("not a statistics query");
    };
    assert_eq!(q.period, Period::FiveMinutes);
    assert_eq!(
        q.end.duration_since(q.start),
        jiff::SignedDuration::from_hours(24)
    );
}

#[tokio::test]
async fn statistics_bad_requests() {
    let (hub, history) = setup();
    let (s, v) = send(
        &hub,
        "/api/lar/statistics?statistic_id=sensor.a&period=day",
        true,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        v,
        json!({"message": "Lar keeps 5minute and hour statistics"})
    );
    let (s, _) = send(&hub, "/api/lar/statistics", true).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(history.queries().is_empty());
}

#[tokio::test]
async fn status_fields() {
    let (hub, history) = setup();
    history.set_status(HistoryStatus {
        path: PathBuf::from("/var/lar/history.db"),
        bytes: 1000,
        wal_bytes: 20,
        series: 7,
        growth_per_day: None,
        gaps: vec![(ts("2026-11-07T01:00:00Z"), ts("2026-11-07T01:05:00Z"))],
        write_errors: 2,
        last_write: Some(ts("2026-11-08T00:00:00Z")),
    });
    let (s, v) = send(&hub, "/api/lar/history/status", true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({
            "path": "/var/lar/history.db",
            "bytes": 1000,
            "wal_bytes": 20,
            "series": 7,
            "growth_per_day": null,
            "write_errors": 2,
            "last_write": "2026-11-08T00:00:00Z",
            "gaps": [{"from": "2026-11-07T01:00:00Z", "to": "2026-11-07T01:05:00Z"}],
        })
    );
}

#[tokio::test]
async fn error_mapping() {
    let (hub, history) = setup();
    let cases = [
        (
            HistoryError::TooLarge("more than 50000 rows; ask for a shorter range".into()),
            StatusCode::BAD_REQUEST,
            "more than 50000 rows; ask for a shorter range",
        ),
        (
            HistoryError::BadQuery("nope".into()),
            StatusCode::BAD_REQUEST,
            "nope",
        ),
        (
            HistoryError::NotFound("gone".into()),
            StatusCode::NOT_FOUND,
            "gone",
        ),
        (
            HistoryError::Closed,
            StatusCode::SERVICE_UNAVAILABLE,
            "history is closed",
        ),
        (
            HistoryError::Corrupt("page 3".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "history store is corrupt: page 3",
        ),
        (
            HistoryError::Backend("disk".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "history store error: disk",
        ),
    ];
    for (err, status, text) in cases {
        history.set_error(Some(err));
        for path in [
            PERIOD,
            "/api/lar/statistics?statistic_id=sensor.a",
            "/api/lar/history/status",
        ] {
            let (s, v) = send(&hub, path, true).await;
            assert_eq!(s, status, "{path}");
            assert_eq!(v, json!({"message": text}));
        }
    }
}

#[tokio::test]
async fn unauthenticated_is_401() {
    let (hub, history) = setup();
    for path in [
        PERIOD,
        "/api/history/period?filter_entity_id=sensor.a",
        "/api/lar/statistics?statistic_id=sensor.a",
        "/api/lar/history/status",
    ] {
        let (s, _) = send(&hub, path, false).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{path}");
    }
    assert!(history.queries().is_empty());
}
