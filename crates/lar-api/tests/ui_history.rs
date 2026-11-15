//! Card UI: the History section of the entity page and of the status page, through the real
//! router with `FakeHub` + `FakeHistory`.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use jiff::{SignedDuration, Timestamp};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router};
use lar_core::MemoryKv;
use lar_history::testing::{FakeHistory, FakeQuery};
use lar_history::{
    Chart, ChartData, HistoryError, HistoryStatus, ReadingRow, ReadingsPage, Recorded, Segment,
    SeriesInfo, SeriesKey, SeriesKind,
};
use lar_plugin_api::{EntityId, State};
use serde_json::json;
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";
const ENTITY: &str = "/ui/entities/sensor.temp";

struct Resp {
    status: StatusCode,
    body: String,
}

struct App {
    router: Router,
    cookie: String,
    history: Arc<FakeHistory>,
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

async fn send(router: &Router, mut req: Request<Body>) -> axum::response::Response {
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    router.clone().oneshot(req).await.unwrap()
}

async fn app(with_history: bool) -> App {
    let hub = Arc::new(FakeHub::new());
    let t = ts("2026-11-08T08:00:00Z");
    hub.set_state(Arc::new(State {
        entity_id: EntityId::new("sensor.temp").unwrap(),
        state: "21".into(),
        attributes: serde_json::Map::new(),
        last_changed: t,
        last_updated: t,
    }));
    let history = Arc::new(FakeHistory::new());
    if with_history {
        hub.set_history(history.clone());
    }
    let router = router(ApiState {
        hub,
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let req = Request::builder()
        .method("POST")
        .uri("/api/lar/password")
        .header("host", "lar.local:8123")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(json!({ "password": PASSWORD }).to_string()))
        .unwrap();
    assert_eq!(send(&router, req).await.status(), StatusCode::NO_CONTENT);
    let req = Request::builder()
        .method("POST")
        .uri("/login")
        .header("host", "lar.local:8123")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("password={PASSWORD}&next=%2Fui%2F")))
        .unwrap();
    let resp = send(&router, req).await;
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    App {
        router,
        cookie,
        history,
    }
}

impl App {
    async fn get(&self, path: &str) -> Resp {
        let req = Request::builder()
            .uri(path)
            .header("host", "lar.local:8123")
            .header("cookie", &self.cookie)
            .body(Body::empty())
            .unwrap();
        let resp = send(&self.router, req).await;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1 << 22).await.unwrap();
        Resp {
            status,
            body: String::from_utf8_lossy(&bytes)
                .replace("&#x2f;", "/")
                .replace("&amp;", "&"),
        }
    }
}

fn chart_query(app: &App) -> lar_history::ChartQuery {
    app.history
        .queries()
        .into_iter()
        .find_map(|q| match q {
            FakeQuery::Chart(c) => Some(c),
            _ => None,
        })
        .expect("a chart query")
}

fn readings_query(app: &App) -> lar_history::ReadingsQuery {
    app.history
        .queries()
        .into_iter()
        .find_map(|q| match q {
            FakeQuery::Readings(c) => Some(c),
            _ => None,
        })
        .expect("a readings query")
}

#[tokio::test]
async fn without_history_the_pages_have_no_history_section() {
    let app = app(false).await;
    for path in [ENTITY, "/ui/"] {
        let r = app.get(path).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!r.body.contains("History"), "{path}");
        assert!(!r.body.contains("<svg"), "{path}");
    }
}

