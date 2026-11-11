//! SR: the SQLite reads, on data inserted with plain SQL and `codec::encode`.
#![cfg(feature = "sqlite")]

use jiff::Timestamp;
use lar_history::codec::{self, Sample};
use lar_history::sqlite::SqliteHistory;
use lar_history::{
    ChartData, ChartQuery, HistoryError, HistoryStore, MAX_PERIOD_ROWS, Page, Period, PeriodQuery,
    ReadingsQuery, Recorded, SeriesKind, StatsQuery,
};
use rusqlite::{Connection, params};
use tempfile::TempDir;

const H: i64 = 3_600_000;

struct Db {
    _dir: TempDir,
    path: std::path::PathBuf,
    store: SqliteHistory,
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let store = SqliteHistory::open(&path).unwrap();
        Db {
            _dir: dir,
            path,
            store,
        }
    }

    /// A second connection for inserting test rows.
    fn sql(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    fn series(
        &self,
        entity: &str,
        kind: i64,
        unit: &str,
        first: Option<i64>,
        last: Option<i64>,
    ) -> i64 {
        let c = self.sql();
        c.execute(
            "INSERT INTO series (entity_id, kind, unit, first_ms, last_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![entity, kind, unit, first, last],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn block(&self, id: i64, hour: i64, pts: &[(i64, &str)]) {
        let points: Vec<(i64, Sample)> = pts.iter().map(|(t, s)| (*t, Sample::parse(s))).collect();
        let data = codec::encode(hour, &points).unwrap();
        self.sql()
            .execute(
                "INSERT INTO num_blocks (series_id, hour, count, data) VALUES (?1, ?2, ?3, ?4)",
                params![id, hour, points.len() as i64, data],
            )
            .unwrap();
    }

    fn stage(&self, id: i64, at: i64, raw: Option<&str>) {
        self.sql()
            .execute(
                "INSERT INTO staging (series_id, at_ms, raw) VALUES (?1, ?2, ?3)",
                params![id, at, raw],
            )
            .unwrap();
    }

    fn text(&self, id: i64, at: i64, state: &str, attrs_id: i64) {
        self.sql()
            .execute(
                "INSERT INTO text_states (series_id, at_ms, state, attrs_id) VALUES (?1, ?2, ?3, ?4)",
                params![id, at, state, attrs_id],
            )
            .unwrap();
    }

    fn hour_stat(&self, id: i64, start_s: i64, mean: f64) {
        self.sql()
            .execute(
                "INSERT INTO stats_hour (series_id, start_s, mean, min, max, secs) VALUES (?1, ?2, ?3, ?4, ?5, 3600)",
                params![id, start_s, mean, mean - 1.0, mean + 1.0],
            )
            .unwrap();
    }
}

fn t(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap()
}

fn rq(entity: &str, start: i64, end: i64, page: Page, limit: usize) -> ReadingsQuery {
    ReadingsQuery {
        entity_id: entity.into(),
        start: t(start),
        end: t(end),
        page,
        limit,
    }
}

fn val(r: &lar_history::ReadingRow) -> f64 {
    match r.value {
        Recorded::Num(v) => v,
        _ => panic!("not a number"),
    }
}

#[test]
fn series_reports_first_raw_since_and_stats() {
    let mut db = Db::new();
    let id = db.series("sensor.a", 0, "°C", Some(10 * H), Some(11 * H + 5000));
    db.block(id, 10, &[(10 * H + 1000, "1")]);
    db.stage(id, 11 * H + 5000, Some("2"));
    db.hour_stat(id, 5 * 3600, 3.0); // imported, older than any raw reading
    let other = db.series("sensor.a", 0, "°F", Some(20 * H), Some(20 * H));
    db.stage(other, 20 * H, Some("1"));
    let none = db.series("sensor.b", 0, "", None, None);
    let _ = none;

    let s = db.store.series("sensor.a").unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].key.unit, "°C");
    assert_eq!(s[0].first, Some(t(5 * H)));
    assert_eq!(s[0].raw_since, Some(t(10 * H + 1000)));
    assert_eq!(s[0].last, Some(t(11 * H + 5000)));
    assert!(s[0].has_stats);
    assert!(!s[1].has_stats);
    assert_eq!(s[1].raw_since, Some(t(20 * H)));
    assert!(db.store.series("sensor.none").unwrap().is_empty());
}

