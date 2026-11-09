//! Tests of the history thread with a recording fake store (Phase 3 plan, card WR).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lar_history::{
    Chart, ChartData, ChartQuery, HistoryError, HistoryHandle, HistoryReader, HistoryStatus,
    HistoryStore, ImportReport, Op, PackReport, Page, PeriodQuery, PeriodState, PurgeReport,
    ReadingsPage, ReadingsQuery, Rules, SeriesInfo, SeriesKey, Sink, Stat, StatsQuery,
};

fn t(s: i64) -> Timestamp {
    Timestamp::from_second(s).unwrap()
}

/// A gap with this `from_ms` makes the fake's `append` fail.
const POISON: i64 = -1;

#[derive(Default)]
struct Shared {
    log: Mutex<Vec<String>>,
    dropped: AtomicBool,
}

struct FakeStore {
    shared: Arc<Shared>,
    appends: u64,
}

impl FakeStore {
    fn note(&self, s: impl Into<String>) {
        self.shared.log.lock().unwrap().push(s.into());
    }
}

impl Drop for FakeStore {
    fn drop(&mut self) {
        self.shared.dropped.store(true, Ordering::SeqCst);
    }
}

impl HistoryStore for FakeStore {
    fn append(&mut self, ops: &[Op]) -> Result<(), HistoryError> {
        self.note(format!("append {}", ops.len()));
        if ops
            .iter()
            .any(|o| matches!(o, Op::Gap { from_ms, .. } if *from_ms == POISON))
        {
            return Err(HistoryError::Backend("boom".into()));
        }
        self.appends += 1;
        Ok(())
    }
    fn pack(&mut self, before_hour: i64) -> Result<PackReport, HistoryError> {
        self.note(format!("pack {before_hour}"));
        Ok(PackReport {
            blocks: 0,
            readings: 0,
            stat_rows: 0,
            hours: 0,
        })
    }
    fn purge(&mut self, now: Timestamp, _rules: &Rules) -> Result<PurgeReport, HistoryError> {
        self.note(format!("purge {}", now.as_second()));
        Ok(PurgeReport {
            blocks: 0,
            text_rows: 0,
            stat_rows: 0,
        })
    }
    fn import_hourly(&mut self, _: &SeriesKey, _: &[Stat]) -> Result<ImportReport, HistoryError> {
        Ok(ImportReport {
            imported: 0,
            skipped: 0,
        })
    }
    fn series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        self.note(format!("series {entity_id}"));
        Ok(Vec::new())
    }
    fn readings(&mut self, _: &ReadingsQuery) -> Result<ReadingsPage, HistoryError> {
        self.note("readings");
        Ok(ReadingsPage {
            rows: Vec::new(),
            earlier: false,
            later: false,
        })
    }
    fn chart(&mut self, _: &ChartQuery) -> Result<Chart, HistoryError> {
        self.note("chart");
        Ok(Chart {
            data: ChartData::Empty,
            note: None,
        })
    }
    fn period(&mut self, _: &PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        self.note("period");
        Ok(Vec::new())
    }
    fn statistics(&mut self, _: &StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        self.note("statistics");
        Ok(Vec::new())
    }
    fn status(&mut self) -> Result<HistoryStatus, HistoryError> {
        self.note("status");
        Ok(HistoryStatus {
            path: PathBuf::from("fake.db"),
            bytes: 0,
            wal_bytes: 0,
            // How many appends have succeeded, so a test can see what a query saw.
            series: self.appends,
            growth_per_day: None,
            gaps: Vec::new(),
            write_errors: 0,
            last_write: None,
        })
    }
}

fn handle() -> (HistoryHandle, Arc<Shared>) {
    let shared = Arc::new(Shared::default());
    let store = FakeStore {
        shared: Arc::clone(&shared),
        appends: 0,
    };
    (
        HistoryHandle::spawn(Box::new(store), Arc::new(Rules::default())),
        shared,
    )
}

fn gap(from_ms: i64) -> Vec<Op> {
    vec![Op::Gap { from_ms, to_ms: 5 }]
}

fn log(shared: &Shared) -> Vec<String> {
    shared.log.lock().unwrap().clone()
}

fn rq() -> ReadingsQuery {
    ReadingsQuery {
        entity_id: "sensor.a".into(),
        start: t(0),
        end: t(10),
        page: Page::Newest,
        limit: 10,
    }
}

#[tokio::test]
async fn calls_arrive_in_order() {
    let (h, shared) = handle();
    h.append(gap(1), t(1));
    h.pack(7);
    h.purge(t(9));
    h.append(gap(2), t(2));
    h.series("sensor.a").await.unwrap();
    assert_eq!(
        log(&shared),
        [
            "append 1",
            "pack 7",
            "purge 9",
            "append 1",
            "series sensor.a"
        ]
    );
    h.close().await;
}

#[tokio::test]
async fn a_failing_append_is_counted_and_the_next_still_runs() {
    let (h, _shared) = handle();
    h.append(gap(POISON), t(1));
    h.append(gap(2), t(2));
    let status = h.status().await.unwrap();
    assert_eq!(status.series, 1, "the second append ran");
    assert_eq!(status.write_errors, 1);
    assert_eq!(h.write_errors(), 1);
    assert_eq!(
        status.last_write,
        Some(t(2)),
        "only a success sets last_write"
    );
    h.close().await;
}

#[tokio::test]
async fn queries_see_every_append_queued_before_them() {
    let (h, _shared) = handle();
    for i in 0..50 {
        h.append(gap(i), t(i));
    }
    assert_eq!(h.status().await.unwrap().series, 50);
    h.readings(rq()).await.unwrap();
    h.close().await;
}

#[tokio::test]
async fn every_query_kind_reaches_the_store() {
    let (h, shared) = handle();
    h.series("sensor.a").await.unwrap();
    h.readings(rq()).await.unwrap();
    h.chart(ChartQuery {
        entity_id: "sensor.a".into(),
        start: t(0),
        end: t(1),
        now: t(1),
        width: 100,
    })
    .await
    .unwrap();
    h.period(PeriodQuery {
        entity_ids: vec![],
        start: t(0),
        end: t(1),
    })
    .await
    .unwrap();
    h.statistics(StatsQuery {
        entity_ids: vec![],
        period: lar_history::Period::Hour,
        start: t(0),
        end: t(1),
    })
    .await
    .unwrap();
    assert_eq!(
        log(&shared),
        [
            "series sensor.a",
            "readings",
            "chart",
            "period",
            "statistics"
        ]
    );
    h.close().await;
}

#[tokio::test]
async fn close_drains_then_later_calls_get_closed() {
    let (h, shared) = handle();
    h.append(gap(1), t(1));
    h.pack(3);
    h.close().await;
    assert_eq!(log(&shared), ["append 1", "pack 3"]);
    assert!(
        shared.dropped.load(Ordering::SeqCst),
        "the store is dropped"
    );
    assert_eq!(h.series("x").await, Err(HistoryError::Closed));
    assert_eq!(h.status().await, Err(HistoryError::Closed));
    // Idempotent.
    h.close().await;
    // A write after close is counted, not lost silently.
    h.append(gap(2), t(2));
    assert_eq!(h.write_errors(), 1);
}

#[test]
fn dropping_the_handle_drains_and_the_thread_exits() {
    let (h, shared) = handle();
    h.append(gap(1), t(1));
    h.append(gap(2), t(2));
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !shared.dropped.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the thread never exited");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(log(&shared), ["append 1", "append 1"]);
}
