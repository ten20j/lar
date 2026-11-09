//! Lar's history (Phase 3 plan section 5.3): a recorder on the event bus, compressed raw
//! readings, 5-minute and hourly statistics, and the data behind the charts.
//!
//! Two layers (D28): the types, [`HistoryReader`], the recorder logic and the chart logic compile
//! without SQLite; the `sqlite` feature adds the store and the Home Assistant importer.
//! F0 wrote this file in full; the other cards only fill in the modules it declares.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use lar_plugin_api::{Attributes, State};

pub mod chart; // CH
pub mod codec; // CO
#[cfg(feature = "sqlite")]
pub mod ha_import; // HI
pub mod recorder; // RE
pub mod rules; // RU
#[cfg(feature = "sqlite")]
pub mod sqlite; // F0 + SW + SR
mod task; // WR
#[cfg(feature = "testing")]
pub mod testing; // F0
mod writer; // WR

pub use rules::Rules;
pub use task::{RecorderDeps, Timings, spawn};
pub use writer::HistoryHandle;

/// A boxed future, as [`Sink::close`] returns it.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How long 5-minute statistics are kept (D43).
pub const KEEP_5M: SignedDuration = SignedDuration::from_hours(240);
/// The API's cap on rows in one history answer (D38).
pub const MAX_PERIOD_ROWS: usize = 50_000;

/// `at_ms.div_euclid(3_600_000)`: the hour a reading belongs to.
pub fn hour_of(at_ms: i64) -> i64 {
    at_ms.div_euclid(3_600_000)
}

/// `at_ms.div_euclid(300_000) * 300`: the start, in epoch seconds, of the 5-minute window holding `at_ms`.
pub fn window_of(at_ms: i64) -> i64 {
    at_ms.div_euclid(300_000) * 300
}

/// Numeric or text (D31).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SeriesKind {
    /// Readings that are numbers.
    Numeric,
    /// Everything else: states recorded as text.
    Text,
}

/// One series: an entity's values of one kind in one unit (D33). `unit` is "" for text or no unit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeriesKey {
    /// The entity.
    pub entity_id: String,
    /// Numeric or text.
    pub kind: SeriesKind,
    /// The unit of measurement, "" if none.
    pub unit: String,
}

/// What the store knows about one series.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesInfo {
    /// Which series.
    pub key: SeriesKey,
    /// Earliest data of any kind, imported statistics included.
    pub first: Option<Timestamp>,
    /// Newest reading or text row.
    pub last: Option<Timestamp>,
    /// Oldest raw reading or text row still kept.
    pub raw_since: Option<Timestamp>,
    /// Any 5-minute or hourly row exists.
    pub has_stats: bool,
}

/// A recorded value.
#[derive(Clone, Debug, PartialEq)]
pub enum Recorded {
    /// A number.
    Num(f64),
    /// A text state.
    Text(String),
    /// The entity had no usable value (`unavailable`, `unknown`).
    Gap,
}

/// Statistics of one 5-minute window or one hour. `secs` is how many seconds of numeric data it covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    /// Start of the window.
    pub start: Timestamp,
    /// Time-weighted mean.
    pub mean: f64,
    /// Smallest value seen.
    pub min: f64,
    /// Largest value seen.
    pub max: f64,
    /// Seconds of numeric data covered.
    pub secs: f64,
}

/// A statistics period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    /// A UTC-aligned 5-minute window.
    FiveMinutes,
    /// A UTC-aligned hour.
    Hour,
}

/// What the recorder asks the store to save (D29, D39).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A numeric reading; `raw` is the state string, `None` a gap.
    Reading {
        /// The series.
        key: SeriesKey,
        /// Milliseconds since the epoch.
        at_ms: i64,
        /// The state string, or None for a gap.
        raw: Option<String>,
    },
    /// A text state; `state` gives the string and the attributes.
    Text {
        /// The series.
        key: SeriesKey,
        /// Milliseconds since the epoch.
        at_ms: i64,
        /// The whole state.
        state: Arc<State>,
    },
    /// One 5-minute window, possibly partial (D34).
    Stat5m {
        /// The series.
        key: SeriesKey,
        /// Window start, epoch seconds.
        start_s: i64,
        /// Time-weighted mean.
        mean: f64,
        /// Smallest value.
        min: f64,
        /// Largest value.
        max: f64,
        /// Seconds of numeric data covered.
        secs: f64,
    },
    /// The recorder missed events between these times (D39).
    Gap {
        /// Milliseconds since the epoch.
        from_ms: i64,
        /// Milliseconds since the epoch.
        to_ms: i64,
    },
}

// ---- queries ----

/// Which page of readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The newest rows in range.
    Newest,
    /// Rows older than this time.
    Before(Timestamp),
    /// Rows newer than this time.
    After(Timestamp),
}