#[test]
fn readings_page_through_blocks_and_staging() {
    let mut db = Db::new();
    let id = db.series("sensor.a", 0, "°C", Some(0), Some(0));
    // 250 readings, one per minute: 60 per hour in blocks for hours 0..3, the rest staged.
    for h in 0..3 {
        let pts: Vec<(i64, String)> = (0..60)
            .map(|m| (h * H + m * 60_000, (h * 60 + m).to_string()))
            .collect();
        let pts: Vec<(i64, &str)> = pts.iter().map(|(a, b)| (*a, b.as_str())).collect();
        db.block(id, h, &pts);
    }
    for n in 180..250 {
        db.stage(id, n * 60_000, Some(&n.to_string()));
    }
    // A restart re-offered one packed reading: dropped.
    db.stage(id, 5 * 60_000, Some("5"));

    let end = 10 * H;
    let p1 = db
        .store
        .readings(&rq("sensor.a", 0, end, Page::Newest, 100))
        .unwrap();
    assert_eq!(p1.rows.len(), 100);
    assert!(p1.earlier && !p1.later);
    assert_eq!(val(&p1.rows[0]), 249.0);
    assert_eq!(val(&p1.rows[99]), 150.0);
    let p2 = db
        .store
        .readings(&rq("sensor.a", 0, end, Page::Before(p1.rows[99].at), 100))
        .unwrap();
    assert_eq!(p2.rows.len(), 100);
    assert!(p2.earlier && p2.later);
    assert_eq!(val(&p2.rows[0]), 149.0);
    let p3 = db
        .store
        .readings(&rq("sensor.a", 0, end, Page::Before(p2.rows[99].at), 100))
        .unwrap();
    assert_eq!(p3.rows.len(), 50);
    assert!(!p3.earlier && p3.later);
    assert_eq!(val(&p3.rows[49]), 0.0);

    let after = db
        .store
        .readings(&rq("sensor.a", 0, end, Page::After(p3.rows[49].at), 100))
        .unwrap();
    assert_eq!(after.rows.len(), 100);
    assert_eq!(val(&after.rows[0]), 100.0);
    assert_eq!(val(&after.rows[99]), 1.0);
    assert!(after.earlier && after.later);
}

#[test]
fn readings_text_until_hourly_and_older_series() {
    let mut db = Db::new();
    let tx = db.series("light.x", 1, "", Some(0), Some(0));
    for (i, s) in ["on", "off", "on"].iter().enumerate() {
        db.text(tx, i as i64 * 1000, s, 0);
    }
    let p = db
        .store
        .readings(&rq("light.x", 0, H, Page::Newest, 2))
        .unwrap();
    assert_eq!(p.rows.len(), 2);
    assert_eq!(p.rows[0].until, None);
    assert_eq!(p.rows[1].until, Some(t(2000)));
    let p = db
        .store
        .readings(&rq("light.x", 0, H, Page::Before(t(2000)), 1))
        .unwrap();
    assert_eq!(p.rows[0].at, t(1000));
    assert_eq!(p.rows[0].until, Some(t(2000)));
    assert!(p.earlier && p.later);

    let f = db.series("sensor.a", 0, "°F", Some(10 * H), Some(10 * H));
    db.block(f, 10, &[(10 * H, "70")]);
    db.hour_stat(f, 8 * 3600, 60.0);
    db.hour_stat(f, 10 * 3600, 99.0); // raw still exists for this hour: not listed
    let c = db.series("sensor.a", 0, "°C", Some(5 * H), Some(6 * H));
    db.block(c, 6, &[(6 * H, "20")]);
    let p = db
        .store
        .readings(&rq("sensor.a", 0, 20 * H, Page::Newest, 10))
        .unwrap();
    let got: Vec<(&str, f64, bool)> = p
        .rows
        .iter()
        .map(|r| (r.unit.as_str(), val(r), r.hourly.is_some()))
        .collect();
    assert_eq!(
        got,
        vec![("°F", 70.0, false), ("°F", 60.0, true), ("°C", 20.0, false)]
    );
    assert_eq!(p.rows[1].hourly.as_ref().unwrap().mean, 60.0);
}

