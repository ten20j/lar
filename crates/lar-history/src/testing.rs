//! [`FakeHistory`]: a [`HistoryReader`] with scripted answers, for tests of the API, the UI and
//! the command line (behind the `testing` feature).
//!
//! One answer per method, returned for every call. Unscripted methods return empty results.
//! Every call is recorded.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;

use crate::{
    Chart, ChartData, ChartQuery, HistoryError, HistoryReader, HistoryStatus, PeriodQuery,
    PeriodState, ReadingsPage, ReadingsQuery, SeriesInfo, Stat, StatsQuery,
};

/// One recorded call, with its argument.
#[derive(Clone, Debug, PartialEq)]
pub enum FakeQuery {
    /// `series(entity_id)`.
    Series(String),
    /// `readings(q)`.
    Readings(ReadingsQuery),
    /// `chart(q)`.
    Chart(ChartQuery),
    /// `period(q)`.
    Period(PeriodQuery),
    /// `statistics(q)`.
    Statistics(StatsQuery),
    /// `status()`.
    Status,
}

#[derive(Default)]
struct Inner {
    series: Vec<SeriesInfo>,
    readings: Option<ReadingsPage>,
    chart: Option<Chart>,
    period: Vec<Vec<PeriodState>>,
    statistics: Vec<(String, Vec<Stat>)>,
    status: Option<HistoryStatus>,
    error: Option<HistoryError>,
    queries: Vec<FakeQuery>,
}

/// A [`HistoryReader`] that answers from a script.
#[derive(Default)]
pub struct FakeHistory {
    inner: Mutex<Inner>,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    // A panicking test must not hide the real failure behind a poisoned lock.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeHistory {
    /// A fake with nothing scripted.
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer of `series`.
    pub fn set_series(&self, series: Vec<SeriesInfo>) {
        lock(&self.inner).series = series;
    }

    /// The answer of `readings`.
    pub fn set_readings(&self, page: ReadingsPage) {
        lock(&self.inner).readings = Some(page);
    }

    /// The answer of `chart`.
    pub fn set_chart(&self, chart: Chart) {
        lock(&self.inner).chart = Some(chart);
    }

    /// The answer of `period`.
    pub fn set_period(&self, period: Vec<Vec<PeriodState>>) {
        lock(&self.inner).period = period;
    }

    /// The answer of `statistics`.
    pub fn set_statistics(&self, statistics: Vec<(String, Vec<Stat>)>) {
        lock(&self.inner).statistics = statistics;
    }

    /// The answer of `status`.
    pub fn set_status(&self, status: HistoryStatus) {
        lock(&self.inner).status = Some(status);
    }

    /// Makes every method fail with this error (for tests of error pages); `None` clears it.
    pub fn set_error(&self, error: Option<HistoryError>) {
        lock(&self.inner).error = error;
    }

    /// Every call so far, in order.
    pub fn queries(&self) -> Vec<FakeQuery> {
        lock(&self.inner).queries.clone()
    }

    /// Records the call, then returns the scripted error if there is one.
    fn enter(&self, q: FakeQuery) -> Result<MutexGuard<'_, Inner>, HistoryError> {
        let mut inner = lock(&self.inner);
        inner.queries.push(q);
        match &inner.error {
            Some(e) => Err(e.clone()),
            None => Ok(inner),
        }
    }
}

fn zero_status() -> HistoryStatus {
    HistoryStatus {
        path: PathBuf::new(),
        bytes: 0,
        wal_bytes: 0,
        series: 0,
        growth_per_day: None,
        gaps: Vec::new(),
        write_errors: 0,
        last_write: None,
    }
}

#[async_trait]
impl HistoryReader for FakeHistory {
    async fn series(&self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        Ok(self
            .enter(FakeQuery::Series(entity_id.to_string()))?
            .series
            .clone())
    }

    async fn readings(&self, q: ReadingsQuery) -> Result<ReadingsPage, HistoryError> {
        Ok(self
            .enter(FakeQuery::Readings(q))?
            .readings
            .clone()
            .unwrap_or(ReadingsPage {
                rows: Vec::new(),
                earlier: false,
                later: false,
            }))
    }