#[tokio::test]
async fn the_default_request_asks_for_24_hours_ending_now() {
    let app = app(true).await;
    let before = Timestamp::now();
    let r = app.get(ENTITY).await;
    let after = Timestamp::now();
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("<h2>History</h2>"));
    assert!(r.body.contains("<svg"));
    assert!(
        r.body.contains(
            r#"<a href="/ui/entities/sensor.temp?range=24h" aria-current="page">24h</a>"#
        ),
        "{}",
        r.body
    );
    assert!(r.body.contains(">1h</a>") && r.body.contains(">all</a>"));
    let c = chart_query(&app);
    assert_eq!(c.width, 800);
    assert_eq!(c.start + SignedDuration::from_hours(24), c.end);
    assert!(c.end >= before - SignedDuration::from_secs(1) && c.end <= after);
    assert_eq!(c.now, c.end);
    let rq = readings_query(&app);
    assert_eq!((rq.start, rq.end, rq.limit), (c.start, c.end, 100));
    assert!(r.body.contains(">Earlier<"));
    assert!(!r.body.contains(">Later<"));
}

#[tokio::test]
async fn an_explicit_window_is_used_exactly() {
    let app = app(true).await;
    // Far enough in the past that "Later" exists whatever today is.
    let end = Timestamp::now() - SignedDuration::from_hours(24 * 30);
    let end = Timestamp::from_second(end.as_second() - end.as_second() % 3600).unwrap();
    let r = app.get(&format!("{ENTITY}?range=7d&end={end}")).await;
    assert_eq!(r.status, StatusCode::OK);
    let week = SignedDuration::from_hours(7 * 24);
    let c = chart_query(&app);
    assert_eq!((c.start, c.end), (end - week, end));
    let rq = readings_query(&app);
    assert_eq!((rq.start, rq.end), (end - week, end));
    assert!(
        r.body.contains(&format!("range=7d&end={}\"", end - week)),
        "{}",
        r.body
    );
    assert!(
        r.body.contains(&format!("range=7d&end={}\"", end + week)),
        "{}",
        r.body
    );
}

#[tokio::test]
async fn later_is_absent_when_it_would_pass_now() {
    let app = app(true).await;
    let end = Timestamp::now() - SignedDuration::from_hours(24);
    let r = app.get(&format!("{ENTITY}?range=7d&end={end}")).await;
    assert!(r.body.contains(">Earlier<"));
    assert!(!r.body.contains(">Later<"), "{}", r.body);
}