#[test]
fn chart_points_hourly_timeline_note_and_empty() {
    let mut db = Db::new();
    let now = 100 * H;
    let id = db.series("sensor.a", 0, "°C", Some(0), Some(now - 1000));
    // Hours 90..100 with 30-second readings; a value in effect before the range.
    for h in 90..100 {
        let pts: Vec<(i64, String)> = (0..120)
            .map(|i| (h * H + i * 30_000, format!("{}", 20 + i % 5)))
            .collect();
        let pts: Vec<(i64, &str)> = pts.iter().map(|(a, b)| (*a, b.as_str())).collect();
        db.block(id, h, &pts);
    }
    db.hour_stat(id, 91 * 3600, 21.0);
    let q = |start: i64, end: i64, width: u32| ChartQuery {
        entity_id: "sensor.a".into(),
        start: t(start),
        end: t(end),
        now: t(now),
        width,
    };
    // 1 hour = 120 readings: points, starting with the value in effect at the start.
    let c = db
        .store
        .chart(&q(95 * H + 15_000, 96 * H + 15_000, 800))
        .unwrap();
    match c.data {
        ChartData::Points { unit, points } => {
            assert_eq!(unit, "°C");
            assert_eq!(points[0].0, t(95 * H + 15_000));
            assert_eq!(points[0].1, Some(20.0));
            assert_eq!(points.len(), 121); // 120 readings plus the carried-in one
        }
        other => panic!("{other:?}"),
    }
    // More readings than the width: buckets.
    let c = db.store.chart(&q(90 * H, 100 * H, 800)).unwrap();
    assert!(matches!(c.data, ChartData::Buckets { ref buckets, .. } if buckets.len() <= 800));
    // Longer than 7 days with statistics: hourly.
    let c = db.store.chart(&q(0, now, 800)).unwrap();
    assert!(matches!(c.data, ChartData::Hourly { ref hours, .. } if hours.len() == 1));
    assert_eq!(c.note, None);
    // Nothing in range.
    let c = db.store.chart(&q(10 * H, 11 * H, 800)).unwrap();
    assert_eq!(c.data, ChartData::Empty);

    // An older series in another unit: the note names it.
    let old = db.series("sensor.b", 0, "°F", Some(0), Some(50 * H));
    db.block(old, 50, &[(50 * H, "70")]);
    let new = db.series("sensor.b", 0, "°C", Some(80 * H), Some(95 * H));
    db.block(new, 95, &[(95 * H, "21")]);
    let mut bq = q(94 * H, 96 * H, 800);
    bq.entity_id = "sensor.b".into();
    let c = db.store.chart(&bq).unwrap();
    assert!(c.note.as_deref().unwrap().contains("°F"));
    assert!(matches!(c.data, ChartData::Points { ref unit, .. } if unit == "°C"));

    // Text: a timeline.
    let tx = db.series("light.x", 1, "", Some(0), Some(97 * H));
    db.text(tx, 90 * H, "on", 0);
    db.text(tx, 95 * H, "off", 0);
    db.text(tx, 97 * H, "unavailable", 0);
    let mut tq = q(94 * H, 99 * H, 800);
    tq.entity_id = "light.x".into();
    match db.store.chart(&tq).unwrap().data {
        ChartData::Timeline { segments } => {
            assert_eq!(segments.len(), 2);
            assert_eq!(segments[0].state, "on");
            assert_eq!(segments[0].start, t(94 * H));
            assert_eq!(segments[1].state, "off");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        db.store
            .chart(&ChartQuery {
                entity_id: "x.y".into(),
                ..q(0, H, 10)
            })
            .unwrap()
            .data,
        ChartData::Empty
    );
}

#[test]
fn period_formats_orders_and_caps() {
    let mut db = Db::new();
    let id = db.series("sensor.a", 0, "°F", Some(0), Some(0));
    db.block(
        id,
        0,
        &[(1000, "20.0"), (2000, "67.7"), (3000, "unavailable")],
    );
    db.stage(id, H + 5, Some("21"));
    let tx = db.series("light.x", 1, "", Some(0), Some(0));
    db.sql()
        .execute(
            "INSERT INTO attributes (id, hash, json) VALUES (7, 1, '{\"brightness\":5}')",
            [],
        )
        .unwrap();
    db.text(tx, 500, "on", 7);
    db.text(tx, 2500, "off", 7);
    db.series("sensor.empty", 0, "", None, None);

    let q = PeriodQuery {
        entity_ids: vec!["sensor.a".into(), "sensor.empty".into(), "light.x".into()],
        start: t(1500),
        end: t(2 * H),
    };
    let out = db.store.period(&q).unwrap();
    assert_eq!(out.len(), 2);
    let a: Vec<(&str, i64)> = out[0]
        .iter()
        .map(|s| (s.state.as_str(), s.last_changed.as_millisecond()))
        .collect();
    assert_eq!(
        a,
        vec![
            ("20", 1500),
            ("67.7", 2000),
            ("unavailable", 3000),
            ("21", H + 5)
        ]
    );
    assert_eq!(
        serde_json::to_string(&out[0][0].attributes).unwrap(),
        r#"{"unit_of_measurement":"°F"}"#
    );
    assert_eq!(out[1][0].entity_id, "light.x");
    assert_eq!(out[1][0].state, "on");
    assert_eq!(out[1][0].last_changed, t(1500));
    assert_eq!(out[1][0].attributes["brightness"], 5);
    assert_eq!(out[1][1].state, "off");

    // Too many rows.
    let big = db.series("sensor.big", 0, "", Some(0), Some(0));
    {
        let mut c = db.sql();
        let tx = c.transaction().unwrap();
        for i in 0..=MAX_PERIOD_ROWS as i64 {
            tx.execute(
                "INSERT INTO staging (series_id, at_ms, raw) VALUES (?1, ?2, '1')",
                params![big, 10 * H + i],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let q = PeriodQuery {
        entity_ids: vec!["sensor.big".into()],
        start: t(10 * H),
        end: t(11 * H),
    };
    assert!(matches!(
        db.store.period(&q),
        Err(HistoryError::TooLarge(_))
    ));
}

#[test]
fn statistics_hour_5m_and_newest_series() {
    let mut db = Db::new();
    let old = db.series("sensor.a", 0, "°F", Some(0), Some(100));
    db.hour_stat(old, 0, 50.0);
    let id = db.series("sensor.a", 0, "°C", Some(0), Some(5 * H));
    db.hour_stat(id, 3600, 10.0);
    db.hour_stat(id, 7200, 11.0);
    {
        let c = db.sql();
        c.execute("INSERT INTO stats_5m VALUES (?1, 0, 10, 9, 11, 300)", [id])
            .unwrap();
        c.execute(
            "INSERT INTO stats_5m VALUES (?1, 300, 12, 12, 12, 300)",
            [id],
        )
        .unwrap();
        // Two staged pieces of window 600, and a staged piece of packed window 300.
        c.execute("INSERT INTO stats_staging (series_id, start_s, mean, min, max, secs) VALUES (?1, 600, 10, 8, 12, 100)", [id]).unwrap();
        c.execute("INSERT INTO stats_staging (series_id, start_s, mean, min, max, secs) VALUES (?1, 600, 20, 15, 25, 100)", [id]).unwrap();
        c.execute("INSERT INTO stats_5m VALUES (?1, 0, 1, 1, 1, 1)", [old])
            .ok();
    }
    let q = |period, start: i64, end: i64| StatsQuery {
        entity_ids: vec!["sensor.a".into(), "sensor.none".into()],
        period,
        start: t(start),
        end: t(end),
    };
    let h = db.store.statistics(&q(Period::Hour, 0, 3 * H)).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].0, "sensor.a");
    let means: Vec<f64> = h[0].1.iter().map(|s| s.mean).collect();
    assert_eq!(means, vec![10.0, 11.0]);

    let m = db.store.statistics(&q(Period::FiveMinutes, 0, H)).unwrap();
    let rows = &m[0].1;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].start, t(600_000));
    assert_eq!(rows[2].mean, 15.0);
    assert_eq!((rows[2].min, rows[2].max, rows[2].secs), (8.0, 25.0, 200.0));
    let m = db
        .store
        .statistics(&q(Period::FiveMinutes, 300_000, 600_000))
        .unwrap();
    assert_eq!(m[0].1.len(), 1);
}