    async fn chart(&self, q: ChartQuery) -> Result<Chart, HistoryError> {
        Ok(self
            .enter(FakeQuery::Chart(q))?
            .chart
            .clone()
            .unwrap_or(Chart {
                data: ChartData::Empty,
                note: None,
            }))
    }

    async fn period(&self, q: PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        Ok(self.enter(FakeQuery::Period(q))?.period.clone())
    }

    async fn statistics(&self, q: StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        Ok(self.enter(FakeQuery::Statistics(q))?.statistics.clone())
    }

    async fn status(&self) -> Result<HistoryStatus, HistoryError> {
        Ok(self
            .enter(FakeQuery::Status)?
            .status
            .clone()
            .unwrap_or_else(zero_status))
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::{Page, Period, SeriesKey, SeriesKind};

    fn t(s: i64) -> Timestamp {
        Timestamp::from_second(s).unwrap()
    }

    fn info() -> SeriesInfo {
        SeriesInfo {
            key: SeriesKey {
                entity_id: "sensor.a".into(),
                kind: SeriesKind::Numeric,
                unit: "%".into(),
            },
            first: Some(t(1)),
            last: Some(t(2)),
            raw_since: None,
            has_stats: true,
        }
    }

    fn rq() -> ReadingsQuery {
        ReadingsQuery {
            entity_id: "sensor.a".into(),
            start: t(0),
            end: t(10),
            page: Page::Newest,
            limit: 100,
        }
    }

    #[tokio::test]
    async fn scripted_answers_come_back_for_every_call() {
        let fake = FakeHistory::new();
        fake.set_series(vec![info()]);
        fake.set_chart(Chart {
            data: ChartData::Timeline {
                segments: Vec::new(),
            },
            note: Some("n".into()),
        });
        fake.set_statistics(vec![("sensor.a".into(), Vec::new())]);
        for _ in 0..2 {
            assert_eq!(fake.series("sensor.a").await.unwrap(), vec![info()]);
            assert_eq!(
                fake.chart(ChartQuery {
                    entity_id: "sensor.a".into(),
                    start: t(0),
                    end: t(1),
                    now: t(1),
                    width: 800,
                })
                .await
                .unwrap()
                .note
                .as_deref(),
                Some("n")
            );
            let stats = StatsQuery {
                entity_ids: vec!["sensor.a".into()],
                period: Period::Hour,
                start: t(0),
                end: t(1),
            };
            assert_eq!(fake.statistics(stats).await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn unscripted_methods_return_empty_results() {
        let fake = FakeHistory::new();
        assert!(fake.series("x").await.unwrap().is_empty());
        let page = fake.readings(rq()).await.unwrap();
        assert!(page.rows.is_empty() && !page.earlier && !page.later);
        let chart = fake
            .chart(ChartQuery {
                entity_id: "x".into(),
                start: t(0),
                end: t(1),
                now: t(1),
                width: 800,
            })
            .await
            .unwrap();
        assert_eq!(chart.data, ChartData::Empty);
        assert!(
            fake.period(PeriodQuery {
                entity_ids: vec!["x".into()],
                start: t(0),
                end: t(1),
            })
            .await
            .unwrap()
            .is_empty()
        );
        let status = fake.status().await.unwrap();
        assert_eq!(
            (status.bytes, status.series, status.write_errors),
            (0, 0, 0)
        );
    }

    #[tokio::test]
    async fn queries_are_recorded_in_order() {
        let fake = FakeHistory::new();
        fake.series("sensor.a").await.unwrap();
        fake.readings(rq()).await.unwrap();
        fake.status().await.unwrap();
        assert_eq!(
            fake.queries(),
            vec![
                FakeQuery::Series("sensor.a".into()),
                FakeQuery::Readings(rq()),
                FakeQuery::Status,
            ]
        );
    }

    #[tokio::test]
    async fn a_scripted_error_fails_every_call() {
        let fake = FakeHistory::new();
        fake.set_error(Some(HistoryError::Closed));
        assert_eq!(fake.series("x").await, Err(HistoryError::Closed));
        assert_eq!(fake.status().await, Err(HistoryError::Closed));
        assert_eq!(fake.queries().len(), 2);
    }
}
