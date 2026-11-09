//! Reads: series, readings, charts, periods, statistics, status (Phase 3 plan section 5.8).
//! Card SR fills this in.
// CARD SR: delete this line once the bodies are in.
#![allow(unused_variables)]

use super::SqliteHistory;
use crate::{
    Chart, ChartQuery, HistoryError, HistoryStatus, PeriodQuery, PeriodState, ReadingsPage,
    ReadingsQuery, SeriesInfo, Stat, StatsQuery,
};

impl SqliteHistory {
    /// An entity's series, oldest first.
    pub(crate) fn read_series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        todo!("card SR")
    }

    /// A page of the readings table.
    pub(crate) fn read_readings(
        &mut self,
        q: &ReadingsQuery,
    ) -> Result<ReadingsPage, HistoryError> {
        todo!("card SR")
    }

    /// Chart data for the entity's newest series.
    pub(crate) fn read_chart(&mut self, q: &ChartQuery) -> Result<Chart, HistoryError> {
        todo!("card SR")
    }

    /// HA-shaped history.
    pub(crate) fn read_period(
        &mut self,
        q: &PeriodQuery,
    ) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        todo!("card SR")
    }

    /// 5-minute or hourly statistics.
    pub(crate) fn read_statistics(
        &mut self,
        q: &StatsQuery,
    ) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        todo!("card SR")
    }

    /// File sizes, series count, growth and gaps.
    pub(crate) fn read_status(&mut self) -> Result<HistoryStatus, HistoryError> {
        todo!("card SR")
    }
}