/// A request for the readings table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingsQuery {
    /// The entity.
    pub entity_id: String,
    /// Start of the range (inclusive).
    pub start: Timestamp,
    /// End of the range (exclusive).
    pub end: Timestamp,
    /// Which page.
    pub page: Page,
    /// Rows per page.
    pub limit: usize,
}

/// One row of the readings table (main plan §4.3, "Individual readings").
#[derive(Clone, Debug, PartialEq)]
pub struct ReadingRow {
    /// When the value was recorded.
    pub at: Timestamp,
    /// The value; for an hourly row, `Num(mean)`.
    pub value: Recorded,
    /// The unit, "" if none.
    pub unit: String,
    /// Text rows: when the next change came; None while current.
    pub until: Option<Timestamp>,
    /// Set when the raw readings for this hour are gone.
    pub hourly: Option<Stat>,
}

/// Newest first. `earlier`/`later`: whether rows exist beyond this page inside the range.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadingsPage {
    /// The rows, newest first.
    pub rows: Vec<ReadingRow>,
    /// Rows exist before this page.
    pub earlier: bool,
    /// Rows exist after this page.
    pub later: bool,
}

/// A request for chart data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartQuery {
    /// The entity.
    pub entity_id: String,
    /// Start of the range.
    pub start: Timestamp,
    /// End of the range.
    pub end: Timestamp,
    /// The current time (a range may reach past it).
    pub now: Timestamp,
    /// The chart's width in units (800).
    pub width: u32,
}

/// A min–max column of the raw chart (D37).
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    /// Start of the bucket.
    pub start: Timestamp,
    /// End of the bucket.
    pub end: Timestamp,
    /// First number in it (or carried in).
    pub first: f64,
    /// Last number in it.
    pub last: f64,
    /// Smallest number.
    pub min: f64,
    /// Largest number.
    pub max: f64,
    /// The value at the bucket's end is a gap.
    pub gap_after: bool,
}

/// One stretch of a text timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// When the state began.
    pub start: Timestamp,
    /// When it ended.
    pub end: Timestamp,
    /// The state.
    pub state: String,
}

/// What a chart draws.
#[derive(Clone, Debug, PartialEq)]
pub enum ChartData {
    /// Nothing recorded in range.
    Empty,
    /// Every reading in range, the one in effect at `start` first (stamped `start`). None = gap.
    Points {
        /// The unit.
        unit: String,
        /// Time and value.
        points: Vec<(Timestamp, Option<f64>)>,
    },
    /// One min–max column per unit of width.
    Buckets {
        /// The unit.
        unit: String,
        /// The columns.
        buckets: Vec<Bucket>,
    },
    /// Hourly mean with a min–max band.
    Hourly {
        /// The unit.
        unit: String,
        /// The hours.
        hours: Vec<Stat>,
    },
    /// A text state's timeline.
    Timeline {
        /// The segments, oldest first.
        segments: Vec<Segment>,
    },
}

/// `note` says, for example, "Earlier readings were in °C; they are in the table."
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    /// What to draw.
    pub data: ChartData,
    /// A sentence to show under the chart.
    pub note: Option<String>,
}

/// A request for HA-shaped history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeriodQuery {
    /// The entities, in the order asked.
    pub entity_ids: Vec<String>,
    /// Start of the range.
    pub start: Timestamp,
    /// End of the range.
    pub end: Timestamp,
}

/// One HA state object. The API decides what `minimal_response` and `no_attributes` leave out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeriodState {
    /// The entity.
    pub entity_id: String,
    /// The state string.
    pub state: String,
    /// The attributes.
    pub attributes: Attributes,
    /// When it changed.
    pub last_changed: Timestamp,
}

/// A request for statistics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsQuery {
    /// The entities.
    pub entity_ids: Vec<String>,
    /// 5-minute or hourly.
    pub period: Period,
    /// Start of the range (inclusive).
    pub start: Timestamp,
    /// End of the range (exclusive).
    pub end: Timestamp,
}

/// What the status page and `/api/lar/history/status` show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryStatus {
    /// The database file.
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
    /// The write-ahead log's size.
    pub wal_bytes: u64,
    /// How many series exist.
    pub series: u64,
    /// Bytes; None until two days are logged.
    pub growth_per_day: Option<i64>,
    /// The newest 10 gaps.
    pub gaps: Vec<(Timestamp, Timestamp)>,
    /// Failed writes since start; filled by `HistoryHandle`.
    pub write_errors: u64,
    /// The last successful write; filled by `HistoryHandle`.
    pub last_write: Option<Timestamp>,
}

/// What a pack did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackReport {
    /// Blocks written.
    pub blocks: usize,
    /// Readings packed.
    pub readings: usize,
    /// Statistics rows written.
    pub stat_rows: usize,
    /// Distinct hours touched.
    pub hours: usize,
}

