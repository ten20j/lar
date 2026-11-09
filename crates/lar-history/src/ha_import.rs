//! Reading Home Assistant's hourly statistics (Phase 3 plan section 10, card HI; D40).
//! Card HI fills this in.
// CARD HI: delete this line once the bodies are in.
#![allow(unused_variables, dead_code)]

use std::path::Path;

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
    conn: rusqlite::Connection,
}

/// Opens with `file:<path>?mode=ro&immutable=1`; never writes.
pub fn open(path: &Path) -> Result<HaDb, HistoryError> {
    todo!("card HI")
}

impl HaDb {
    /// `max(schema_version)` from `schema_changes`.
    pub fn schema_version(&self) -> Result<Option<i64>, HistoryError> {
        todo!("card HI")
    }

    /// Recorder-sourced statistics with a mean: `mean_type = 1` if that column exists, else `has_mean = 1`.
    pub fn statistics(&self) -> Result<Vec<HaStatistic>, HistoryError> {
        todo!("card HI")
    }

    /// Hourly rows with mean, min and max all present, oldest first; `secs` 3600.
    pub fn hourly(&self, statistic_id: &str) -> Result<Vec<Stat>, HistoryError> {
        todo!("card HI")
    }
}
