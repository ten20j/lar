//! A scripted [`Stick`] for tests of the plugin (card PL) and of anything else that needs one.
//! It never opens a port.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use lar_zwave::{ControllerInfo, Error, Event, HomeId, NodeId, NodeInfo, NodeStats};
use tokio::sync::mpsc;

use crate::{Control, Opened, Stick};

#[derive(Default)]
struct State {
    script: VecDeque<Result<Opened, Error>>,
    opens: usize,
    closed: usize,
    soft_resets: usize,
    stats: Vec<NodeStats>,
}

/// A [`Stick`] that answers each `open` from a script, in order. An `open` with nothing left in
/// the script fails with `Error::Open`.
#[derive(Clone, Default)]
pub struct FakeStick {
    state: Arc<Mutex<State>>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // A test that panicked while holding the lock must not hide its own failure.
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeStick {
    /// A stick with an empty script.
    pub fn new() -> Self {
        Self::default()
    }

    /// A [`ControllerInfo`] for tests: home id `0xABCD1234`, own node 1, and these node ids.
    pub fn sample_info(nodes: &[NodeId]) -> ControllerInfo {
        ControllerInfo {
            home_id: HomeId(0xABCD_1234),
            own_node: 1,
            library: "Z-Wave 7.21".into(),
            chip: (7, 0),
            manufacturer_id: 0x0115,
            product_type: 0x0400,
            product_id: 0x0610,
            rf_region: Some(1),
            nodes: nodes
                .iter()
                .map(|&id| NodeInfo {
                    id,
                    listening: false,
                    frequent_listening: false,
                    generic: 0x07,
                    specific: 0x01,
                })
                .collect(),
        }
    }

    /// The next `open` succeeds with this info. Returns the sender the test uses to deliver
    /// events; dropping it ends the event stream, as if the stick were unplugged.
    pub fn push_open(&self, info: ControllerInfo) -> mpsc::Sender<Event> {
        let (tx, events) = mpsc::channel(64);
        let control = Arc::new(FakeControl {
            state: self.state.clone(),
        });
        lock(&self.state).script.push_back(Ok(Opened {
            info,
            events,
            control,
        }));
        tx
    }

    /// The next `open` fails with this error.
    pub fn push_open_error(&self, error: Error) {
        lock(&self.state).script.push_back(Err(error));
    }

    /// What `stats()` answers from now on.
    pub fn set_stats(&self, stats: Vec<NodeStats>) {
        lock(&self.state).stats = stats;
    }

    /// How many times `open` was called.
    pub fn opens(&self) -> usize {
        lock(&self.state).opens
    }

    /// How many times `soft_reset` was called on an opened stick.
    pub fn soft_resets(&self) -> usize {
        lock(&self.state).soft_resets
    }

    /// How many times `close` was called on an opened stick.
    pub fn closed(&self) -> usize {
        lock(&self.state).closed
    }
}

#[async_trait]
impl Stick for FakeStick {
    async fn open(&self) -> Result<Opened, Error> {
        let mut s = lock(&self.state);
        s.opens += 1;
        s.script.pop_front().unwrap_or_else(|| {
            Err(Error::Open {
                path: "fake".into(),
                reason: "nothing left in the script".into(),
            })
        })
    }
}

/// The [`Control`] half of an opened [`FakeStick`].
struct FakeControl {
    state: Arc<Mutex<State>>,
}

#[async_trait]
impl Control for FakeControl {
    async fn stats(&self) -> Vec<NodeStats> {
        lock(&self.state).stats.clone()
    }

    async fn soft_reset(&self) -> Result<(), Error> {
        lock(&self.state).soft_resets += 1;
        Ok(())
    }

    async fn close(&self) {
        lock(&self.state).closed += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scripted_results_come_back_in_order_and_opens_counts() {
        let stick = FakeStick::new();
        stick.push_open_error(Error::Busy("/dev/x".into()));
        let tx = stick.push_open(FakeStick::sample_info(&[2, 3]));
        stick.push_open_error(Error::Closed);

        assert_eq!(stick.opens(), 0);
        assert_eq!(stick.open().await.err(), Some(Error::Busy("/dev/x".into())));
        let mut opened = stick.open().await.unwrap();
        assert_eq!(opened.info.nodes.len(), 2);
        assert_eq!(stick.open().await.err(), Some(Error::Closed));
        assert_eq!(stick.opens(), 3);
        assert!(
            matches!(stick.open().await, Err(Error::Open { .. })),
            "an empty script fails"
        );
        assert_eq!(stick.opens(), 4);

        tx.send(Event::Heard { node: 2 }).await.unwrap();
        assert_eq!(opened.events.recv().await, Some(Event::Heard { node: 2 }));
        drop(tx);
        assert_eq!(opened.events.recv().await, None);
    }

    #[tokio::test]
    async fn stats_are_canned_and_close_is_counted() {
        let stick = FakeStick::new();
        let _tx = stick.push_open(FakeStick::sample_info(&[2]));
        let stats = vec![NodeStats {
            id: 2,
            class: None,
            last_heard: None,
            frames: 5,
            decrypt_failures: 0,
            plain_dropped: 0,
            replies_failed: 0,
        }];
        stick.set_stats(stats.clone());
        let opened = stick.open().await.unwrap();
        assert_eq!(opened.control.stats().await, stats);
        assert_eq!(stick.closed(), 0);
        opened.control.close().await;
        assert_eq!(stick.closed(), 1);
    }
}
