//! SW: appends, packing, purge and import rows, read back with plain SQL.
#![cfg(feature = "sqlite")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_config::{EntityRule, HistoryConfig, KeepRaw};
use lar_history::codec::{self, Sample};
use lar_history::sqlite::SqliteHistory;
use lar_history::{HistoryStore, Op, Rules, SeriesKey, SeriesKind, Stat};
use lar_plugin_api::{Attributes, EntityId, State};
use rusqlite::{Connection, params};
use tempfile::TempDir;

const H: i64 = 3_600_000;

fn open() -> (TempDir, SqliteHistory) {
    let dir = tempfile::tempdir().unwrap();
    let h = SqliteHistory::open(&dir.path().join("history.db")).unwrap();
    (dir, h)
}

fn sql(dir: &TempDir) -> Connection {
    Connection::open(dir.path().join("history.db")).unwrap()
}

fn num(id: &str) -> SeriesKey {
    SeriesKey {
        entity_id: id.to_owned(),
        kind: SeriesKind::Numeric,
        unit: "°C".to_owned(),
    }
}

fn text(id: &str) -> SeriesKey {
    SeriesKey {
        entity_id: id.to_owned(),
        kind: SeriesKind::Text,
        unit: String::new(),
    }
}

fn reading(id: &str, at_ms: i64, raw: Option<&str>) -> Op {
    Op::Reading {
        key: num(id),
        at_ms,
        raw: raw.map(str::to_owned),
    }
}

fn state(id: &str, s: &str, attrs: &[(&str, &str)]) -> Arc<State> {
    let mut a = Attributes::new();
    for (k, v) in attrs {
        a.insert((*k).to_owned(), serde_json::Value::String((*v).to_owned()));
    }
    let now = Timestamp::from_second(0).unwrap();
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: s.to_owned(),
        attributes: a,
        last_changed: now,
        last_updated: now,
    })
}

fn text_op(id: &str, at_ms: i64, s: &str, attrs: &[(&str, &str)]) -> Op {
    Op::Text {
        key: text(id),
        at_ms,
        state: state(id, s, attrs),
    }
}

fn stat5(id: &str, start_s: i64, mean: f64, secs: f64) -> Op {
    Op::Stat5m {
        key: num(id),
        start_s,
        mean,
        min: mean - 1.0,
        max: mean + 1.0,
        secs,
    }
}

