//! The recorder task: all of history's timing in one place (Phase 3 plan section 5.9, D36).

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_core::{Bus, Clock, StateReader};
use lar_plugin_api::Event;
use tokio::sync::broadcast::{
    self,
    error::{RecvError, TryRecvError},
};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::recorder::Recorder;
use crate::{Op, Rules, Sink, hour_of};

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

/// The longest the task sleeps at once: the wall clock can jump while a Mac sleeps.
const MAX_SLEEP_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;
const WINDOW_MS: i64 = 300_000;

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX / 4)
}

/// The first 5-minute boundary after `t`.
fn next_tick_after(t: i64) -> i64 {
    t.div_euclid(WINDOW_MS) * WINDOW_MS + WINDOW_MS
}

/// The first "hour start plus grace" after `t`.
fn next_pack_after(t: i64, grace: i64) -> i64 {
    (t - grace).div_euclid(HOUR_MS) * HOUR_MS + HOUR_MS + grace
}

/// Subscribes to the bus before returning (call it before plugins start), then runs until `cancel`.
pub fn spawn(deps: RecorderDeps) -> tokio::task::JoinHandle<()> {
    // Subscribing here, not in the task, so nothing set after we return is missed.
    let rx = deps.bus.subscribe();
    tokio::spawn(run(deps, rx))
}

/// Feeds one bus event to the recorder; false once the bus is closed.
fn handle_event(
    recorder: &mut Recorder,
    deps: &RecorderDeps,
    buf: &mut Vec<Op>,
    event: Result<Event, RecvError>,
) -> bool {
    match event {
        Ok(Event::StateChanged { new, .. }) => buf.extend(recorder.on_change(&new)),
        Ok(_) => {}
        Err(RecvError::Lagged(n)) => {
            warn!("history recorder lagged by {n} events; re-reading all states");
            buf.extend(recorder.resync(deps.clock.now(), &deps.states.all()));
        }
        Err(RecvError::Closed) => return false,
    }
    true
}

async fn run(deps: RecorderDeps, mut rx: broadcast::Receiver<Event>) {
    let rules = Arc::clone(&deps.rules);
    let mut recorder = Recorder::new(Box::new(move |e| rules.for_entity(e)));
    let t = deps.timings;
    let (flush_ms, grace_ms) = (millis(t.flush_every), millis(t.pack_grace));
    let (first_ms, purge_ms) = (millis(t.first_maintenance), millis(t.purge_every));

    let start = deps.clock.now();
    let start_ms = start.as_millisecond();
    let mut buf = recorder.start(start, &deps.states.all());
    let mut next_tick = next_tick_after(start_ms);
    let mut next_flush = start_ms.saturating_add(flush_ms);
    let mut next_pack = next_pack_after(start_ms, grace_ms);
    let mut next_maint = start_ms.saturating_add(first_ms);

    let flush = |buf: &mut Vec<Op>, now: Timestamp| {
        if !buf.is_empty() {
            deps.sink.append(std::mem::take(buf), now);
        }
    };

    'outer: loop {
        let now = deps.clock.now();
        let n = now.as_millisecond();
        // A clock that jumped back would leave every deadline far away; pull them in.
        next_tick = next_tick.min(next_tick_after(n));
        next_flush = next_flush.min(n.saturating_add(flush_ms));
        next_pack = next_pack.min(next_pack_after(n, grace_ms));
        next_maint = next_maint.min(n.saturating_add(purge_ms.max(first_ms)));

        if n >= next_tick {
            buf.extend(recorder.tick(now));
            next_tick = next_tick_after(n);
        }
        if n >= next_flush {
            flush(&mut buf, now);
            next_flush = n.saturating_add(flush_ms);
        }
        if n >= next_maint {
            flush(&mut buf, now);
            deps.sink.pack(hour_of(n));
            deps.sink.purge(now);
            next_maint = n.saturating_add(purge_ms);
            next_pack = next_pack_after(n, grace_ms);
        } else if n >= next_pack {
            flush(&mut buf, now);
            deps.sink.pack(hour_of(n));
            next_pack = next_pack_after(n, grace_ms);
        }

        let deadline = next_tick.min(next_flush).min(next_pack).min(next_maint);
        let wait = (deadline - n).clamp(1, MAX_SLEEP_MS);
        let mut sleep = deps.clock.sleep(Duration::from_millis(wait.unsigned_abs()));
        loop {
            tokio::select! {
                () = deps.cancel.cancelled() => break 'outer,
                event = rx.recv() => {
                    if !handle_event(&mut recorder, &deps, &mut buf, event) {
                        break 'outer;
                    }
                }
                () = &mut sleep => break,
            }
        }
    }

    // Whatever is already queued on the bus still gets recorded.
    loop {
        let event = match rx.try_recv() {
            Ok(event) => Ok(event),
            Err(TryRecvError::Lagged(n)) => Err(RecvError::Lagged(n)),
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        };
        handle_event(&mut recorder, &deps, &mut buf, event);
    }
    let now = deps.clock.now();
    buf.extend(recorder.finish(now));
    flush(&mut buf, now);
    deps.sink.close().await;
}
