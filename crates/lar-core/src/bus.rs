//! The event bus.
//!
//! A thin wrapper over a [`tokio::sync::broadcast`] channel. A subscriber that
//! falls more than [`Bus::CAPACITY`] events behind loses the oldest ones and its
//! next `recv()` returns `Err(RecvError::Lagged(n))`. When that happens the
//! subscriber must resync from [`StateReader::all`](crate::StateReader::all)
//! rather than assume it saw every change.

use lar_plugin_api::Event;
use tokio::sync::broadcast;

/// Broadcast channel for [`Event`]s.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Bus {
    /// How many events a slow subscriber may fall behind before it sees `Lagged`.
    pub const CAPACITY: usize = 1024;

    /// A bus with no subscribers.
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(Self::CAPACITY);
        Self { tx }
    }

    /// Publishes an event; having no receivers is fine.
    pub fn send(&self, event: Event) {
        // The only error is "no receivers", which is not a problem.
        let _ = self.tx.send(event);
    }

    /// A new receiver of every later event.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}