fn count(c: &Connection, table: &str) -> i64 {
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn rules_keep(d: Duration) -> Rules {
    let cfg = HistoryConfig {
        keep_raw: KeepRaw::For(d),
        ..HistoryConfig::default()
    };
    Rules::from_config(&cfg).unwrap()
}

fn block(c: &Connection, hour: i64) -> (i64, Vec<(i64, Sample)>) {
    let (n, data): (i64, Vec<u8>) = c
        .query_row(
            "SELECT count, data FROM num_blocks WHERE hour = ?1",
            params![hour],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    (n, codec::decode(hour, &data).unwrap())
}

fn values(points: &[(i64, Sample)]) -> Vec<(i64, Option<f64>)> {
    points.iter().map(|(t, s)| (*t, s.value())).collect()
}

#[test]
fn batch_lands_in_the_right_tables() {
    let (dir, mut h) = open();
    h.append(&[
        reading("sensor.a", 1000, Some("20.5")),
        reading("sensor.a", 2000, None),
        reading("sensor.b", 3000, Some("7")),
        text_op("sensor.t", 4000, "on", &[("x", "1")]),
        text_op("sensor.t", 5000, "off", &[("x", "1")]),
        stat5("sensor.a", 0, 20.0, 300.0),
        Op::Gap {
            from_ms: 10,
            to_ms: 20,
        },
    ])
    .unwrap();
    let c = sql(&dir);
    assert_eq!(count(&c, "staging"), 3);
    assert_eq!(count(&c, "text_states"), 2);
    assert_eq!(count(&c, "stats_staging"), 1);
    assert_eq!(count(&c, "gaps"), 1);
    assert_eq!(count(&c, "series"), 3);
    let nulls: i64 = c
        .query_row("SELECT count(*) FROM staging WHERE raw IS NULL", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(nulls, 1);
}

#[test]
fn attribute_sets_are_shared_and_checked_by_json() {
    let (dir, mut h) = open();
    h.append(&[
        text_op("sensor.t", 1000, "a", &[("k", "v")]),
        text_op("sensor.t", 2000, "b", &[("k", "v")]),
    ])
    .unwrap();
    assert_eq!(count(&sql(&dir), "attributes"), 1);
    h.append(&[text_op("sensor.t", 3000, "c", &[("k", "w")])])
        .unwrap();
    assert_eq!(count(&sql(&dir), "attributes"), 2);

    // A hand-made row with the same hash as {"k":"z"} but other JSON must not be reused.
    let c = sql(&dir);
    let json = r#"{"k":"z"}"#;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    c.execute(
        "INSERT INTO attributes (hash, json) VALUES (?1, ?2)",
        params![hash as i64, r#"{"k":"other"}"#],
    )
    .unwrap();
    h.append(&[text_op("sensor.t", 4000, "d", &[("k", "z")])])
        .unwrap();
    assert_eq!(count(&c, "attributes"), 4);
    let stored: String = c
        .query_row(
            "SELECT a.json FROM text_states t JOIN attributes a ON a.id = t.attrs_id \
             WHERE t.at_ms = 4000",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, json);
}

#[test]
fn text_at_the_same_time() {
    let (dir, mut h) = open();
    h.append(&[
        text_op("sensor.t", 1000, "on", &[]),
        text_op("sensor.t", 1000, "on", &[]),
        text_op("sensor.t", 1000, "off", &[]),
    ])
    .unwrap();
    let c = sql(&dir);
    let rows: Vec<(i64, String)> = c
        .prepare("SELECT at_ms, state FROM text_states ORDER BY at_ms")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows, vec![(1000, "on".into()), (1001, "off".into())]);
}

#[test]
fn first_and_last_after_two_batches() {
    let (dir, mut h) = open();
    h.append(&[
        reading("sensor.a", 5000, Some("1")),
        reading("sensor.a", 3000, Some("2")),
    ])
    .unwrap();
    h.append(&[reading("sensor.a", 9000, Some("3"))]).unwrap();
    let (first, last): (i64, i64) = sql(&dir)
        .query_row("SELECT first_ms, last_ms FROM series", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((first, last), (3000, 9000));
}

#[test]
fn pack_makes_blocks_and_merges_late_readings() {
    let (dir, mut h) = open();
    let mut ops = Vec::new();
    let mut want = Vec::new();
    for i in 0..120_i64 {
        let at = i * 60_000 + 500;
        let raw = format!("{}.{}", 10 + i % 7, i % 10);
        ops.push(reading("sensor.a", at, Some(&raw)));
        want.push((at, Some(raw.parse::<f64>().unwrap())));
    }
    h.append(&ops).unwrap();
    let rep = h.pack(2).unwrap();
    assert_eq!((rep.blocks, rep.readings), (2, 120));
    let c = sql(&dir);
    assert_eq!(count(&c, "staging"), 0);
    let (n0, p0) = block(&c, 0);
    let (n1, p1) = block(&c, 1);
    assert_eq!((n0, n1), (60, 60));
    let mut got = values(&p0);
    got.extend(values(&p1));
    assert_eq!(got, want);

    // Packing again changes nothing.
    let rep = h.pack(2).unwrap();
    assert_eq!((rep.blocks, rep.readings), (0, 0));
    assert_eq!(block(&c, 0).0, 60);

    // A late reading for a packed hour is merged; an exact duplicate is dropped.
    h.append(&[
        reading("sensor.a", 1000, Some("99")),
        reading("sensor.a", 500, Some("10.0")),
    ])
    .unwrap();
    h.pack(2).unwrap();
    let (n, p) = block(&c, 0);
    assert_eq!(n, 61);
    assert_eq!(p.len(), 61);
    assert_eq!(p[0].0, 500);
    assert_eq!((p[1].0, p[1].1.value()), (1000, Some(99.0)));
    assert!(p.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(count(&c, "staging"), 0);
}

#[test]
fn pack_leaves_recent_hours_staged() {
    let (dir, mut h) = open();
    h.append(&[
        reading("sensor.a", 500, Some("1")),
        reading("sensor.a", H + 500, Some("2")),
    ])
    .unwrap();
    h.pack(1).unwrap();
    let c = sql(&dir);
    assert_eq!(count(&c, "staging"), 1);
    assert_eq!(count(&c, "num_blocks"), 1);
}

#[test]
fn pack_statistics() {
    let (dir, mut h) = open();
    let mut ops: Vec<Op> = (0..12)
        .map(|i| stat5("sensor.a", i * 300, 20.0, 300.0))
        .collect();
    // Overwrite the last window's content: 300 s at 20 and 100 s at 23 in another hour.
    ops.push(stat5("sensor.a", 3600, 20.0, 300.0));
    ops.push(stat5("sensor.a", 3900, 23.0, 100.0));
    h.append(&ops).unwrap();
    let rep = h.pack(2).unwrap();
    assert_eq!((rep.stat_rows, rep.hours), (14, 2));
    let c = sql(&dir);
    assert_eq!(count(&c, "stats_5m"), 14);
    assert_eq!(count(&c, "stats_staging"), 0);
    let hour_rows: Vec<(i64, f64, f64, i64)> = c
        .prepare("SELECT start_s, mean, secs, imported FROM stats_hour ORDER BY start_s")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(hour_rows.len(), 2);
    assert_eq!(hour_rows[0], (0, 20.0, 3600.0, 0));
    assert_eq!(hour_rows[1], (3600, 20.75, 400.0, 0));
}

#[test]
fn partial_windows_merge() {
    let (dir, mut h) = open();
    h.append(&[stat5("sensor.a", 0, 20.0, 90.0)]).unwrap();
    h.pack(1).unwrap();
    h.append(&[stat5("sensor.a", 0, 30.0, 210.0)]).unwrap();
    h.pack(1).unwrap();
    let c = sql(&dir);
    assert_eq!(count(&c, "stats_5m"), 1);
    let (mean, min, max, secs): (f64, f64, f64, f64) = c
        .query_row("SELECT mean, min, max, secs FROM stats_5m", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap();
    assert_eq!((mean, min, max, secs), (27.0, 19.0, 31.0, 300.0));
    let hour_mean: f64 = c
        .query_row("SELECT mean FROM stats_hour", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hour_mean, 27.0);

    // Two partial rows staged together merge the same way.
    h.append(&[
        stat5("sensor.a", 300, 20.0, 90.0),
        stat5("sensor.a", 300, 30.0, 210.0),
    ])
    .unwrap();
    h.pack(1).unwrap();
    let (mean, secs): (f64, f64) = c
        .query_row(
            "SELECT mean, secs FROM stats_5m WHERE start_s = 300",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((mean, secs), (27.0, 300.0));
}

#[test]
fn purge_keep_raw() {
    let (dir, mut h) = open();
    let now = Timestamp::from_second(100 * 3600 + 1800).unwrap();
    // Cutoff with keep_raw 1h: 99.5 h, so hour 99 survives and hour 98 goes.
    let mut ops = vec![
        reading("sensor.a", 98 * H + 10, Some("1")),
        reading("sensor.a", 99 * H + 10, Some("2")),
        reading("sensor.a", 100 * H + 10, Some("3")),
        text_op("sensor.t", 90 * H, "old", &[("a", "1")]),
        text_op("sensor.t", 95 * H, "in effect", &[("b", "1")]),
        text_op("sensor.t", 100 * H, "new", &[("c", "1")]),
    ];
    ops.push(Op::Gap {
        from_ms: 0,
        to_ms: 1000,
    });
    h.append(&ops).unwrap();
    h.pack(100).unwrap();
    h.append(&[reading("sensor.a", 97 * H, Some("9"))]).unwrap();
    let rep = h
        .purge(now, &rules_keep(Duration::from_secs(3600)))
        .unwrap();
    let c = sql(&dir);
    let hours: Vec<i64> = c
        .prepare("SELECT hour FROM num_blocks ORDER BY hour")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(hours, vec![99]);
    assert_eq!(rep.blocks, 1);
    assert_eq!(count(&c, "staging"), 1); // the 100 h reading was never packed, the 97 h one went
    let states: Vec<String> = c
        .prepare("SELECT state FROM text_states ORDER BY at_ms")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(states, vec!["in effect", "new"]);
    assert_eq!(rep.text_rows, 1);
    assert_eq!(count(&c, "attributes"), 2); // the orphan went
    assert_eq!(count(&c, "gaps"), 1);
    let today = "1970-01-05";
    let bytes: i64 = c
        .query_row("SELECT bytes FROM size_log WHERE day = ?1", [today], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(bytes > 0);
}

#[test]
fn purge_forever_and_per_entity() {
    let (dir, mut h) = open();
    let now = Timestamp::from_second(1000 * 3600).unwrap();
    h.append(&[
        reading("sensor.a", 10 * H, Some("1")),
        reading("sensor.b", 10 * H, Some("1")),
    ])
    .unwrap();
    h.pack(11).unwrap();
    let mut entities = BTreeMap::new();
    entities.insert(
        "sensor.a".to_owned(),
        EntityRule {
            exclude: None,
            keep_raw: Some(KeepRaw::Forever),
            min_interval: None,
            min_change: None,
        },
    );
    let cfg = HistoryConfig {
        keep_raw: KeepRaw::For(Duration::from_secs(3600)),
        entities,
        ..HistoryConfig::default()
    };
    h.purge(now, &Rules::from_config(&cfg).unwrap()).unwrap();
    let c = sql(&dir);
    assert_eq!(count(&c, "num_blocks"), 1);
    let cfg = HistoryConfig {
        keep_raw: KeepRaw::Forever,
        ..HistoryConfig::default()
    };
    h.purge(now, &Rules::from_config(&cfg).unwrap()).unwrap();
    assert_eq!(count(&c, "num_blocks"), 1);
}

#[test]
fn purge_statistics_and_gaps() {
    let (dir, mut h) = open();
    let now_s = 400 * 86_400;
    let now = Timestamp::from_second(now_s).unwrap();
    let old = now_s - 11 * 86_400;
    let fresh = now_s - 9 * 86_400;
    h.append(&[
        stat5("sensor.a", old, 20.0, 300.0),
        stat5("sensor.a", fresh, 20.0, 300.0),
        Op::Gap {
            from_ms: 0,
            to_ms: 1000,
        },
        Op::Gap {
            from_ms: now_s * 1000 - 1000,
            to_ms: now_s * 1000,
        },
    ])
    .unwrap();
    h.pack(i64::MAX / H).unwrap();
    let rep = h
        .purge(now, &rules_keep(Duration::from_secs(365 * 86_400)))
        .unwrap();
    let c = sql(&dir);
    assert_eq!(rep.stat_rows, 1);
    assert_eq!(count(&c, "stats_5m"), 1);
    assert_eq!(count(&c, "stats_hour"), 2);
    assert_eq!(count(&c, "gaps"), 1);
}

fn stat_hour(start_s: i64, mean: f64) -> Stat {
    Stat {
        start: Timestamp::from_second(start_s).unwrap(),
        mean,
        min: mean - 1.0,
        max: mean + 1.0,
        secs: 3600.0,
    }
}

#[test]
fn import_rows() {
    let (dir, mut h) = open();
    let key = num("sensor.a");
    h.append(&[reading("sensor.a", 10 * H + 600_000, Some("5"))])
        .unwrap();
    let rows = [
        stat_hour(8 * 3600, 1.0),
        stat_hour(9 * 3600, 2.0),
        stat_hour(10 * 3600, 3.0), // overlaps the first reading
        stat_hour(11 * 3600, 4.0),
    ];
    let rep = h.import_hourly(&key, &rows).unwrap();
    assert_eq!((rep.imported, rep.skipped), (2, 2));
    let c = sql(&dir);
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM stats_hour WHERE imported = 1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    let rep = h.import_hourly(&key, &rows).unwrap();
    assert_eq!((rep.imported, rep.skipped), (0, 4));
    assert_eq!(count(&c, "stats_hour"), 2);
}

#[test]
fn import_with_no_first_reading_takes_everything() {
    let (dir, mut h) = open();
    let key = num("sensor.new");
    let rows = [stat_hour(0, 1.0), stat_hour(3600, 2.0)];
    let rep = h.import_hourly(&key, &rows).unwrap();
    assert_eq!((rep.imported, rep.skipped), (2, 0));
    assert_eq!(count(&sql(&dir), "stats_hour"), 2);
    let first: Option<i64> = sql(&dir)
        .query_row("SELECT first_ms FROM series", [], |r| r.get(0))
        .unwrap();
    assert_eq!(first, None);
}

fn wal_len(dir: &TempDir) -> u64 {
    std::fs::metadata(dir.path().join("history.db-wal"))
        .map(|m| m.len())
        .unwrap_or(0)
}

#[test]
fn write_volume() {
    let (dir, mut h) = open();
    let mut prev = wal_len(&dir);
    let mut deltas = Vec::new();
    for batch in 0..120_i64 {
        let at = batch * 30_000 + 100;
        let ops: Vec<Op> = (0..200)
            .map(|s| {
                let raw = format!("{}.{}", 15 + (s + batch) % 9, (s * 7 + batch) % 10);
                reading(&format!("sensor.s{s}"), at, Some(&raw))
            })
            .collect();
        h.append(&ops).unwrap();
        let now = wal_len(&dir);
        deltas.push(now.saturating_sub(prev));
        prev = now;
    }
    let total: u64 = deltas.iter().sum();
    let mut stats: Vec<Op> = Vec::new();
    for s in 0..200 {
        for w in 0..12 {
            stats.push(stat5(&format!("sensor.s{s}"), w * 300, 20.0, 300.0));
        }
    }
    h.append(&stats).unwrap();
    let before_pack = wal_len(&dir);
    h.pack(1).unwrap();
    let pack = wal_len(&dir).saturating_sub(before_pack);
    println!(
        "write volume: 120 batches x 200 series: WAL grew {total} bytes ({} per batch on average, \
         {} at most); pack grew it by {pack} bytes (WAL file size, lower bound if it was reset)",
        total / 120,
        deltas.iter().max().unwrap()
    );
}