/// What a purge deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurgeReport {
    /// Raw blocks.
    pub blocks: usize,
    /// Text rows.
    pub text_rows: usize,
    /// Statistics rows.
    pub stat_rows: usize,
}

/// What an import did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    /// Hours written.
    pub imported: usize,
    /// Hours skipped because Lar already has data for them.
    pub skipped: usize,
}

/// Why a history call failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    /// There is no such thing.
    #[error("{0}")]
    NotFound(String),
    /// The query is wrong.
    #[error("{0}")]
    BadQuery(String),
    /// The answer would be too big.
    #[error("{0}")]
    TooLarge(String),
    /// The store failed.
    #[error("history store error: {0}")]
    Backend(String),
    /// The file is not a history database Lar understands.
    #[error("history store is corrupt: {0}")]
    Corrupt(String),
    /// The history thread has shut down.
    #[error("history is closed")]
    Closed,
}

/// What the API and UI read (D28). `HistoryHandle` implements it; `FakeHistory` too.
#[async_trait]
pub trait HistoryReader: Send + Sync + 'static {
    /// An entity's series, oldest first.
    async fn series(&self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError>;
    /// A page of the readings table.
    async fn readings(&self, q: ReadingsQuery) -> Result<ReadingsPage, HistoryError>;
    /// Chart data for the entity's newest series.
    async fn chart(&self, q: ChartQuery) -> Result<Chart, HistoryError>;
    /// HA-shaped history.
    async fn period(&self, q: PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError>;
    /// 5-minute or hourly statistics.
    async fn statistics(&self, q: StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError>;
    /// The store's size, growth and gaps.
    async fn status(&self) -> Result<HistoryStatus, HistoryError>;
}

/// Where the recorder task sends its work (D36). `HistoryHandle` implements it; WR's tests use a recording fake.
pub trait Sink: Send + Sync + 'static {
    /// Saves these operations in one transaction.
    fn append(&self, ops: Vec<Op>, now: Timestamp);
    /// Packs every hour before `before_hour`.
    fn pack(&self, before_hour: i64);
    /// Deletes what retention says is old.
    fn purge(&self, now: Timestamp);
    /// Drains, then closes; idempotent.
    fn close(&self) -> BoxFuture<'_, ()>;
}

/// Synchronous on purpose: it only runs on the history thread (D36).
pub trait HistoryStore: Send + 'static {
    /// Saves these operations in one transaction.
    fn append(&mut self, ops: &[Op]) -> Result<(), HistoryError>;
    /// Packs every hour before `before_hour`.
    fn pack(&mut self, before_hour: i64) -> Result<PackReport, HistoryError>;
    /// Deletes what retention says is old.
    fn purge(&mut self, now: Timestamp, rules: &Rules) -> Result<PurgeReport, HistoryError>;
    /// Writes imported hourly statistics for hours Lar has no data for.
    fn import_hourly(
        &mut self,
        key: &SeriesKey,
        rows: &[Stat],
    ) -> Result<ImportReport, HistoryError>;
    /// An entity's series, oldest first.
    fn series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError>;
    /// A page of the readings table.
    fn readings(&mut self, q: &ReadingsQuery) -> Result<ReadingsPage, HistoryError>;
    /// Chart data for the entity's newest series.
    fn chart(&mut self, q: &ChartQuery) -> Result<Chart, HistoryError>;
    /// HA-shaped history.
    fn period(&mut self, q: &PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError>;
    /// 5-minute or hourly statistics.
    fn statistics(&mut self, q: &StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError>;
    /// Sizes, growth and gaps; `write_errors` and `last_write` are left 0/None.
    fn status(&mut self) -> Result<HistoryStatus, HistoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_and_windows() {
        assert_eq!(hour_of(-1), -1);
        assert_eq!(hour_of(3_599_999), 0);
        assert_eq!(hour_of(3_600_000), 1);
        assert_eq!(window_of(299_999), 0);
        assert_eq!(window_of(300_000), 300);
        assert_eq!(window_of(-1), -300);
    }

    #[test]
    fn keep_5m_is_ten_days() {
        assert_eq!(KEEP_5M, SignedDuration::from_secs(10 * 86_400));
    }

    #[test]
    fn error_texts() {
        assert_eq!(
            HistoryError::NotFound("No such entity.".into()).to_string(),
            "No such entity."
        );
        assert_eq!(HistoryError::BadQuery("bad".into()).to_string(), "bad");
        assert_eq!(HistoryError::TooLarge("big".into()).to_string(), "big");
        assert_eq!(
            HistoryError::Backend("disk full".into()).to_string(),
            "history store error: disk full"
        );
        assert_eq!(
            HistoryError::Corrupt("unsupported schema version 7".into()).to_string(),
            "history store is corrupt: unsupported schema version 7"
        );
        assert_eq!(HistoryError::Closed.to_string(), "history is closed");
    }
}
