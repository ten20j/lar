//! Plays a clip on several speakers at once, with retries and reconnects. Card PY writes the bodies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::audio::Clip;
use crate::session::SessionConfig;
use crate::{AirPlayError, Command, PlayEnd, PlayOptions, Target};

/// Opens a session to one speaker and plays on it. A trait so `Player` can be tested without a network.
#[async_trait]
pub trait Connector: Send + Sync + 'static {
    /// Opens a session to `target` and plays until it ends. Sends on `started` once audio flows.
    async fn play(
        &self,
        target: Target,
        clip: Clip,
        opts: PlayOptions,
        commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError>;
}

/// The real one: Session::open, then Session::play.
pub struct SessionConnector {
    /// Identity, randomness and timings for each session.
    pub cfg: SessionConfig,
}

#[async_trait]
impl Connector for SessionConnector {
    async fn play(
        &self,
        target: Target,
        clip: Clip,
        opts: PlayOptions,
        commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        let _ = (target, clip, opts, commands, started);
        todo!("card PY")
    }
}

/// Which targets started and which failed.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayReport {
    /// Names of the targets that are playing.
    pub started: Vec<String>,
    /// Names of the targets that failed, with the reason.
    pub failed: Vec<(String, AirPlayError)>,
}

/// What happens to a target while it plays.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// Audio is flowing.
    Started {
        /// The target's name.
        name: String,
    },
    /// A try failed and another follows.
    Retrying {
        /// The target's name.
        name: String,
        /// Why the try failed.
        error: AirPlayError,
        /// Which try failed, from 1.
        attempt: u32,
        /// How long until the next try.
        wait: Duration,
    },
    /// The play is over.
    Ended {
        /// The target's name.
        name: String,
        /// How it ended.
        end: Result<PlayEnd, AirPlayError>,
    },
}

/// One running play on one target.
#[allow(dead_code)] // the fields are read by the bodies of card PY
struct PlayTask {
    commands: mpsc::Sender<Command>,
    handle: tokio::task::JoinHandle<()>,
}

#[allow(dead_code)] // the fields are read by the bodies of card PY
struct Inner {
    connector: Arc<dyn Connector>,
    tasks: Mutex<HashMap<String, PlayTask>>,
    events: broadcast::Sender<PlayerEvent>,
}

/// Plays on many speakers; cheap to clone.
#[derive(Clone)]
pub struct Player {
    #[allow(dead_code)] // read by the bodies of card PY
    inner: Arc<Inner>,
}

impl Player {
    /// A player that opens sessions through `connector`.
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        let _ = connector;
        todo!("card PY")
    }

    /// Starts every target at once and returns when each has started or failed (START_TIMEOUT). D86's
    /// busy retries and reconnects; a play already running on a target is stopped first.
    pub async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport {
        let _ = (targets, clip, opts);
        todo!("card PY")
    }

    /// Stops the named targets (every one when `names` is empty); returns the names that were playing,
    /// once each has ended or STOP_TIMEOUT has passed (then its task is aborted).
    pub async fn stop(&self, names: &[String]) -> Vec<String> {
        let _ = names;
        todo!("card PY")
    }

    /// False when the target isn't playing.
    pub async fn set_volume(&self, name: &str, volume: f32) -> bool {
        let _ = (name, volume);
        todo!("card PY")
    }

    /// The names of the targets that are playing.
    pub fn playing(&self) -> Vec<String> {
        todo!("card PY")
    }

    /// A receiver of everything that happens to targets.
    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        todo!("card PY")
    }

    /// Stops everything (STOP_TIMEOUT) and refuses new plays with ShuttingDown.
    pub async fn shutdown(&self) {
        todo!("card PY")
    }
}
