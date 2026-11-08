//! The writer thread: all store I/O happens on one named OS thread, fed by a channel.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lar_plugin_api::State;
use tokio::sync::oneshot;
use tracing::error;

use crate::{Store, StoreError};

enum Msg {
    PutState(Arc<State>),
    PutKv(String, Vec<u8>),
    GetKv(String, oneshot::Sender<Result<Option<Vec<u8>>, StoreError>>),
    Close(oneshot::Sender<()>),
}

/// Owns the writer thread. Writes queue in order and never block the caller.
///
/// Dropping the handle without calling [`close`](Self::close) is safe: the channel closes,
/// the thread drains what is already queued and then exits. `close` just lets the caller
/// wait for that to finish.
pub struct StoreHandle {
    tx: Sender<Msg>,
    errors: Arc<AtomicU64>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl StoreHandle {
    /// Starts the writer thread around `store`.
    ///
    /// # Panics
    /// If the operating system cannot start a thread.
    pub fn spawn(store: Box<dyn Store>) -> Self {
        let (tx, rx) = channel::<Msg>();
        let errors = Arc::new(AtomicU64::new(0));
        let thread_errors = Arc::clone(&errors);
        let thread = std::thread::Builder::new()
            .name("lar-store".into())
            .spawn(move || {
                let mut store = store;
                let fail = |what: &str, e: StoreError| {
                    error!("store: {what} failed: {e}");
                    thread_errors.fetch_add(1, Ordering::Relaxed);
                };
                // Ends when every sender is gone (after draining) or on `Close`.
                while let Ok(msg) = rx.recv() {
                    match msg {
                        Msg::PutState(state) => {
                            if let Err(e) = store.put_state(&state) {
                                fail(&format!("put_state({})", state.entity_id), e);
                            }
                        }
                        Msg::PutKv(key, value) => {
                            if let Err(e) = store.put_kv(&key, &value) {
                                fail(&format!("put_kv({key})"), e);
                            }
                        }
                        Msg::GetKv(key, reply) => {
                            let _ = reply.send(store.get_kv(&key));
                        }
                        Msg::Close(reply) => {
                            drop(store);
                            let _ = reply.send(());
                            return;
                        }
                    }
                }
            })
            .expect("spawn lar-store thread");
        Self {
            tx,
            errors,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// Queues a state write.
    pub fn put_state(&self, state: Arc<State>) {
        if self.tx.send(Msg::PutState(state)).is_err() {
            error!("store: put_state after the writer thread stopped");
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Queues a key/value write.
    pub fn put_kv(&self, key: String, value: Vec<u8>) {
        if self.tx.send(Msg::PutKv(key, value)).is_err() {
            error!("store: put_kv after the writer thread stopped");
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Reads a key/value pair, after every write queued before it.
    pub async fn get_kv(&self, key: String) -> Result<Option<Vec<u8>>, StoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Msg::GetKv(key, reply))
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }

    /// How many queued writes have failed so far.
    pub fn write_errors(&self) -> u64 {
        self.errors.load(Ordering::Relaxed)
    }

    /// Drains the queue, then closes the store.
    ///
    /// Takes `&self` so the handle can be shared (for example as the kv store); a second call
    /// returns [`StoreError::Closed`].
    pub async fn close(&self) -> Result<(), StoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Msg::Close(reply))
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?;
        let thread = self.thread.lock().ok().and_then(|mut t| t.take());
        if let Some(t) = thread {
            // The thread has already returned; this only reaps it.
            let _ = t.join();
        }
        Ok(())
    }
}
