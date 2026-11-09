//! `lar import history`, run as the real binary against a temporary config directory (card HI).

use std::path::Path;
use std::process::Command;

use lar_history::sqlite::SqliteHistory;
use lar_history::{HistoryStore, Op, SeriesKey, SeriesKind};

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

fn lar(dir: &Path, from: &Path, extra: &[&str]) -> Out {
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(["import", "history", "--from"])
        .arg(from)
        .args(extra)
        .arg("--config")
        .arg(dir)
        .env_remove("LAR_CONFIG")
        .output()
        .unwrap();
    Out {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn config_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lar.yaml"),
        "time_zone: America/Los_Angeles\n",
    )
    .unwrap();
    dir
}

/// Three hourly rows for sensor.temp (hours 1 to 3 after the epoch), one for sensor.hum.
fn ha_db(path: &Path) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE schema_changes (change_id INTEGER PRIMARY KEY, schema_version INTEGER);
         INSERT INTO schema_changes (schema_version) VALUES (43);
         CREATE TABLE statistics_meta (id INTEGER PRIMARY KEY, statistic_id TEXT, source TEXT,
            unit_of_measurement TEXT, has_mean INTEGER);
         CREATE TABLE statistics (id INTEGER PRIMARY KEY, metadata_id INTEGER, start_ts REAL,
            mean REAL, min REAL, max REAL);
         INSERT INTO statistics_meta VALUES
            (1, 'sensor.temp', 'recorder', '°C', 1),
            (2, 'sensor.hum', 'recorder', '%', 1);
         INSERT INTO statistics (metadata_id, start_ts, mean, min, max) VALUES
            (1, 3600.0, 20.0, 19.0, 21.0),
            (1, 7200.0, 21.0, 20.0, 22.0),
            (1, 10800.0, 22.0, 21.0, 23.0),
            (2, 3600.0, 50.0, 40.0, 60.0);",
    )
    .unwrap();
}

fn key(id: &str, unit: &str) -> SeriesKey {
    SeriesKey {
        entity_id: id.into(),
        kind: SeriesKind::Numeric,
        unit: unit.into(),
    }
}

/// Lar's own first reading of `id` at `at_ms`.
fn lar_reading(dir: &Path, id: &str, unit: &str, at_ms: i64) {
    let mut store = SqliteHistory::open(&dir.join("history.db")).unwrap();
    store
        .append(&[Op::Reading {
            key: key(id, unit),
            at_ms,
            raw: Some("20.0".into()),
        }])
        .unwrap();
}

fn hours_in(dir: &Path, id: &str) -> i64 {
    let c = rusqlite::Connection::open(dir.join("history.db")).unwrap();
    c.query_row(
        "SELECT count(*) FROM stats_hour h JOIN series s ON s.id = h.series_id \
         WHERE s.entity_id = ?1 AND h.imported = 1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn imports_into_an_empty_history_then_skips_everything() {
    let dir = config_dir();
    let ha = dir.path().join("ha.db");
    ha_db(&ha);
    let out = lar(dir.path(), &ha, &["--entity", "sensor.temp"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(out.stdout.contains("schema version: 43"), "{}", out.stdout);
    assert!(out.stdout.contains("Safe while Lar runs"), "{}", out.stdout);
    assert!(
        out.stdout.contains("sensor.temp (°C): 3 hours imported"),
        "{}",
        out.stdout
    );
    // 01:00 UTC on 1970-01-01 is 17:00 the evening before in Los Angeles.
    assert!(
        out.stdout
            .contains("from 1969-12-31 17:00 to 1969-12-31 19:00"),
        "{}",
        out.stdout
    );
    assert_eq!(hours_in(dir.path(), "sensor.temp"), 3);
    assert_eq!(hours_in(dir.path(), "sensor.hum"), 0);

    let again = lar(dir.path(), &ha, &["--entity", "sensor.temp"]);
    assert_eq!(again.code, 0, "{}", again.all());
    assert!(
        again.stdout.contains("0 hours imported"),
        "{}",
        again.stdout
    );
    assert!(again.stdout.contains("3 hours skipped"), "{}", again.stdout);
    assert_eq!(hours_in(dir.path(), "sensor.temp"), 3);
}

#[test]
fn skips_hours_from_lars_first_reading_on() {
    let dir = config_dir();
    let ha = dir.path().join("ha.db");
    ha_db(&ha);
    // Lar's first reading falls in hour 2 (7,200 s to 10,800 s), so only hour 1 ends before it.
    lar_reading(dir.path(), "sensor.temp", "°C", 7_300_000);
    // No --entity: every numeric entity Lar has.
    let out = lar(dir.path(), &ha, &[]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(
        out.stdout.contains("sensor.temp (°C): 1 hours imported"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("2 hours skipped"), "{}", out.stdout);
    assert!(!out.stdout.contains("sensor.hum"), "{}", out.stdout);
    assert_eq!(hours_in(dir.path(), "sensor.temp"), 1);
}

#[test]
fn lists_entities_ha_does_not_have() {
    let dir = config_dir();
    let ha = dir.path().join("ha.db");
    ha_db(&ha);
    let out = lar(
        dir.path(),
        &ha,
        &["--entity", "sensor.hum", "--entity", "sensor.nope"],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(
        out.stdout.contains("no statistics for: sensor.nope"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("sensor.hum (%): 1 hours"),
        "{}",
        out.stdout
    );
}

#[test]
fn a_unit_mismatch_starts_its_own_series_and_says_so() {
    let dir = config_dir();
    let ha = dir.path().join("ha.db");
    ha_db(&ha);
    lar_reading(dir.path(), "sensor.temp", "°F", 7_300_000);
    let out = lar(dir.path(), &ha, &["--entity", "sensor.temp"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(out.stdout.contains("own series"), "{}", out.stdout);
    assert!(out.stdout.contains("°F"), "{}", out.stdout);
    // The new °C series has no first reading, so all three hours go in.
    assert!(out.stdout.contains("3 hours imported"), "{}", out.stdout);
}

#[test]
fn a_missing_file_fails() {
    let dir = config_dir();
    let out = lar(dir.path(), &dir.path().join("missing.db"), &[]);
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(out.stderr.contains("error:"), "{}", out.stderr);
}