#[tokio::test]
async fn bad_range_falls_back_and_bad_times_are_400() {
    let app = app(true).await;
    let r = app.get(&format!("{ENTITY}?range=bogus")).await;
    assert_eq!(r.status, StatusCode::OK);
    let c = chart_query(&app);
    assert_eq!(c.start + SignedDuration::from_hours(24), c.end);
    for q in ["end=yesterday", "before=x", "after=x"] {
        let r = app.get(&format!("{ENTITY}?{q}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
}

#[tokio::test]
async fn all_starts_at_the_earliest_series_and_has_no_paging() {
    let app = app(true).await;
    let info = |unit: &str, first: &str| SeriesInfo {
        key: SeriesKey {
            entity_id: "sensor.temp".into(),
            kind: SeriesKind::Numeric,
            unit: unit.into(),
        },
        first: Some(ts(first)),
        last: None,
        raw_since: None,
        has_stats: true,
    };
    app.history.set_series(vec![
        info("°C", "2026-03-01T00:00:00Z"),
        info("°F", "2026-06-01T00:00:00Z"),
    ]);
    let r = app.get(&format!("{ENTITY}?range=all")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(chart_query(&app).start, ts("2026-03-01T00:00:00Z"));
    assert!(!r.body.contains(">Earlier<") && !r.body.contains(">Later<"));
    assert!(r.body.contains(r#"aria-current="page">all</a>"#));
}

fn row(at: &str, value: Recorded, until: Option<&str>) -> ReadingRow {
    ReadingRow {
        at: ts(at),
        value,
        unit: "°F".into(),
        until: until.map(ts),
        hourly: None,
    }
}

#[tokio::test]
async fn the_readings_table_shows_values_text_and_hourly_rows() {
    let app = app(true).await;
    let mut hourly = row("2026-11-08T05:00:00Z", Recorded::Num(67.8), None);
    hourly.hourly = Some(lar_history::Stat {
        start: ts("2026-11-08T05:00:00Z"),
        mean: 67.8,
        min: 67.5,
        max: 68.1,
        secs: 3600.0,
    });
    app.history.set_readings(ReadingsPage {
        rows: vec![
            row("2026-11-08T09:00:00Z", Recorded::Num(70.5), None),
            row(
                "2026-11-08T07:00:00Z",
                Recorded::Text("heat".into()),
                Some("2026-11-08T09:03:00Z"),
            ),
            row("2026-11-08T06:00:00Z", Recorded::Text("off".into()), None),
            hourly,
        ],
        earlier: true,
        later: true,
    });
    let r = app
        .get(&format!("{ENTITY}?range=7d&end=2026-11-08T10:00:00Z"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("70.5 °F"), "{}", r.body);
    assert!(r.body.contains("Lasted 2h 3m"));
    assert!(r.body.contains(">still<"));
    assert!(r.body.contains("hourly mean, min 67.5 °F, max 68.1 °F"));
    assert!(r.body.contains(
        "href=\"/ui/entities/sensor.temp?range=7d&end=2026-11-08T10:00:00Z&before=2026-11-08T05:00:00Z\">Older"
    ));
    assert!(r.body.contains(
        "href=\"/ui/entities/sensor.temp?range=7d&end=2026-11-08T10:00:00Z&after=2026-11-08T09:00:00Z\">Newer"
    ));
}

#[tokio::test]
async fn a_closed_history_shows_a_message_and_keeps_the_page() {
    let app = app(true).await;
    app.history.set_error(Some(HistoryError::Closed));
    let r = app.get(ENTITY).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("History unavailable: history is closed"));
    assert!(r.body.contains("<h2>Controls</h2>"));
    assert!(r.body.contains(">24h</a>"));
}

#[tokio::test]
async fn state_text_in_a_timeline_is_escaped() {
    let app = app(true).await;
    app.history.set_chart(Chart {
        data: ChartData::Timeline {
            segments: vec![Segment {
                start: ts("2026-11-08T00:00:00Z"),
                end: ts("2026-11-08T06:00:00Z"),
                state: "<script>alert(1)</script>".into(),
            }],
        },
        note: Some("<b>n</b>".into()),
    });
    app.history.set_readings(ReadingsPage {
        rows: vec![row(
            "2026-11-08T00:00:00Z",
            Recorded::Text("<script>alert(1)</script>".into()),
            None,
        )],
        earlier: false,
        later: false,
    });
    let r = app.get(ENTITY).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<svg"));
    assert!(!r.body.contains("<script>"), "{}", r.body);
    assert!(!r.body.contains("<b>n</b>"));
    assert!(r.body.contains("&lt;script&gt;"));
}

#[tokio::test]
async fn the_system_page_shows_the_history_table() {
    let app = app(true).await;
    app.history.set_status(HistoryStatus {
        path: "/var/lib/lar/history.db".into(),
        bytes: 12_000_000,
        wal_bytes: 300_000,
        series: 42,
        growth_per_day: None,
        gaps: vec![(ts("2026-11-07T10:00:00Z"), ts("2026-11-07T10:05:00Z"))],
        write_errors: 0,
        last_write: None,
    });
    let r = app.get("/ui/system").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<h2>History</h2>"));
    assert!(r.body.contains("/var/lib/lar/history.db"));
    assert!(r.body.contains("12.3 MB"), "{}", r.body);
    assert!(r.body.contains("not known yet"));
    assert!(r.body.contains("<td>0</td>"));
    assert!(!r.body.contains("<td class=\"bad\">"));
    assert!(r.body.contains("2026-11-07"));

    app.history.set_status(HistoryStatus {
        path: "/x".into(),
        bytes: 1,
        wal_bytes: 0,
        series: 1,
        growth_per_day: Some(2_000_000),
        gaps: vec![],
        write_errors: 3,
        last_write: None,
    });
    let r = app.get("/ui/system").await;
    assert!(r.body.contains("<td class=\"bad\">3</td>"), "{}", r.body);
    assert!(r.body.contains("+2.0 MB/day"));
}
