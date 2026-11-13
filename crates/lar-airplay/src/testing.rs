//! A scripted `Connector` for tests of `Player` and of the plugin. Card PY writes the bodies.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

use crate::audio::Clip;
use crate::player::Connector;
use crate::{AirPlayError, Command, PlayEnd, PlayOptions, Target};

/// One scripted try on a target.
#[derive(Clone, Debug)]
pub enum FakeStep {
    /// The try fails before audio flows.
    FailBeforeStart(AirPlayError),
    /// The try starts, then ends as `then` says.
    Start {
        /// How the play ends.
        then: FakeEnd,
    },
}

/// How a scripted play ends.
#[derive(Clone, Debug)]
pub enum FakeEnd {
    /// After this long, with this result.
    After(Duration, Result<PlayEnd, AirPlayError>),
    /// When a Stop command arrives.
    UntilStop,
    /// Never, even on Stop (to test the stop timeout).
    IgnoreStop,
}

/// A `Connector` that follows a script per target name.
#[derive(Default)]
pub struct FakeConnector {
    #[allow(dead_code)] // read by the bodies of card PY
    steps: Mutex<HashMap<String, Vec<FakeStep>>>,
    #[allow(dead_code)] // read by the bodies of card PY
    calls: Mutex<HashMap<String, u32>>,
    #[allow(dead_code)] // read by the bodies of card PY
    received: Mutex<HashMap<String, Vec<Command>>>,
}

impl FakeConnector {
    /// A connector with no scripts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Steps are used in order; the last one repeats.
    pub fn script(&self, name: &str, steps: Vec<FakeStep>) {
        let _ = (name, steps);
        todo!("card PY")
    }

    /// How many times `play` was called for this target.
    pub fn calls(&self, name: &str) -> u32 {
        let _ = name;
        todo!("card PY")
    }

    /// The commands this target received.
    pub fn commands(&self, name: &str) -> Vec<Command> {
        let _ = name;
        todo!("card PY")
    }
}

#[async_trait]
impl Connector for FakeConnector {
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
