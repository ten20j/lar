//! The recorder task: all of history's timing in one place (Phase 3 plan section 5.9, D36).
//! Card WR fills in `spawn`.
// CARD WR: delete this line once the bodies are in.
#![allow(unused_variables)]

use std::sync::Arc;
use std::time::Duration;

use lar_core::{Bus, Clock, StateReader};
use tokio_util::sync::CancellationToken;

use crate::{Rules, Sink};

/// How often the task does each thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings {
    /// Write the buffer this often (`history.flush_interval`).
    pub flush_every: Duration,
    /// Pack an hour this long after it ends.
    pub pack_grace: Duration,
    /// First pack and purge this long after start.
    pub first_maintenance: Duration,
    /// Purge this often after that.
    pub purge_every: Duration,
}

/// 30 s, 60 s, 60 s, 24 h.
impl Default for Timings {
    fn default() -> Self {
        Self {
            flush_every: Duration::from_secs(30),
            pack_grace: Duration::from_secs(60),
            first_maintenance: Duration::from_secs(60),
            purge_every: Duration::from_secs(24 * 3600),
        }
    }
}

/// Everything the recorder task needs.
pub struct RecorderDeps {
    /// The event bus to subscribe to.
    pub bus: Bus,
    /// Current states, for the start and for resyncs.
    pub states: Arc<dyn StateReader>,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// Where the work goes.
    pub sink: Arc<dyn Sink>,
    /// The recording rules.
    pub rules: Arc<Rules>,
    /// The intervals.
    pub timings: Timings,
    /// Stops the task.
    pub cancel: CancellationToken,
}

/// Subscribes to the bus before returning (call it before plugins start), then runs until `cancel`.
pub fn spawn(deps: RecorderDeps) -> tokio::task::JoinHandle<()> {
    todo!("card WR")
}
