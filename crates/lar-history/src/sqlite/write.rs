//! Writes: append, pack, purge, import (Phase 3 plan sections 5.3 and 5.5, D29, D34, D43).
//! Card SW fills this in.
// CARD SW: delete this line once the bodies are in.
#![allow(unused_variables)]

use jiff::Timestamp;

use super::SqliteHistory;
use crate::{HistoryError, ImportReport, Op, PackReport, PurgeReport, Rules, SeriesKey, Stat};

impl SqliteHistory {
    /// One transaction: staging rows, text rows, 5-minute statistics, gaps.
    pub(crate) fn append_ops(&mut self, ops: &[Op]) -> Result<(), HistoryError> {
        todo!("card SW")
    }

    /// Turns every hour before `before_hour` from staging into blocks and statistics.
    pub(crate) fn pack_hours(&mut self, before_hour: i64) -> Result<PackReport, HistoryError> {
        todo!("card SW")
    }

    /// Deletes what retention says is old (D43).
    pub(crate) fn purge_old(
        &mut self,
        now: Timestamp,
        rules: &Rules,
    ) -> Result<PurgeReport, HistoryError> {
        todo!("card SW")
    }

    /// Writes hourly statistics for hours before Lar's own first reading (D40).
    pub(crate) fn import_hourly_rows(
        &mut self,
        key: &SeriesKey,
        rows: &[Stat],
    ) -> Result<ImportReport, HistoryError> {
        todo!("card SW")
    }
}
