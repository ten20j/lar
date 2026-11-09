//! The history thread and its handle (Phase 3 plan section 5.9, D36). Card WR fills this in.
// CARD WR: delete this line once the bodies are in.
#![allow(unused_variables, dead_code)]

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, mpsc};

use async_trait::async_trait;
use jiff::Timestamp;
use tokio::sync::oneshot;

use crate::{
    BoxFuture, Chart, ChartQuery, HistoryError, HistoryReader, HistoryStatus, HistoryStore, Op,
    PeriodQuery, PeriodState, ReadingsPage, ReadingsQuery, Rules, SeriesInfo, Sink, Stat,
    StatsQuery,
};

type Reply<T> = oneshot::Sender<Result<T, HistoryError>>;

/// What the history thread is asked to do, in order.
enum Msg {
    Append(Vec<Op>, Timestamp),
    Pack(i64),
    Purge(Timestamp),
    Series(String, Reply<Vec<SeriesInfo>>),
    Readings(ReadingsQuery, Reply<ReadingsPage>),
    Chart(ChartQuery, Reply<Chart>),
    Period(PeriodQuery, Reply<Vec<Vec<PeriodState>>>),
    Statistics(StatsQuery, Reply<Vec<(String, Vec<Stat>)>>),
    Status(Reply<HistoryStatus>),
    Close(oneshot::Sender<()>),
}

/// Owns the "lar-history" thread; implements [`Sink`] and [`HistoryReader`].
pub struct HistoryHandle {
    tx: mpsc::Sender<Msg>,
    errors: Arc<AtomicU64>,
    last_write: Arc<Mutex<Option<Timestamp>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl HistoryHandle {
    /// Starts the "lar-history" thread around `store`.
    pub fn spawn(store: Box<dyn HistoryStore>, rules: Arc<Rules>) -> Self {
        todo!("card WR")
    }

    /// How many writes have failed since start.
    pub fn write_errors(&self) -> u64 {
        todo!("card WR")
    }
}

/// Queues the work; failures are logged at error and counted.
impl Sink for HistoryHandle {
    fn append(&self, ops: Vec<Op>, now: Timestamp) {
        todo!("card WR")
    }

    fn pack(&self, before_hour: i64) {
        todo!("card WR")
    }

    fn purge(&self, now: Timestamp) {
        todo!("card WR")
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        todo!("card WR")
    }
}

/// Each method sends a message with a oneshot; after close the answer is `Closed`.
#[async_trait]
impl HistoryReader for HistoryHandle {
    async fn series(&self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        todo!("card WR")
    }

    async fn readings(&self, q: ReadingsQuery) -> Result<ReadingsPage, HistoryError> {
        todo!("card WR")
    }

    async fn chart(&self, q: ChartQuery) -> Result<Chart, HistoryError> {
        todo!("card WR")
    }

    async fn period(&self, q: PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        todo!("card WR")
    }

    async fn statistics(&self, q: StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        todo!("card WR")
    }

    async fn status(&self) -> Result<HistoryStatus, HistoryError> {
        todo!("card WR")
    }
}
