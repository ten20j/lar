//! The event bus. Stub: card A1 implements it.

use lar_plugin_api::Event;
use tokio::sync::broadcast;

/// Broadcast channel for [`Event`]s.
#[derive(Clone)]
pub struct Bus {
    _private: (),
}

impl Bus {
    /// How many events a slow subscriber may fall behind before it sees `Lagged`.
    pub const CAPACITY: usize = 1024;

    /// A bus with no subscribers.
    pub fn new() -> Self {
        todo!("card A1")
    }

    /// Publishes an event; having no receivers is fine.
    pub fn send(&self, _event: Event) {
        todo!("card A1")
    }

    /// A new receiver of every later event.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        todo!("card A1")
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}
