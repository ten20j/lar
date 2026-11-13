//! Plays a clip on several speakers at once, with retries and reconnects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::Instant;

use crate::audio::Clip;
use crate::consts::{BUSY_TRIES, RECONNECT_MAX, START_TIMEOUT, STOP_TIMEOUT};
use crate::session::{Session, SessionConfig};
use crate::{AirPlayError, Command, PlayEnd, PlayOptions, Repeat, Target};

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
        let session = Session::open(&target, &self.cfg).await?;
        session.play(clip, opts, commands, started).await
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

/// What a task reports once, when its first start succeeds or fails for good.
type StartResult = Result<(), AirPlayError>;

/// One running play on one target.
struct PlayTask {
    /// Tells a task from a newer one of the same name, so a late exit never removes the newer entry.
    generation: u64,
    commands: mpsc::Sender<Command>,
    handle: tokio::task::JoinHandle<()>,
}

struct Inner {
    connector: Arc<dyn Connector>,
    tasks: Mutex<HashMap<String, PlayTask>>,
    events: broadcast::Sender<PlayerEvent>,
    next_generation: AtomicU64,
    shutting_down: AtomicBool,
}

impl Inner {
    fn emit(&self, event: PlayerEvent) {
        // Nobody listening is normal.
        let _ = self.events.send(event);
    }

    /// Locks the task map. A poisoned lock still holds a usable map.
    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<String, PlayTask>> {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Plays on many speakers; cheap to clone.
#[derive(Clone)]
pub struct Player {
    inner: Arc<Inner>,
}

impl Player {
    /// A player that opens sessions through `connector`.
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(Inner {
                connector,
                tasks: Mutex::new(HashMap::new()),
                events,
                next_generation: AtomicU64::new(1),
                shutting_down: AtomicBool::new(false),
            }),
        }
    }

    /// Starts every target at once and returns when each has started or failed (START_TIMEOUT). D86's
    /// busy retries and reconnects; a play already running on a target is stopped first.
    pub async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport {
        let mut report = PlayReport {
            started: Vec::new(),
            failed: Vec::new(),
        };
        // The same name twice would make the second play replace the first.
        let mut seen = std::collections::HashSet::new();
        let targets: Vec<Target> = targets
            .into_iter()
            .filter(|t| seen.insert(t.name.clone()))
            .collect();
        if self.inner.shutting_down.load(Ordering::SeqCst) {
            report.failed = targets
                .into_iter()
                .map(|t| (t.name, AirPlayError::ShuttingDown))
                .collect();
            return report;
        }
        let deadline = Instant::now() + START_TIMEOUT;
        // A newer play wins over an older one (D86): the old one gets its goodbye first.
        let names: Vec<String> = targets.iter().map(|t| t.name.clone()).collect();
        let playing_now = self.playing();
        let to_stop: Vec<String> = names
            .iter()
            .filter(|n| playing_now.contains(n))
            .cloned()
            .collect();
        if !to_stop.is_empty() {
            self.stop(&to_stop).await;
        }

        // Spawn every task before waiting on any, so all targets start at the same moment.
        let mut waiting = Vec::new();
        for target in targets {
            let name = target.name.clone();
            let (first_tx, first_rx) = oneshot::channel::<StartResult>();
            let (cmd_tx, cmd_rx) = mpsc::channel(16);
            let generation = self.inner.next_generation.fetch_add(1, Ordering::SeqCst);
            {
                // The lock is held across spawn and insert, so a task that ends at once
                // can't try to remove its entry before the entry exists.
                let mut tasks = self.inner.tasks();
                if self.inner.shutting_down.load(Ordering::SeqCst) {
                    report.failed.push((name, AirPlayError::ShuttingDown));
                    continue;
                }
                let handle = tokio::spawn(run_target(
                    self.inner.clone(),
                    generation,
                    target,
                    clip.clone(),
                    opts.clone(),
                    cmd_rx,
                    first_tx,
                ));
                if let Some(old) = tasks.insert(
                    name.clone(),
                    PlayTask {
                        generation,
                        commands: cmd_tx,
                        handle,
                    },
                ) {
                    // Only a concurrent play of the same name gets here.
                    old.handle.abort();
                }
            }
            waiting.push((name, generation, first_rx));
        }

        for (name, generation, first_rx) in waiting {
            match tokio::time::timeout_at(deadline, first_rx).await {
                Ok(Ok(Ok(()))) => report.started.push(name),
                Ok(Ok(Err(e))) => report.failed.push((name, e)),
                Ok(Err(_)) => report.failed.push((name, AirPlayError::Closed)),
                Err(_) => {
                    self.give_up(&name, generation);
                    report
                        .failed
                        .push((name, AirPlayError::Timeout("start".to_string())));
                }
            }
        }
        report
    }

