//! The SQLite store behind [`HistoryStore`] (Phase 3 plan section 5.5). Cards SW (`write.rs`)
//! and SR (`read.rs`) fill in the bodies; this file and `schema.rs` are final.

mod read;
pub mod schema;
mod write;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, params};

use crate::{
    Chart, ChartQuery, HistoryError, HistoryStatus, HistoryStore, ImportReport, Op, PackReport,
    PeriodQuery, PeriodState, PurgeReport, ReadingsPage, ReadingsQuery, Rules, SeriesInfo,
    SeriesKey, SeriesKind, Stat, StatsQuery,
};

impl From<rusqlite::Error> for HistoryError {
    fn from(e: rusqlite::Error) -> Self {
        HistoryError::Backend(e.to_string())
    }
}

/// `history.db`, opened on the history thread's own connection (D36).
pub struct SqliteHistory {
    pub(crate) conn: Connection,
    #[allow(dead_code)] // card SR reads it for the status
    pub(crate) path: PathBuf,
    pub(crate) series_cache: HashMap<SeriesKey, i64>,
}

impl SqliteHistory {
    /// Opens or creates the file, sets the pragmas and creates the tables.
    pub fn open(path: &Path) -> Result<Self, HistoryError> {
        let conn = Connection::open(path)?;
        schema::apply(&conn)?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            series_cache: HashMap::new(),
        })
    }

    /// Every numeric series, for `lar import history` when no entity is named.
    pub fn numeric_series(&mut self) -> Result<Vec<SeriesKey>, HistoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT entity_id, unit FROM series WHERE kind = 0 ORDER BY entity_id, unit",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SeriesKey {
                entity_id: r.get(0)?,
                kind: SeriesKind::Numeric,
                unit: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Get-or-create (`INSERT OR IGNORE`, then `SELECT`), cached. With `create` false, a series
    /// that doesn't exist is `None`.
    #[allow(dead_code)] // cards SW and SR call it
    pub(crate) fn series_id(
        &mut self,
        key: &SeriesKey,
        create: bool,
    ) -> Result<Option<i64>, HistoryError> {
        if let Some(id) = self.series_cache.get(key) {
            return Ok(Some(*id));
        }
        let kind = match key.kind {
            SeriesKind::Numeric => 0_i64,
            SeriesKind::Text => 1_i64,
        };
        if create {
            self.conn.execute(
                "INSERT OR IGNORE INTO series (entity_id, kind, unit) VALUES (?1, ?2, ?3)",
                params![key.entity_id, kind, key.unit],
            )?;
        }
        let id: Option<i64> = match self.conn.query_row(
            "SELECT id FROM series WHERE entity_id = ?1 AND kind = ?2 AND unit = ?3",
            params![key.entity_id, kind, key.unit],
            |r| r.get(0),
        ) {
            Ok(id) => Some(id),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(id) = id {
            self.series_cache.insert(key.clone(), id);
        }
        Ok(id)
    }
}

impl HistoryStore for SqliteHistory {
    fn append(&mut self, ops: &[Op]) -> Result<(), HistoryError> {
        self.append_ops(ops)
    }

    fn pack(&mut self, before_hour: i64) -> Result<PackReport, HistoryError> {
        self.pack_hours(before_hour)
    }

    fn purge(&mut self, now: Timestamp, rules: &Rules) -> Result<PurgeReport, HistoryError> {
        self.purge_old(now, rules)
    }

    fn import_hourly(
        &mut self,
        key: &SeriesKey,
        rows: &[Stat],
    ) -> Result<ImportReport, HistoryError> {
        self.import_hourly_rows(key, rows)
    }

    fn series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        self.read_series(entity_id)
    }

    fn readings(&mut self, q: &ReadingsQuery) -> Result<ReadingsPage, HistoryError> {
        self.read_readings(q)
    }

    fn chart(&mut self, q: &ChartQuery) -> Result<Chart, HistoryError> {
        self.read_chart(q)
    }

    fn period(&mut self, q: &PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        self.read_period(q)
    }

    fn statistics(&mut self, q: &StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        self.read_statistics(q)
    }

    fn status(&mut self) -> Result<HistoryStatus, HistoryError> {
        self.read_status()
    }
}
