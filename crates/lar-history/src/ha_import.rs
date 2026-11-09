//! Reading Home Assistant's hourly statistics (Phase 3 plan section 10, card HI; D40).

use std::path::Path;

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};

use crate::{HistoryError, Stat};

/// One statistic HA has: recorder-sourced, with a mean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaStatistic {
    /// The entity id.
    pub statistic_id: String,
    /// HA's unit of measurement, "" if none.
    pub unit: String,
    /// How many hourly rows it has.
    pub hours: usize,
}

/// A Home Assistant database, opened read-only.
#[derive(Debug)]
pub struct HaDb {
    conn: Connection,
}

/// Percent-encodes what a SQLite URI path can't hold as is.
fn uri_path(path: &Path) -> String {
    let mut out = String::new();
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Opens with `file:<path>?mode=ro&immutable=1`; never writes.
pub fn open(path: &Path) -> Result<HaDb, HistoryError> {
    if !path.is_file() {
        return Err(HistoryError::NotFound(format!(
            "{} does not exist",
            path.display()
        )));
    }
    // `immutable` skips locking and the WAL, so a copy taken while HA ran opens as it is.
    let uri = format!("file:{}?mode=ro&immutable=1", uri_path(path));
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    Ok(HaDb { conn })
}

impl HaDb {
    fn columns(&self, table: &str) -> Result<Vec<String>, HistoryError> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
        Ok(names.collect::<Result<Vec<_>, _>>()?)
    }

    /// `max(schema_version)` from `schema_changes`.
    pub fn schema_version(&self) -> Result<Option<i64>, HistoryError> {
        Ok(self
            .conn
            .query_row("SELECT max(schema_version) FROM schema_changes", [], |r| {
                r.get(0)
            })?)
    }

    /// Recorder-sourced statistics with a mean: `mean_type = 1` if that column exists, else `has_mean = 1`.
    pub fn statistics(&self) -> Result<Vec<HaStatistic>, HistoryError> {
        let cols = self.columns("statistics_meta")?;
        let filter = if cols.iter().any(|c| c == "mean_type") {
            "m.mean_type = 1"
        } else if cols.iter().any(|c| c == "has_mean") {
            "m.has_mean = 1"
        } else {
            return Err(HistoryError::Corrupt(
                "statistics_meta has neither mean_type nor has_mean".into(),
            ));
        };
        let sql = format!(
            "SELECT m.statistic_id, COALESCE(m.unit_of_measurement, ''), \
                    (SELECT count(*) FROM statistics s WHERE s.metadata_id = m.id \
                       AND s.start_ts IS NOT NULL AND s.mean IS NOT NULL \
                       AND s.min IS NOT NULL AND s.max IS NOT NULL) \
             FROM statistics_meta m \
             WHERE m.source = 'recorder' AND {filter} AND instr(m.statistic_id, ':') = 0 \
             ORDER BY m.statistic_id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(HaStatistic {
                statistic_id: r.get(0)?,
                unit: r.get(1)?,
                hours: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Hourly rows with mean, min and max all present, oldest first; `secs` 3600.
    pub fn hourly(&self, statistic_id: &str) -> Result<Vec<Stat>, HistoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.start_ts, s.mean, s.min, s.max FROM statistics s \
             JOIN statistics_meta m ON m.id = s.metadata_id \
             WHERE m.statistic_id = ?1 AND m.source = 'recorder' \
               AND instr(m.statistic_id, ':') = 0 \
               AND s.start_ts IS NOT NULL AND s.mean IS NOT NULL \
               AND s.min IS NOT NULL AND s.max IS NOT NULL \
             ORDER BY s.start_ts",
        )?;
        let rows = stmt.query_map([statistic_id], |r| {
            Ok((
                r.get::<_, f64>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, f64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (ts, mean, min, max) = row?;
            // A start outside jiff's range is garbage; leave the row out.
            let Ok(start) = Timestamp::from_second(ts.round() as i64) else {
                continue;
            };
            out.push(Stat {
                start,
                mean,
                min,
                max,
                secs: 3600.0,
            });
        }
        Ok(out)
    }
}