    /// Removes a task that didn't start in time. It gets a Stop and STOP_TIMEOUT to say goodbye
    /// to the speaker, then it is aborted.
    fn give_up(&self, name: &str, generation: u64) {
        let task = {
            let mut tasks = self.inner.tasks();
            match tasks.get(name) {
                Some(t) if t.generation == generation => tasks.remove(name),
                _ => None,
            }
        };
        if let Some(mut task) = task {
            let _ = task.commands.try_send(Command::Stop);
            tokio::spawn(async move {
                // Keep the command channel open while the goodbye runs.
                let _commands = task.commands;
                if tokio::time::timeout(STOP_TIMEOUT, &mut task.handle)
                    .await
                    .is_err()
                {
                    task.handle.abort();
                }
            });
        }
    }

    /// Stops the named targets (every one when `names` is empty); returns the names that were playing,
    /// once each has ended or STOP_TIMEOUT has passed (then its task is aborted).
    pub async fn stop(&self, names: &[String]) -> Vec<String> {
        let taken: Vec<(String, PlayTask)> = {
            let mut tasks = self.inner.tasks();
            let keys: Vec<String> = if names.is_empty() {
                tasks.keys().cloned().collect()
            } else {
                names
                    .iter()
                    .filter(|n| tasks.contains_key(*n))
                    .cloned()
                    .collect()
            };
            keys.into_iter()
                .filter_map(|k| tasks.remove(&k).map(|t| (k, t)))
                .collect()
        };
        for (_, task) in &taken {
            let _ = task.commands.try_send(Command::Stop);
        }
        // One shared deadline: the goodbyes run side by side, and the whole stop takes STOP_TIMEOUT at most.
        let deadline = Instant::now() + STOP_TIMEOUT;
        let mut stopped = Vec::new();
        for (name, mut task) in taken {
            if tokio::time::timeout_at(deadline, &mut task.handle)
                .await
                .is_err()
            {
                task.handle.abort();
                self.inner.emit(PlayerEvent::Ended {
                    name: name.clone(),
                    end: Err(AirPlayError::Timeout("stop".to_string())),
                });
            }
            stopped.push(name);
        }
        stopped.sort();
        stopped
    }

    /// False when the target isn't playing.
    pub async fn set_volume(&self, name: &str, volume: f32) -> bool {
        let sender = self.inner.tasks().get(name).map(|t| t.commands.clone());
        match sender {
            Some(tx) => tx.send(Command::SetVolume(volume)).await.is_ok(),
            None => false,
        }
    }

    /// The names of the targets that are playing.
    pub fn playing(&self) -> Vec<String> {
        let mut names: Vec<String> = self.inner.tasks().keys().cloned().collect();
        names.sort();
        names
    }

    /// A receiver of everything that happens to targets.
    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.inner.events.subscribe()
    }

    /// Stops everything (STOP_TIMEOUT) and refuses new plays with ShuttingDown.
    pub async fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        self.stop(&[]).await;
    }
}

/// How long a session must have played before a later drop starts the reconnect wait over (D86).
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// The wait between tries of a busy speaker (D86).
const BUSY_WAIT: Duration = Duration::from_secs(1);

enum Waited {
    Elapsed,
    Stopped,
    TimedOut,
}

/// Waits `dur` between two tries, still obeying Stop, SetVolume and the play's deadline.
async fn wait_between_tries(
    dur: Duration,
    outer: &mut mpsc::Receiver<Command>,
    opts: &mut PlayOptions,
    deadline: Option<Instant>,
) -> Waited {
    let until = Instant::now() + dur;
    let limit = deadline.unwrap_or(until);
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(until) => return Waited::Elapsed,
            _ = tokio::time::sleep_until(limit), if deadline.is_some() => return Waited::TimedOut,
            cmd = outer.recv() => match cmd {
                // Kept for the next try.
                Some(Command::SetVolume(v)) => opts.volume = Some(v),
                Some(Command::Stop) | None => return Waited::Stopped,
            },
        }
    }
}

