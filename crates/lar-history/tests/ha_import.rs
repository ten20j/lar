//! `ha_import` against small hand-built Home Assistant databases (card HI).

use std::path::Path;

use lar_history::ha_import::{self, HaStatistic};

/// A recorder database with only `has_mean` (older schemas).
fn old_db(path: &Path) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE schema_changes (change_id INTEGER PRIMARY KEY, schema_version INTEGER);
         INSERT INTO schema_changes (schema_version) VALUES (40), (43);
         CREATE TABLE statistics_meta (id INTEGER PRIMARY KEY, statistic_id TEXT, source TEXT,
            unit_of_measurement TEXT, has_mean INTEGER);
         CREATE TABLE statistics (id INTEGER PRIMARY KEY, metadata_id INTEGER, start_ts REAL,
            mean REAL, min REAL, max REAL);
         INSERT INTO statistics_meta VALUES
            (1, 'sensor.temp', 'recorder', '°C', 1),
            (2, 'sensor.energy', 'recorder', 'kWh', 0),
            (3, 'sensor.ext', 'recorder', 'W', 1),
            (4, 'sensor.hum', 'recorder', NULL, 1),
            (5, 'sensor.temp:external', 'recorder', 'W', 1),
            (6, 'sensor.sourced', 'other', 'W', 1);
         INSERT INTO statistics (metadata_id, start_ts, mean, min, max) VALUES
            (1, 7200.0, 21.5, 20.0, 23.0),
            (1, 3600.0, 20.5, 19.0, 22.0),
            (1, 10800.0, NULL, 19.0, 22.0),
            (1, 14400.0, 20.0, NULL, 22.0),
            (1, 18000.0, 20.0, 19.0, NULL),
            (2, 3600.0, 1.0, 1.0, 1.0),
            (3, 3600.0, 5.0, 5.0, 5.0),
            (4, 3600.0, 50.0, 40.0, 60.0),
            (5, 3600.0, 5.0, 5.0, 5.0),
            (6, 3600.0, 5.0, 5.0, 5.0);",
    )
    .unwrap();
}

/// A newer database with `mean_type` too; `has_mean` is 1 for the circular one on purpose.
fn new_db(path: &Path) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE schema_changes (change_id INTEGER PRIMARY KEY, schema_version INTEGER);
         INSERT INTO schema_changes (schema_version) VALUES (51);
         CREATE TABLE statistics_meta (id INTEGER PRIMARY KEY, statistic_id TEXT, source TEXT,
            unit_of_measurement TEXT, has_mean INTEGER, mean_type INTEGER);
         CREATE TABLE statistics (id INTEGER PRIMARY KEY, metadata_id INTEGER, start_ts REAL,
            mean REAL, min REAL, max REAL);
         INSERT INTO statistics_meta VALUES
            (1, 'sensor.temp', 'recorder', '°C', 1, 1),
            (2, 'sensor.wind_bearing', 'recorder', '°', 1, 2),
            (3, 'sensor.total', 'recorder', 'kWh', 0, 0);
         INSERT INTO statistics (metadata_id, start_ts, mean, min, max) VALUES
            (1, 3600.0, 20.5, 19.0, 22.0),
            (2, 3600.0, 180.0, 0.0, 359.0),
            (3, 3600.0, 1.0, 1.0, 1.0);",
    )
    .unwrap();
}

fn stat(id: &str, unit: &str, hours: usize) -> HaStatistic {
    HaStatistic {
        statistic_id: id.into(),
        unit: unit.into(),
        hours,
    }
}

#[test]
fn old_schema_lists_recorder_statistics_with_a_mean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ha.db");
    old_db(&path);
    let ha = ha_import::open(&path).unwrap();
    assert_eq!(ha.schema_version().unwrap(), Some(43));
    assert_eq!(
        ha.statistics().unwrap(),
        vec![
            stat("sensor.ext", "W", 1),
            stat("sensor.hum", "", 1),
            stat("sensor.temp", "°C", 2),
        ]
    );
}

#[test]
fn hourly_skips_null_means_and_external_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ha.db");
    old_db(&path);
    let ha = ha_import::open(&path).unwrap();
    let rows = ha.hourly("sensor.temp").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].start.as_second(), 3600);
    assert_eq!(rows[1].start.as_second(), 7200);
    assert_eq!(
        (rows[0].mean, rows[0].min, rows[0].max, rows[0].secs),
        (20.5, 19.0, 22.0, 3600.0)
    );
    assert!(ha.hourly("sensor.temp:external").unwrap().is_empty());
    assert!(ha.hourly("sensor.nothing").unwrap().is_empty());
}

#[test]
fn new_schema_uses_mean_type_and_skips_circular() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ha.db");
    new_db(&path);
    let ha = ha_import::open(&path).unwrap();
    assert_eq!(ha.schema_version().unwrap(), Some(51));
    assert_eq!(ha.statistics().unwrap(), vec![stat("sensor.temp", "°C", 1)]);
}

#[test]
fn missing_file_is_an_error_and_nothing_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope.db");
    assert!(ha_import::open(&path).is_err());
    assert!(!path.exists());
}

#[test]
fn a_path_with_odd_characters_opens() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("my ha #1?");
    std::fs::create_dir(&sub).unwrap();
    let path = sub.join("ha 100%.db");
    old_db(&path);
    assert_eq!(
        ha_import::open(&path).unwrap().schema_version().unwrap(),
        Some(43)
    );
}
