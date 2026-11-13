//! A scripted `Connector` for tests of `Player` and of the plugin.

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
    steps: Mutex<HashMap<String, Vec<FakeStep>>>,
    calls: Mutex<HashMap<String, u32>>,
    received: Mutex<HashMap<String, Vec<Command>>>,
}

impl FakeConnector {
    /// A connector with no scripts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Steps are used in order; the last one repeats.
    pub fn script(&self, name: &str, steps: Vec<FakeStep>) {
        lock(&self.steps).insert(name.to_string(), steps);
    }

    /// How many times `play` was called for this target.
    pub fn calls(&self, name: &str) -> u32 {
        lock(&self.calls).get(name).copied().unwrap_or(0)
    }

    /// The commands this target received.
    pub fn commands(&self, name: &str) -> Vec<Command> {
        lock(&self.received).get(name).cloned().unwrap_or_default()
    }
}

#[async_trait]
impl Connector for FakeConnector {
    async fn play(
        &self,
        target: Target,
        clip: Clip,
        opts: PlayOptions,
        mut commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        let _ = (clip, opts);
        let name = target.name;
        let step = {
            let n = {
                let mut calls = lock(&self.calls);
                let n = calls.entry(name.clone()).or_insert(0);
                *n += 1;
                *n as usize
            };
            let steps = lock(&self.steps);
            // No script: start and play until stopped.
            steps
                .get(&name)
                .and_then(|s| s.get(n - 1).or(s.last()))
                .cloned()
                .unwrap_or(FakeStep::Start {
                    then: FakeEnd::UntilStop,
                })
        };
        let then = match step {
            FakeStep::FailBeforeStart(e) => return Err(e),
            FakeStep::Start { then } => then,
        };
        let _ = started.send(());
        let record = |cmd: &Command| {
            lock(&self.received)
                .entry(name.clone())
                .or_default()
                .push(cmd.clone())
        };
        match then {
            FakeEnd::After(wait, result) => {
                let sleep = tokio::time::sleep(wait);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => return result,
                        cmd = commands.recv() => match cmd {
                            Some(cmd) => {
                                record(&cmd);
                                if cmd == Command::Stop {
                                    return Ok(PlayEnd::Stopped);
                                }
                            }
                            // The player is gone; wait out the script.
                            None => {
                                sleep.await;
                                return result;
                            }
                        },
                    }
                }
            }
            FakeEnd::UntilStop => loop {
                match commands.recv().await {
                    Some(cmd) => {
                        record(&cmd);
                        if cmd == Command::Stop {
                            return Ok(PlayEnd::Stopped);
                        }
                    }
                    None => return Err(AirPlayError::Closed),
                }
            },
            FakeEnd::IgnoreStop => {
                while let Some(cmd) = commands.recv().await {
                    record(&cmd);
                }
                std::future::pending().await
            }
        }
    }
}

/// Locks a test mutex; a poisoned one is still usable.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