/// The life of one target's play: tries, busy retries, reconnects and the end (D86).
async fn run_target(
    inner: Arc<Inner>,
    generation: u64,
    target: Target,
    clip: Clip,
    mut opts: PlayOptions,
    mut outer: mpsc::Receiver<Command>,
    first_tx: oneshot::Sender<StartResult>,
) {
    let name = target.name.clone();
    let deadline = opts.max_duration.map(|d| Instant::now() + d);
    // Taken at the first start, or at the first failure that is final.
    let mut first = Some(first_tx);
    let mut busy_tries: u32 = 0;
    let mut attempt: u32 = 0;
    let mut backoff = BUSY_WAIT;

    let end: Result<PlayEnd, AirPlayError> = 'tries: loop {
        let (inner_tx, inner_rx) = mpsc::channel(16);
        let (started_tx, mut started_rx) = oneshot::channel();
        let fut = inner.connector.play(
            target.clone(),
            clip.clone(),
            opts.clone(),
            inner_rx,
            started_tx,
        );
        tokio::pin!(fut);
        let began = Instant::now();
        let mut started = false;
        let mut started_open = true;
        let mut stop_asked = false;
        let mut timed_out = false;
        let mut outer_open = true;
        let limit = deadline.unwrap_or(began);

        let result = loop {
            tokio::select! {
                biased;
                s = &mut started_rx, if started_open => {
                    started_open = false;
                    if s.is_ok() {
                        started = true;
                        on_started(&inner, &name, &mut first);
                    }
                }
                r = &mut fut => break r,
                _ = tokio::time::sleep_until(limit), if deadline.is_some() && !timed_out => {
                    timed_out = true;
                    let _ = inner_tx.try_send(Command::Stop);
                }
                cmd = outer.recv(), if outer_open => match cmd {
                    Some(Command::SetVolume(v)) => {
                        opts.volume = Some(v);
                        let _ = inner_tx.try_send(Command::SetVolume(v));
                    }
                    Some(Command::Stop) | None => {
                        outer_open = false;
                        stop_asked = true;
                        let _ = inner_tx.try_send(Command::Stop);
                    }
                },
            }
        };
        // `started` may have arrived in the same moment as the result.
        if started_open && !started && started_rx.try_recv().is_ok() {
            started = true;
            on_started(&inner, &name, &mut first);
        }
        if started && began.elapsed() >= STABLE_AFTER {
            backoff = BUSY_WAIT;
        }

        if stop_asked || timed_out {
            let result = match result {
                Ok(PlayEnd::Stopped) if timed_out && !stop_asked => Ok(PlayEnd::TimedOut),
                other => other,
            };
            if let Some(tx) = first.take() {
                let _ = tx.send(Err(AirPlayError::Closed));
            }
            break 'tries result;
        }
        let err = match result {
            Ok(end) => {
                // A play that ends without `started` (a very short clip) still began.
                if let Some(tx) = first.take() {
                    let _ = tx.send(Ok(()));
                }
                break 'tries Ok(end);
            }
            Err(e) => e,
        };
        attempt += 1;
        let wait = if first.is_some() {
            // Not started yet: only a busy speaker is tried again.
            if err == AirPlayError::Busy && busy_tries + 1 < BUSY_TRIES {
                busy_tries += 1;
                BUSY_WAIT
            } else {
                if let Some(tx) = first.take() {
                    let _ = tx.send(Err(err.clone()));
                }
                break 'tries Err(err);
            }
        } else if opts.repeat == Repeat::Forever {
            let wait = backoff;
            backoff = (backoff * 2).min(RECONNECT_MAX);
            wait
        } else {
            break 'tries Err(err);
        };
        inner.emit(PlayerEvent::Retrying {
            name: name.clone(),
            error: err,
            attempt,
            wait,
        });
        match wait_between_tries(wait, &mut outer, &mut opts, deadline).await {
            Waited::Elapsed => {}
            Waited::Stopped => {
                if let Some(tx) = first.take() {
                    let _ = tx.send(Err(AirPlayError::Closed));
                }
                break 'tries Ok(PlayEnd::Stopped);
            }
            Waited::TimedOut => {
                if let Some(tx) = first.take() {
                    let _ = tx.send(Err(AirPlayError::Closed));
                }
                break 'tries Ok(PlayEnd::TimedOut);
            }
        }
    };

    // Out of the map before the event, so `playing()` is already right when a listener hears of the end.
    {
        let mut tasks = inner.tasks();
        if tasks.get(&name).is_some_and(|t| t.generation == generation) {
            tasks.remove(&name);
        }
    }
    inner.emit(PlayerEvent::Ended { name, end });
}

/// Tells the listeners, and the caller of `play` the first time, that audio flows.
fn on_started(inner: &Inner, name: &str, first: &mut Option<oneshot::Sender<StartResult>>) {
    if let Some(tx) = first.take() {
        let _ = tx.send(Ok(()));
    }
    inner.emit(PlayerEvent::Started {
        name: name.to_string(),
    });
}