#[test]
fn status_sizes_growth_and_gaps() {
    let mut db = Db::new();
    let s = db.store.status().unwrap();
    assert!(s.bytes > 0);
    assert_eq!(s.series, 0);
    assert_eq!(s.growth_per_day, None);
    assert!(s.gaps.is_empty());
    assert_eq!((s.write_errors, s.last_write), (0, None));

    db.series("a.b", 0, "", None, None);
    db.sql()
        .execute("INSERT INTO size_log VALUES ('2026-11-01', 1000)", [])
        .unwrap();
    assert_eq!(db.store.status().unwrap().growth_per_day, None);
    db.sql()
        .execute("INSERT INTO size_log VALUES ('2026-11-08', 8000)", [])
        .unwrap();
    db.sql()
        .execute("INSERT INTO size_log VALUES ('2026-10-01', 1)", [])
        .unwrap(); // too old
    for i in 0..12 {
        db.sql()
            .execute(
                "INSERT INTO gaps VALUES (?1, ?2)",
                params![i * 1000, i * 1000 + 500],
            )
            .unwrap();
    }
    let s = db.store.status().unwrap();
    assert_eq!(s.series, 1);
    assert_eq!(s.growth_per_day, Some(1000));
    assert_eq!(s.gaps.len(), 10);
    assert_eq!(s.gaps[0], (t(11_000), t(11_500)));
    assert_eq!(
        db.store.series("a.b").unwrap()[0].key.kind,
        SeriesKind::Numeric
    );
}

