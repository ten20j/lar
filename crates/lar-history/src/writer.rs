//! The history thread and its handle (Phase 3 plan section 5.9, D36).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};

use async_trait::async_trait;
use jiff::Timestamp;
use tokio::sync::oneshot;
use tracing::{debug, error};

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
///
/// Dropping the handle without calling `close` is safe: the channel closes, the thread drains
/// what is already queued and exits.
pub struct HistoryHandle {
    tx: mpsc::Sender<Msg>,
    errors: Arc<AtomicU64>,
    last_write: Arc<Mutex<Option<Timestamp>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing here can leave the data half-updated, so a poisoned lock is still good.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers a query; a caller that gave up (dropped its receiver) is not an error.
fn answer<T>(reply: Reply<T>, result: Result<T, HistoryError>) {
    let _ = reply.send(result);
}

impl HistoryHandle {
    /// Starts the "lar-history" thread around `store`.
    ///
    /// # Panics
    /// If the operating system cannot start a thread.
    pub fn spawn(store: Box<dyn HistoryStore>, rules: Arc<Rules>) -> Self {
        let (tx, rx) = mpsc::channel::<Msg>();
        let errors = Arc::new(AtomicU64::new(0));
        let last_write = Arc::new(Mutex::new(None));
        let thread_errors = Arc::clone(&errors);
        let thread_last_write = Arc::clone(&last_write);
        let thread = std::thread::Builder::new()
            .name("lar-history".into())
            .spawn(move || {
                let mut store = store;
                let fail = |what: &str, e: HistoryError| {
                    error!("history: {what} failed: {e}");
                    thread_errors.fetch_add(1, Ordering::Relaxed);
                };
                // Ends when every sender is gone (after draining) or on `Close`.
                while let Ok(msg) = rx.recv() {
                    match msg {
                        Msg::Append(ops, now) => match store.append(&ops) {
                            Ok(()) => *lock(&thread_last_write) = Some(now),
                            Err(e) => fail("append", e),
                        },
                        Msg::Pack(before_hour) => match store.pack(before_hour) {
                            Ok(r) => debug!(
                                "history: packed {} blocks, {} readings",
                                r.blocks, r.readings
                            ),
                            Err(e) => fail("pack", e),
                        },
                        Msg::Purge(now) => match store.purge(now, &rules) {
                            Ok(r) => debug!(
                                "history: purged {} blocks, {} text rows, {} stat rows",
                                r.blocks, r.text_rows, r.stat_rows
                            ),
                            Err(e) => fail("purge", e),
                        },
                        Msg::Series(id, reply) => answer(reply, store.series(&id)),
                        Msg::Readings(q, reply) => answer(reply, store.readings(&q)),
                        Msg::Chart(q, reply) => answer(reply, store.chart(&q)),
                        Msg::Period(q, reply) => answer(reply, store.period(&q)),
                        Msg::Statistics(q, reply) => answer(reply, store.statistics(&q)),
                        Msg::Status(reply) => answer(reply, store.status()),
                        Msg::Close(reply) => {
                            drop(store);
                            let _ = reply.send(());
                            return;
                        }
                    }
                }
            })
            .expect("spawn lar-history thread");
        Self {
            tx,
            errors,
            last_write,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// How many writes have failed since start.
    pub fn write_errors(&self) -> u64 {
        self.errors.load(Ordering::Relaxed)
    }

    /// Queues a write; a stopped thread counts as a failed write.
    fn queue(&self, what: &str, msg: Msg) {
        if self.tx.send(msg).is_err() {
            error!("history: {what} after the history thread stopped");
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Sends a query and waits for its answer.
    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Msg) -> Result<T, HistoryError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(make(reply))
            .map_err(|_| HistoryError::Closed)?;
        rx.await.map_err(|_| HistoryError::Closed)?
    }
}

/// Queues the work; failures are logged at error and counted.
impl Sink for HistoryHandle {
    fn append(&self, ops: Vec<Op>, now: Timestamp) {
        self.queue("append", Msg::Append(ops, now));
    }

    fn pack(&self, before_hour: i64) {
        self.queue("pack", Msg::Pack(before_hour));
    }

    fn purge(&self, now: Timestamp) {
        self.queue("purge", Msg::Purge(now));
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            if self.tx.send(Msg::Close(reply)).is_err() {
                return;
            }
            let _ = rx.await;
            let thread = lock(&self.thread).take();
            if let Some(t) = thread {
                // The thread has already returned; this only reaps it.
                let _ = t.join();
            }
        })
    }
}

/// Each method sends a message with a oneshot; after close the answer is `Closed`.
#[async_trait]
impl HistoryReader for HistoryHandle {
    async fn series(&self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        let id = entity_id.to_string();
        self.ask(|r| Msg::Series(id, r)).await
    }

    async fn readings(&self, q: ReadingsQuery) -> Result<ReadingsPage, HistoryError> {
        self.ask(|r| Msg::Readings(q, r)).await
    }

    async fn chart(&self, q: ChartQuery) -> Result<Chart, HistoryError> {
        self.ask(|r| Msg::Chart(q, r)).await
    }

    async fn period(&self, q: PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        self.ask(|r| Msg::Period(q, r)).await
    }

    async fn statistics(&self, q: StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        self.ask(|r| Msg::Statistics(q, r)).await
    }

    async fn status(&self) -> Result<HistoryStatus, HistoryError> {
        let mut status = self.ask(Msg::Status).await?;
        status.write_errors = self.write_errors();
        status.last_write = *lock(&self.last_write);
        Ok(status)
    }
}