/// D37 as refined in wave 5: until whole hours have been purged (or imported), a range that starts
/// before the first reading still draws the raw readings, even though the first hourly row starts
/// at the top of that reading's hour.
#[test]
fn chart_raw_until_hours_are_purged() {
    let mut db = Db::new();
    let q = |start: i64, end: i64| ChartQuery {
        entity_id: "sensor.o".into(),
        start: t(start),
        end: t(end),
        now: t(end),
        width: 800,
    };

    // Readings from 100:41 to 101:45 and an hourly row for hour 100 (it starts at 100:00).
    let first = 100 * H + 41 * 60_000;
    let id = db.series(
        "sensor.o",
        0,
        "°F",
        Some(first),
        Some(101 * H + 45 * 60_000),
    );
    db.block(id, 100, &[(first, "70.1"), (first + 60_000, "70.3")]);
    db.block(id, 101, &[(101 * H + 45 * 60_000, "70.4")]);
    db.hour_stat(id, 100 * 3600, 70.2);
    let c = db.store.chart(&q(90 * H, 114 * H)).unwrap();
    assert!(
        matches!(c.data, ChartData::Points { ref points, .. } if points.len() == 3),
        "{c:?}"
    );

    // Hours 98 and 99 exist only as hourly rows (their blocks were purged): hourly.
    db.hour_stat(id, 98 * 3600, 69.0);
    db.hour_stat(id, 99 * 3600, 69.5);
    let c = db.store.chart(&q(90 * H, 114 * H)).unwrap();
    assert!(matches!(c.data, ChartData::Hourly { .. }), "{c:?}");
}
